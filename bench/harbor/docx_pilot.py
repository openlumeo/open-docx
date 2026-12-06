"""Capped Word (docx) pilot on Paper's harness (Harbor + OpenCode). Stdlib only. NOT RUN YET.

    GLM-5.3-Flash x 6 of Paper's 27 docx tasks x {paper, lumeo} x 1 trial = 12 trials

The 6 tasks span the areas of Paper's docx suite (override with DOCX_TASKS="a b c"):
    tracked changes   tracked-terminology-update
    comments          comment-thread-lifecycle
    fields            field-safe-edit-and-authoring
    tables            visual-grid-table-surgery
    content controls  typed-content-control-fill
    new document      create-review-ready-document

Run from bench/harbor in a terminal where OPENROUTER_API_KEY is exported:
    python3 -I docx_pilot.py           run (skips jobs that already finished)
    python3 -I docx_pilot.py --plan    print what would run and the cap check; runs nothing
Table afterwards: python3 -I docx_table.py docx-glm

Paper's docx images only build for linux/amd64 (their wheelhouse ships an x86_64-only lxml),
so DOCKER_DEFAULT_PLATFORM=linux/amd64 is set for Harbor and Docker; on Apple silicon the
containers run under emulation (Rosetta). That makes OpenCode's in-container install slower,
hence --agent-setup-timeout-multiplier 10 (3600 s; the Excel runs used 4 and 6, and the slowest
native OpenCode setup seen in those runs took 618 s with 8 containers at once).

Spending cap. Harbor has none, so this script keeps one. The reported cost of every trial in
jobs/docx-glm-* is added up before each batch, and a batch (2 tasks, both setups at the same
time = 4 trials) starts only if   spent + 4 x per-trial bound <= CAP_USD (default 1.00).
The per-trial bound is $0.05 until 4 trials have finished (the dearest GLM xlsx trial cost
$0.012), then twice the dearest trial seen. A finished trial that used tokens but reports no
cost stops the pilot, since spend can then not be counted. Trials already running always
finish. The key's own credit limit on OpenRouter is the backstop.

The child environment has OPENAI_API_KEY removed (Harbor's fallback key; never sent to
OpenRouter). This script never prints or logs OPENROUTER_API_KEY; it only checks it is set.
When it is not set, the key is read from the macOS Keychain item "openrouter-api-key" (account
$USER; save it once with: security add-generic-password -a "$USER" -s openrouter-api-key -w) and
passed only to the harbor processes this script starts.
"""
from __future__ import annotations

import json
import os
import subprocess
import sys
import time
from pathlib import Path

HERE = Path(__file__).resolve().parent
CAP_USD = float(os.environ.get("CAP_USD", "1.00"))
JOBS = Path(os.environ.get("JOBS_DIR", HERE / "jobs"))
LOGS = JOBS.parent / "logs"
HARBOR = os.environ.get("HARBOR", str(Path.home() / ".local/bin/harbor"))
EVALS = Path(os.environ.get("PAPER_EVALS", Path(__file__).resolve().parents[2].parent / "paper-office-evals"))
EVALS = EVALS / "paper-docx" / "02-paper-instruments"
SETUPS = {
    "paper": (EVALS / "tasks", EVALS / "skill" / "docx"),
    "lumeo": (HERE / "04-lumeo-docx" / "tasks", HERE / "skill" / "lumeo-office-docx"),
}
MODEL = os.environ.get("MODEL", "z-ai/glm-5.3-flash")
PREFIX = os.environ.get("PILOT_PREFIX", "docx-glm")  # a new prefix starts a new run (and a new cap count)
TASKS = os.environ.get("DOCX_TASKS", "tracked-terminology-update comment-thread-lifecycle "
                       "field-safe-edit-and-authoring visual-grid-table-surgery "
                       "typed-content-control-fill create-review-ready-document").split()
# DOCX_SETUPS="lumeo" runs one setup only; ATTEMPTS=3 runs each task 3 times (Harbor -k)
_only = os.environ.get("DOCX_SETUPS", "").split()
SETUPS = {k: v for k, v in SETUPS.items() if not _only or k in _only}
ATTEMPTS = max(1, int(os.environ.get("ATTEMPTS", "1")))
# cautious per-trial cost until 4 trials are seen (then twice the dearest seen); frontier models cost more
PRIOR_USD = float(os.environ.get("PRIOR_USD", "0.05"))
BATCH = max(1, int(os.environ.get("BATCH", "2")))  # tasks per batch; both setups run at once
# trials Harbor runs at once per job (two jobs run together); 1 keeps a slow-quota model under
# OpenRouter's per-minute request limit
JOB_CONCURRENCY = int(os.environ.get("JOB_CONCURRENCY", "4"))
SETUP_MULT = 10  # 360 s x 10; OpenCode installs itself in each emulated amd64 container


