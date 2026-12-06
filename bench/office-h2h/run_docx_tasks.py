"""Paper's own docx task graders against two solutions.

For each task in paper-office-evals/paper-docx/02-paper-instruments/tasks:
  reference  Paper's shipped solution/ (solve.sh copies a prebuilt output file)
  lumeo      docx-tasks/<id>/lumeo.json: JSON ops applied with the Lumeo CLI only

Every solution is graded by the task's unmodified tests/grader.py, called the
way tests/capability_test.sh calls it (`python3 grader.py <task>`), with the
container path /app replaced by a temp ROOT through HARBOR_WORKDIR. The grader
prints one JSON score record on stdout and PASS/FAIL details on stderr. The
grader and its preservation.py are copied, never edited.

lumeo.json is one of
  {"ops": [...]}                      one `apply INPUT --ops OPS --out OUTPUT`
                                      (INPUT: the task's only input, or "input": NAME)
  {"steps": [{"args": [...], "ops": [...]?}, ...]}
                                      several CLI calls, run in order. In args:
                                      {input} / {input:NAME}  a task input
                                      {output}                the task's output file
                                      {work}                  a scratch folder
                                      {ops}                   this step's ops file
  {"unsupported": "why"}              recorded, not run

The graders need Python 3.9 or newer (standard library only). The interpreter
is $DOCX_GRADER_PYTHON, else venvs/paper-docx/bin/python when setup.sh has
built it, else the interpreter running this script.

$DOCX_SPECS names another folder of <id>/lumeo.json files (to try a solution
without adding it to docx-tasks/). Paths under the scratch folder are written
to results/docx-tasks.json as WORK/..., so the file does not depend on where
the repository is checked out.

Usage: python3 -I run_docx_tasks.py [--only reference|lumeo] [task-id ...]
"""

from __future__ import annotations

import ast
import json
import os
import shutil
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))  # -I drops the script dir
from common import EVALS, HERE, RESULTS, WORK, lumeo_bin, run, sha256, write_json

TASKS_SRC = EVALS / "paper-docx" / "02-paper-instruments" / "tasks"
SPECS = Path(os.environ.get("DOCX_SPECS", str(HERE / "docx-tasks")))


def grader_python() -> str:
    env = os.environ.get("DOCX_GRADER_PYTHON")
    if env:
        return env
    venv = HERE / "venvs" / "paper-docx" / "bin" / "python"
    return str(venv) if venv.exists() else sys.executable


def literal(src: str, name: str):
    """The value of a top-level `NAME = <literal>` line of a grader."""
    for node in ast.parse(src).body:
        if isinstance(node, ast.Assign) and any(
            isinstance(t, ast.Name) and t.id == name for t in node.targets
        ):
            return ast.literal_eval(node.value)
    return None


def task_config(task_dir: Path) -> dict:
    tid = task_dir.name
    src = (task_dir / "tests" / "grader.py").read_text()
    outputs = (literal(src, "TASK_OUTPUTS") or {}).get(tid)
    inputs = (literal(src, "TASK_INPUTS") or {}).get(tid)
    fs = task_dir / "environment" / "filesystem"
    on_disk = sorted(f.name for f in fs.iterdir()) if fs.is_dir() else []
    return {
        "id": tid,
        "inputs": list(inputs) if inputs is not None else on_disk,
        "files": on_disk,
        "outputs": list(outputs) if outputs else [f"evals/{tid}/output.docx"],
    }


def fresh_root(task_dir: Path, cfg: dict, variant: str) -> tuple[Path, Path]:
    base = WORK / "docx-tasks" / cfg["id"] / variant
    if base.exists():
        shutil.rmtree(base)
    root = base / "app"
    fixtures = root / "eval_fixtures" / "docx"
    fixtures.mkdir(parents=True)
    (root / "evals" / cfg["id"]).mkdir(parents=True)
    for name in cfg["files"]:
        shutil.copy2(task_dir / "environment" / "filesystem" / name, fixtures / name)
    tests = base / "tests"
    shutil.copytree(task_dir / "tests", tests)
    return root, tests


def grade(tid: str, root: Path, tests: Path) -> dict:
    env = {k: v for k, v in os.environ.items() if not k.startswith(("PYTHON", "HARBOR_"))}
    env["HARBOR_WORKDIR"] = str(root)
    # not -I: the grader imports preservation.py from its own folder
    p = run([grader_python(), "-E", "-s", "-B", tests / "grader.py", tid], env=env, cwd=tests)
    try:
        record = json.loads(p.stdout)
        grading = record["grading"]
        score = float(record["score"])
    except (ValueError, KeyError, TypeError):
        return {
            "score": 0.0,
            "exit": p.returncode,
            "checks": [],
            "error": f"no score record (grader exit {p.returncode}): {p.stderr[-1500:]}",
        }
    grading["score"] = score
    grading["exit"] = p.returncode
    grading["stderr"] = p.stderr[-4000:]
    return grading


def solve_reference(task_dir: Path, cfg: dict, root: Path) -> dict:
    out_dir = root / "evals" / cfg["id"]
    for f in (task_dir / "solution").iterdir():
        if f.name != "solve.sh":
            shutil.copy2(f, out_dir / f.name)
    return {"status": "ran"}


