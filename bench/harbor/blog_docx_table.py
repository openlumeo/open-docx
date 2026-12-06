"""Blog-style table for the Word comparison (stdlib only, no network).

Run: python3 -I blog_docx_table.py [MODEL ...]     default: every docx-blog-* run found

Reads jobs/docx-blog-<model>-{paper,lumeo}-bN (made by blog_docx_step1.sh and later steps) and prints,
as Paper's post does for Word: passes per model and setup out of 27 and the pooled pass rate, plus what
the post does not give: tokens and cost per setup. It also counts raw-OOXML edits the way the post
defines them: a run whose agent-submitted code (shell commands and files the agent wrote) contains an
explicit `.writestr(` call, scratch attempts included. A trial that was not graded (setup timeout, rate
limit) is listed apart and not counted.

Paper's published Word figure for its own setup (5 models x 27 tasks x 1 trial): 96.3% (130/135).
"""
from __future__ import annotations

import collections
import glob
import json
import os
import sys
from pathlib import Path

JOBS = Path(__file__).resolve().parent / "jobs"
NAMES = {"glm": "GLM 5.3 Flash", "deepseek": "DeepSeek v4.1 Flash", "gpt": "GPT 5.6 Sol",
         "grok": "Grok 4.6", "opus": "Opus 5"}


def writestr(trial: str) -> bool:
    for line in open(os.path.join(trial, "agent", "opencode.txt"), errors="replace"):
        try:
            ev = json.loads(line)
        except Exception:
            continue
        part = ev.get("part") or {}
        if part.get("type") != "tool":
            continue
        inp = (part.get("state") or {}).get("input") or {}
        code = str(inp.get("command", "")) + str(inp.get("content", ""))
        if ".writestr(" in code:
            return True
    return False


def main() -> int:
    wanted = sys.argv[1:]
    rows = collections.defaultdict(lambda: {"pass": 0, "n": 0, "tok": 0, "cost": 0.0, "raw": 0, "fails": []})
    ungraded = []
    for p in sorted(glob.glob(str(JOBS / "docx-blog-*" / "*" / "result.json"))):
        job = p.split("/")[-3]
        model, setup = job[len("docx-blog-"):].rsplit("-", 2)[0], job.rsplit("-", 2)[1]
        if wanted and model not in wanted:
            continue
        r = json.load(open(p))
        if not r.get("finished_at"):
            continue
        task = p.split("/")[-2].split("__")[0]
        if not r.get("reward_valid"):
            ungraded.append((model, setup, task, (r.get("exception_info") or {}).get("exception_type")))
            continue
        a = r.get("agent_result") or {}
        d = rows[(model, setup)]
        ok = ((r.get("verifier_result") or {}).get("rewards") or {}).get("reward") == 1.0
        d["pass"] += ok
        d["n"] += 1
        d["tok"] += (a.get("n_input_tokens") or 0) + (a.get("n_output_tokens") or 0)
        d["cost"] += float(a.get("cost_usd") or 0)
        d["raw"] += writestr(os.path.dirname(p))
        if not ok:
            d["fails"].append(task)
    if not rows:
        print("no docx-blog-* runs found")
        return 1
    models = [m for m in NAMES if any(k[0] == m for k in rows)] + sorted({k[0] for k in rows} - set(NAMES))
    print("| Model | Paper passed | Lumeo passed | Paper tokens | Lumeo tokens | Paper cost | Lumeo cost | Paper raw-XML runs | Lumeo raw-XML runs |")
    print("|---|---:|---:|---:|---:|---:|---:|---:|---:|")
    tot = {s: {"pass": 0, "n": 0, "tok": 0, "cost": 0.0, "raw": 0} for s in ("paper", "lumeo")}
    for m in models:
        p, l = rows[(m, "paper")], rows[(m, "lumeo")]
        for s, d in (("paper", p), ("lumeo", l)):
            for k in tot[s]:
                tot[s][k] += d[k]
        print(f"| {NAMES.get(m, m)} | {p['pass']}/{p['n']} | {l['pass']}/{l['n']} | {p['tok']:,} | {l['tok']:,} | "
              f"${p['cost']:.2f} | ${l['cost']:.2f} | {p['raw']}/{p['n']} | {l['raw']}/{l['n']} |")
    P, L = tot["paper"], tot["lumeo"]
    pct = lambda d: f"{100 * d['pass'] / d['n']:.1f}%" if d["n"] else "-"
    print(f"| **All** | **{P['pass']}/{P['n']} ({pct(P)})** | **{L['pass']}/{L['n']} ({pct(L)})** | {P['tok']:,} | {L['tok']:,} | "
          f"${P['cost']:.2f} | ${L['cost']:.2f} | {P['raw']}/{P['n']} | {L['raw']}/{L['n']} |")
    print("\nPaper's published Word figure for its own setup (5 models x 27 x 1): 96.3% (130/135)")
    print("\nFailed tasks:")
    for m in models:
        for s in ("paper", "lumeo"):
            if rows[(m, s)]["fails"]:
                print(f"- {NAMES.get(m, m)} {s}: {', '.join(sorted(rows[(m, s)]['fails']))}")
    if ungraded:
        print("\nNot graded (not counted):")
        for u in ungraded:
            print(f"- {u}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