def trial_results():
    for root in (JOBS, JOBS.parent / "jobs-incomplete"):
        for p in sorted(root.glob(PREFIX + "-*/*/result.json")):
            try:
                yield p, json.loads(p.read_text())
            except Exception:
                continue


def cost(r) -> float:
    return float((r.get("agent_result") or {}).get("cost_usd") or 0.0)


def uncounted() -> list[str]:
    """Finished trials that used tokens but report no cost: spend cannot be counted."""
    out = []
    for p, r in trial_results():
        ar = r.get("agent_result") or {}
        used = (ar.get("n_input_tokens") or 0) + (ar.get("n_output_tokens") or 0)
        if used and ar.get("cost_usd") is None:
            out.append(str(p.parent))
    return out


def spent() -> float:
    return sum(cost(r) for _, r in trial_results())


def bound() -> float:
    costs = [cost(r) for _, r in trial_results()]
    return PRIOR_USD if len(costs) < 4 else max(2 * max(costs), 0.001)


def ungraded_tasks(setup: str) -> list[str]:
    """Tasks of this run and setup with no graded trial in any of its jobs."""
    best: dict[str, bool] = {}
    for root in (JOBS, JOBS.parent / "jobs-incomplete"):
        for p in sorted(root.glob(f"{PREFIX}-{setup}-*/*/result.json")):
            try:
                r = json.loads(p.read_text())
            except Exception:
                continue
            if not r.get("finished_at"):
                continue
            # Harbor cuts trial folder names to 32 characters: match by prefix
            short = p.parent.name.split("__")[0]
            for task in (t for t in TASKS if t.startswith(short)):
                best[task] = best.get(task, False) or bool(r.get("reward_valid"))
    return sorted(t for t in TASKS if t in best and not best[t])


def job_done(name: str) -> bool:
    """Harbor writes the job's result.json when the job starts; it is done once finished_at is set."""
    try:
        return bool(json.loads((JOBS / name / "result.json").read_text()).get("finished_at"))
    except Exception:
        return False


def command(name: str, setup: str, tasks: list[str]) -> list[str]:
    tasks_dir, skill = SETUPS[setup]
    cmd = [HARBOR, "run", "-p", str(tasks_dir)]
    for t in tasks:
        cmd += ["-i", t]
    return cmd + ["--skill", str(skill), "-a", "opencode", "-m", f"openrouter/{MODEL}",
                  "--api-key-name", "OPENROUTER_API_KEY", "-e", "docker",
                  "-n", str(max(1, min(JOB_CONCURRENCY, len(tasks) * ATTEMPTS))), "-k", str(ATTEMPTS),
                  "--agent-setup-timeout-multiplier", str(SETUP_MULT), "-y", "-o", str(JOBS),
                  "--job-name", name]


def start_job(name: str, setup: str, tasks: list[str], env) -> subprocess.Popen:
    part = JOBS / name
    if part.exists() and not job_done(name):  # an interrupted earlier attempt: keep it, out of the way
        dest = JOBS.parent / "jobs-incomplete" / f"{name}-{int(time.time())}"
        dest.parent.mkdir(exist_ok=True)
        part.rename(dest)
    LOGS.mkdir(exist_ok=True)
    log = open(LOGS / f"{name}.log", "w")
    return subprocess.Popen(command(name, setup, tasks), env=env, stdout=log, stderr=subprocess.STDOUT)


def keychain_key() -> str:
    """The OpenRouter key from the macOS Keychain item "openrouter-api-key" (account $USER),
    or "" when there is none. Never printed or written anywhere."""
    try:
        out = subprocess.run(
            ["security", "find-generic-password", "-a", os.environ.get("USER", ""),
             "-s", "openrouter-api-key", "-w"],
            capture_output=True, text=True, timeout=60)
    except Exception:
        return ""
    return out.stdout.strip() if out.returncode == 0 else ""


