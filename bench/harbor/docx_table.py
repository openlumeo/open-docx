"""Table of Harbor docx trials: reward, integrity check, time, tokens, cost (stdlib only, no network).

Run: python3 -I docx_table.py JOB_PREFIX       e.g. docx-glm (pilot) or oracle-docx (oracle runs)
     python3 -I docx_table.py JOB_PREFIX --json

The setup of a trial comes from its task name (paper-docx/... or lumeo-docx/...). Integrity is
Paper's own before/after treatment check (docx-ablation-fingerprint), read from the trial:
  ok     verifier/treatment-fingerprint-after.json matches the build-time baseline, names the
         expected condition (paper or lumeo) as both expected and marker, and the check at
         container start (artifacts/.../treatment-fingerprint-before.status) was 0
  FAIL   anything else; the reason shown is the grader's hard failure or the differing fields
  -      the verifier never ran (no grading output)
A trial that never reached the grader is "error" and is left out of the pass rate.
"""
from __future__ import annotations

import json
import sys
from datetime import datetime
from pathlib import Path

JOBS = Path(__file__).resolve().parent / "jobs"


def seconds(span) -> float | None:
    try:
        f = lambda x: datetime.fromisoformat(x.replace("Z", "+00:00"))  # noqa: E731
        return (f(span["finished_at"]) - f(span["started_at"])).total_seconds()
    except Exception:
        return None


def integrity(trial: Path, setup: str) -> tuple[str, str]:
    after = trial / "verifier" / "treatment-fingerprint-after.json"
    before = next(iter(sorted(trial.glob("artifacts/**/treatment-fingerprint-before.status"))), None)
    grading = trial / "verifier" / "grading.json"
    why = ""
    if grading.is_file():
        g = json.loads(grading.read_text())
        if g.get("schema") == "paper-office-treatment-integrity-failure":
            why = "; ".join(g.get("hard_failures") or [])
    if not after.is_file():
        if not why and not grading.is_file():
            return "-", ""  # the verifier never ran
        return "FAIL", why or "no after-run fingerprint"
    f = json.loads(after.read_text())
    ok = (f.get("matches_baseline") is True and not f.get("differences")
          and f.get("expected") == setup and f.get("marker") == setup
          and before is not None and before.read_text().strip() == "0" and not why)
    if setup == "lumeo":
        lumeo = f.get("lumeo") or {}
        ok = ok and bool(lumeo.get("cli_sha256")) and bool(lumeo.get("distribution"))
    if ok:
        return "ok", ""
    return "FAIL", why or f"differences {f.get('differences')}, expected {f.get('expected')}"


def trials(prefix: str):
    for job in sorted(JOBS.glob(prefix + "*")):
        for rp in sorted(job.glob("*/result.json")):
            r = json.loads(rp.read_text())
            name = r.get("task_name") or ""
            setup = {"paper-docx": "paper", "lumeo-docx": "lumeo"}.get(name.split("/")[0])
            if not setup:
                continue
            ar = r.get("agent_result") or {}
            rewards = (r.get("verifier_result") or {}).get("rewards") or {}
            status, why = integrity(rp.parent, setup)
            yield {
                "job": job.name, "trial": rp.parent.name, "setup": setup, "task": name.split("/")[-1],
                "valid": bool(r.get("reward_valid")), "reward": rewards.get("reward"),
                "integrity": status, "integrity_why": why,
                "trial_s": seconds(r), "agent_s": seconds(r.get("agent_execution") or {}),
                "setup_s": seconds(r.get("agent_setup") or {}),
                "tokens": (ar.get("n_input_tokens") or 0) + (ar.get("n_output_tokens") or 0),
                "cost": ar.get("cost_usd") or 0.0,
                "error": (r.get("exception_info") or {}).get("exception_type"),
            }


def fmt_s(v) -> str:
    return "-" if v is None else f"{v:.0f}"


def main() -> int:
    args = [a for a in sys.argv[1:] if not a.startswith("--")]
    prefix = args[0] if args else "docx-glm"
    rows = list(trials(prefix))
    if not rows:
        print(f"no docx trials in jobs matching {prefix}* in {JOBS}")
        return 1
    if "--json" in sys.argv:
        print(json.dumps(rows, indent=1))
        return 0
    print("| Task | Setup | Job | Reward | Integrity | Trial s | Agent setup s | Agent s | Tokens | Cost |")
    print("|---|---|---|---:|---|---:|---:|---:|---:|---:|")
    for r in sorted(rows, key=lambda r: (r["task"], r["setup"], r["job"])):
        reward = "error" if not r["valid"] else f"{r['reward']}"
        integ = r["integrity"] + (f" ({r['integrity_why']})" if r["integrity_why"] else "")
        print(f"| {r['task']} | {r['setup']} | {r['job']} | {reward} | {integ} | {fmt_s(r['trial_s'])} | "
              f"{fmt_s(r['setup_s'])} | {fmt_s(r['agent_s'])} | {r['tokens']:,} | ${r['cost']:.4f} |")
    print()
    print("| Setup | Trials | Graded | Reward 1.0 | Integrity ok | Mean trial s | Total cost |")
    print("|---|---:|---:|---:|---:|---:|---:|")
    for setup in ("paper", "lumeo"):
        rs = [r for r in rows if r["setup"] == setup]
        if not rs:
            continue
        graded = [r for r in rs if r["valid"]]
        ts = [r["trial_s"] for r in rs if r["trial_s"] is not None]
        print(f"| {setup} | {len(rs)} | {len(graded)} | {sum(1 for r in graded if r['reward'] == 1.0)} | "
              f"{sum(1 for r in rs if r['integrity'] == 'ok')} | {sum(ts) / len(ts) if ts else 0:.0f} | "
              f"${sum(r['cost'] for r in rs):.4f} |")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
