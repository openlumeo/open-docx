"""Measurement 6 (docx): what a model has to read to understand a document.

INDICATIVE ONLY: characters, not tokens of any particular model, and the paper
script is one person's shortest version, not the only one. Decided before the
first run (phase-4 rule 2).

Documents: the four large generated documents of docx_make.py (paras, tables,
comments, revisions).

Information wanted: the headings, the paragraph count, the comments (author,
anchored text, text) and the tracked revisions (kind, author, text).

  lumeo   the commands a model types and their stdout:
            outline FILE                (default --budget 2000)
            read FILE comments          (default page: 50 items / 16,000 chars)
            read FILE revisions         (default page)
          reported per command and as the sum ("lumeo_equivalent"). Also, not in
          the sum: `read FILE p1-p20` (a typical paragraph read).
  paper   PAPER_SCRIPT below: the shortest script I could write with paper-docx's
          public API that prints the same information, capped like Lumeo's pages
          (first 50 comments and revisions, with totals; all headings). Its
          length (what the model writes) and its stdout (what it reads).
          Also, not in the sum: len(json.dumps(docx.story.outline(d).to_dict())),
          paper-docx's own inspection snapshot.
  guides  for context: characters of each side's agent guide (Lumeo
          docs/docx/SKILL.md; Paper skill/docx/SKILL.md + references/paper-api.md).

Usage: DOCX_WORK=/scratch python3 -I docx_readsize.py   -> results/docx-readsize.json
"""

from __future__ import annotations

import json
import shutil
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
from common import EVALS, HERE, REPO, lumeo_bin, run  # noqa: E402
from docx_common import PAPER_DOCX_PY, RESULTS, WORK, write_json  # noqa: E402

PAPER_SCRIPT = '''import sys, docx
from docx.commentops import anchored_text
d = docx.Document(sys.argv[1])
ps = d.paragraphs
print("paragraphs", len(ps))
for p in ps:
    if p.style.name.startswith("Heading"):
        print(p.style.name, "|", p.text)
cs = list(d.comments)
print("comments", len(cs))
for c in cs[:50]:
    print(c.comment_id, c.author, "|", anchored_text(d, c), "|", c.text)
rs = list(d.revisions)
print("revisions", len(rs))
for r in rs[:50]:
    print(r.revision_type, r.author, "|", r.text)
'''

PAPER_OUTLINE = '''import sys, json, docx
from docx.story import outline
print(len(json.dumps(outline(docx.Document(sys.argv[1])).to_dict())))
'''


def main() -> int:
    d = WORK / "readsize"
    if d.exists():
        shutil.rmtree(d)
    d.mkdir(parents=True)
    p = run(["python3", "-I", HERE / "docx_make.py", d])
    assert p.returncode == 0, p.stderr
    script = d / "inspect.py"
    script.write_text(PAPER_SCRIPT)
    outl = d / "outline.py"
    outl.write_text(PAPER_OUTLINE)
    paper_guide = EVALS / "paper-docx" / "02-paper-instruments" / "skill" / "docx"
    results = {"guides_chars": {
        "lumeo docs/docx/SKILL.md": len((REPO / "docs" / "docx" / "SKILL.md").read_text()),
        "paper SKILL.md + references/paper-api.md": len((paper_guide / "SKILL.md").read_text()) + len((paper_guide / "references" / "paper-api.md").read_text()),
    }, "paper_script_chars": len(PAPER_SCRIPT), "docs": {}}
    for name in ("paras", "tables", "comments", "revisions"):
        f = d / f"{name}.docx"
        row = {"lumeo": {}, "paper": {}}
        for label, args in (("outline", ["outline"]), ("read comments", ["read", None, "comments"]),
                            ("read revisions", ["read", None, "revisions"]), ("read p1-p20", ["read", None, "p1-p20"])):
            cmd = [args[0], f.name] + args[2:] if len(args) > 1 else [args[0], f.name]
            pr = run([lumeo_bin(), *cmd], cwd=d)
            row["lumeo"][label] = {"command_chars": len("lumeo-office " + " ".join(cmd)), "output_chars": len(pr.stdout),
                                   "exit": pr.returncode}
        eq = [row["lumeo"][k] for k in ("outline", "read comments", "read revisions")]
        row["lumeo_equivalent"] = {"written_chars": sum(x["command_chars"] for x in eq),
                                   "read_chars": sum(x["output_chars"] for x in eq)}
        pr = run([PAPER_DOCX_PY, "-I", script, f.name], cwd=d)
        row["paper"]["script"] = {"exit": pr.returncode, "output_chars": len(pr.stdout), "stderr_tail": pr.stderr[-300:],
                                  "output_head": pr.stdout[:400]}
        row["paper_equivalent"] = {"written_chars": len(PAPER_SCRIPT) + len(f"python inspect.py {f.name}"),
                                   "read_chars": len(pr.stdout)}
        po = run([PAPER_DOCX_PY, "-I", outl, f.name], cwd=d)
        row["paper"]["outline_to_dict_chars"] = int(po.stdout.strip()) if po.returncode == 0 and po.stdout.strip().isdigit() else po.stderr[-300:]
        results["docs"][name] = row
        print(name, "lumeo", row["lumeo_equivalent"], "paper", row["paper_equivalent"], "paper outline()", row["paper"]["outline_to_dict_chars"])
    write_json(RESULTS / "docx-readsize.json", results)
    shutil.rmtree(d)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