def main() -> int:
    plan = "--plan" in sys.argv
    key = os.environ.get("OPENROUTER_API_KEY", "")
    if not plan and not key:
        key = keychain_key()
        if key:
            print("OPENROUTER_API_KEY not set in this terminal; using the Keychain item openrouter-api-key")
    if not plan and not key:
        print("OPENROUTER_API_KEY is not set in this terminal and no Keychain item openrouter-api-key "
              "was found. Nothing was run.", file=sys.stderr)
        return 2
    env = {k: v for k, v in os.environ.items() if k != "OPENAI_API_KEY"}
    if key:
        env["OPENROUTER_API_KEY"] = key  # only for the harbor processes this script starts
    env["DOCKER_DEFAULT_PLATFORM"] = "linux/amd64"
    for setup, (tasks_dir, skill) in SETUPS.items():
        if not tasks_dir.is_dir() or not (skill / "SKILL.md").is_file():
            print(f"missing {setup} tasks or skill: {tasks_dir} {skill}", file=sys.stderr)
            return 2
        missing = [t for t in TASKS if not (tasks_dir / t / "task.toml").is_file()]
        if missing:
            print(f"{setup}: no such tasks {missing} in {tasks_dir}", file=sys.stderr)
            return 2
    batches = [TASKS[i:i + BATCH] for i in range(0, len(TASKS), BATCH)]
    if not SETUPS:
        print(f"DOCX_SETUPS names no known setup: {_only}", file=sys.stderr)
        return 2
    print(f"docx pilot: {MODEL} x {len(TASKS)} tasks x {len(SETUPS)} setups ({', '.join(SETUPS)}) x {ATTEMPTS} trial(s); "
          f"cap ${CAP_USD:.2f}; spent ${spent():.4f}; DOCKER_DEFAULT_PLATFORM=linux/amd64; "
          f"setup timeout {360 * SETUP_MULT} s")
    stopped = False
    projected = 0.0  # --plan only: worst case of the batches it would have started
    for b, batch in enumerate(batches, 1):
        names = {s: f"{PREFIX}-{s}-b{b}" for s in SETUPS}
        todo = [s for s in SETUPS if not job_done(names[s])]
        for s in SETUPS:
            if s not in todo:
                print(f"-- {names[s]}: already done, skipped")
        if not todo:
            continue
        if uncounted():
            print(f"== stopping: trials report tokens but no cost, so spend cannot be counted: {uncounted()}")
            stopped = True
            break
        need = len(batch) * len(todo) * ATTEMPTS * bound()
        if spent() + projected + need > CAP_USD:
            print(f"== cap: batch {b} needs up to ${need:.2f}, spent ${spent() + projected:.4f} of ${CAP_USD:.2f}; stopping")
            stopped = True
            break
        print(f"-- batch {b}/{len(batches)}: {' '.join(batch)} ({', '.join(todo)}; worst case ${need:.2f})")
        if plan:
            projected += need
            for s in todo:
                print("   would run: " + " ".join(command(names[s], s, batch)))
            continue
        t0 = time.time()
        procs = [(names[s], start_job(names[s], s, batch, env)) for s in todo]
        for name, p in procs:
            print(f"   {name}: harbor exit {p.wait()} (log: logs/{name}.log)")
        print(f"   batch took {(time.time() - t0) / 60:.1f} min; spend so far ${spent():.4f} of ${CAP_USD:.2f}")
    # one retry of each task that never reached the grader (a rate limit, a setup timeout)
    if not stopped and not plan:
        retry = {s: ungraded_tasks(s) for s in SETUPS}
        retry = {s: t for s, t in retry.items() if t and not job_done(f"{PREFIX}-{s}-retry1")}
        need = sum(len(t) for t in retry.values()) * ATTEMPTS * bound()
        if retry and spent() + need > CAP_USD:
            print(f"== cap: the retry needs up to ${need:.2f}; skipped. Not graded: {retry}")
        elif retry:
            print(f"-- retry of trials that were not graded: {retry}")
            procs = [(f"{PREFIX}-{s}-retry1", start_job(f"{PREFIX}-{s}-retry1", s, t, env)) for s, t in retry.items()]
            for name, p in procs:
                print(f"   {name}: harbor exit {p.wait()} (log: logs/{name}.log)")
    print(f"{'stopped' if stopped else 'plan printed' if plan else 'done'}; spend ${spent():.4f} of ${CAP_USD:.2f}")
    print(f"table: python3 -I docx_table.py {PREFIX}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