def cli(args: list) -> dict:
    p = run([lumeo_bin(), *args])
    res = {
        "status": "ran" if p.returncode == 0 else "refused" if p.returncode == 2 else "error",
        "exit": p.returncode,
    }
    try:
        res["cli"] = json.loads(p.stdout)
    except json.JSONDecodeError:
        res["stdout"] = p.stdout[-1500:]
    if p.stderr:
        res["stderr"] = p.stderr[-800:]
    return res


def solve_lumeo(task_dir: Path, cfg: dict, root: Path) -> dict:
    spec_path = SPECS / cfg["id"] / "lumeo.json"
    if not spec_path.exists():
        return {"status": "no_spec"}
    spec = json.loads(spec_path.read_text())
    if "unsupported" in spec:
        return {"status": "unsupported", "why": spec["unsupported"]}
    fixtures = root / "eval_fixtures" / "docx"
    out = root / cfg["outputs"][0]
    out.parent.mkdir(parents=True, exist_ok=True)
    work = root.parent / "work"
    work.mkdir(exist_ok=True)
    if "steps" not in spec:
        name = spec.get("input") or (cfg["inputs"][0] if cfg["inputs"] else None)
        if name is None:
            return {"status": "error", "why": "the task has no input file; use steps"}
        spec = {"steps": [{"args": ["apply", f"{{input:{name}}}", "--ops", "{ops}", "--out", "{output}"],
                           "ops": spec["ops"]}]}
    results = []
    for n, step in enumerate(spec["steps"]):
        ops_file = work / f"ops-{n}.json"
        if "ops" in step:
            ops_file.write_text(json.dumps(step["ops"]))

        def fill(arg: str) -> str:
            arg = arg.replace("{output}", str(out)).replace("{work}", str(work)).replace("{ops}", str(ops_file))
            if cfg["inputs"]:
                arg = arg.replace("{input}", str(fixtures / cfg["inputs"][0]))
            for name in cfg["files"]:
                arg = arg.replace(f"{{input:{name}}}", str(fixtures / name))
            return arg

        res = cli([fill(a) for a in step["args"]])
        results.append(res)
        if res["status"] != "ran":
            return {"status": res["status"], "exit": res["exit"], "failed_step": n, "steps": results}
    return {"status": "ran", "steps": results}


SOLVERS = {"reference": solve_reference, "lumeo": solve_lumeo}


def summarize(g: dict) -> dict:
    checks = g.get("checks", [])
    failed = [c for c in checks if not c.get("passed")]
    out = {
        "score": g.get("score"),
        "checks": len(checks),
        "checks_failed": len(failed),
        "failed": [
            {"name": str(c.get("name"))[:300], "hard": c.get("hard"), "message": str(c.get("message") or "")[:600]}
            for c in failed
        ][:20],
    }
    # the graders shared by 15 tasks report an aborted run here, not as a check
    if g.get("hard_failures"):
        out["hard_failures"] = [str(h)[:600] for h in g["hard_failures"]][:8]
    if g.get("error"):
        out["error"] = g["error"]
    return out


def main(argv: list[str]) -> int:
    only = None
    if argv[:1] == ["--only"]:
        only, argv = argv[1], argv[2:]
    ids = argv or sorted(p.name for p in TASKS_SRC.iterdir() if p.is_dir())
    out_file = RESULTS / "docx-tasks.json"
    all_results = json.loads(out_file.read_text()) if out_file.exists() else {}
    table = []
    for tid in ids:
        task_dir = TASKS_SRC / tid
        cfg = task_config(task_dir)
        row = all_results.get(tid, {})
        for variant, solver in SOLVERS.items():
            if only and variant != only:
                continue
            root, tests = fresh_root(task_dir, cfg, variant)
            hashes = {n: sha256(root / "eval_fixtures" / "docx" / n) for n in cfg["files"]}
            solved = solver(task_dir, cfg, root)
            entry = {"solve": solved}
            if solved["status"] in ("ran", "refused", "error"):
                g = grade(tid, root, tests)
                entry["grade"] = summarize(g)
                (root.parent / "grading.full.json").write_text(json.dumps(g, indent=2))
                out = root / cfg["outputs"][0]
                if out.exists():
                    entry["output_sha256"] = sha256(out)
            for n, h in hashes.items():
                if sha256(root / "eval_fixtures" / "docx" / n) != h:
                    entry["input_modified"] = True
            row[variant] = entry
            table.append((tid, variant, solved["status"], entry.get("grade")))
        all_results[tid] = row
    scrubbed = json.loads(json.dumps(all_results, default=str).replace(str(WORK), "WORK"))
    write_json(out_file, scrubbed)
    print(f"{'task':42s} {'variant':9s} {'status':11s} score  failed/checks")
    for tid, variant, status, g in table:
        if g is None:
            print(f"{tid:42s} {variant:9s} {status:11s} -")
            continue
        print(f"{tid:42s} {variant:9s} {status:11s} {g['score']:.3f}  {g['checks_failed']}/{g['checks']}")
        if g.get("error"):
            print(f"    ! {g['error'][:600]}")
        for c in g["failed"]:
            print(f"    - {c['name']}" + (f": {c['message']}" if c["message"] and c["message"] not in c["name"] else ""))
        for h in g.get("hard_failures", []):
            print(f"    ! {h}")
    for variant in SOLVERS:
        rows = [g for _, v, _, g in table if v == variant and g is not None]
        if rows:
            print(f"{variant}: {sum(1 for g in rows if g['score'] == 1.0)}/{len(rows)} at 1.0")
    return 0


if __name__ == "__main__":
    raise SystemExit(main(sys.argv[1:]))
