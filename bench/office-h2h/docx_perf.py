"""Measurement 2 (docx): speed and peak memory on large generated documents.

Decided before the first run (phase-4 rule 2); not changed after seeing results.

Documents: docx_make.py (paras 5,000 paragraphs; tables 200 x 20 rows; comments
2,000 comments; revisions 3,000 revisions by 3 authors). None is a Paper input.

Each operation is one process: open, edit, save to a new path.
  paper     venvs/paper-docx python -I docx_paper_op.py (paper-docx 0.2.1, guarded
            API, docx.package.patch_save as its guide recommends)
  lumeo     target/release/lumeo-office apply SRC --ops OPS --out OUT (default
            flags: size limits on, verify on)
  lumeo-nv  the same with --no-verify (secondary row, as perf.py does for xlsx)
If plain `lumeo` is refused for a size limit, the run is recorded as refused and
a `lumeo-trusted` row (--trusted) is added; that has not been needed so far.

Operations (same intent on both sides; P = paper call, L = Lumeo op):
  replace_one       "the Halvorsen clause" -> "the Marlowe clause"
                    P find_one().replace  L replace_text
  replace_all       "service window" -> "maintenance window", every occurrence
                    P search.replace_all  L replace_text all:true
  tracked_replace   as replace_one, tracked, author "Dana Reviewer"
                    P replace(tracked=True)  L replace_text track
  insert_after      a paragraph "Inserted paragraph for the benchmark." after the
                    Heading 2 "Delivery schedule"
                    P blocks.insert_blocks_after([RichParagraph])  L insert_paragraph after
  add_comment       comment "Check this clause." by "Dana Reviewer" (DR) on
                    "the Halvorsen clause"   P Span.comment  L add_comment
  accept_author     revisions.docx only: accept every revision by "Bo Lindqvist"
                    P revisions.accept_all(author=)  L accept_revisions author
  fill_cell         tables.docx only: table 150, row 10, column 3 (1-based; holds
                    "pending") -> "filled"   P tableops.update_cell(tables[149], 9, 2)
                    L set_cell t150 row 10 col 3
The first five run on all four documents. If a side has no API for an
operation, it is recorded as "no API" (no raw XML is written for it).

Per (document, operation, side): 5 runs; median wall time and median peak RSS
from /usr/bin/time -l; exit codes. The output of the last run is kept (for
docx_validity.py) and checked with xml.etree, criteria fixed here:
  replace_one / tracked: current body text has "the Marlowe clause" once and no
      "the Halvorsen clause"; tracked also needs a w:ins by Dana Reviewer and a
      w:del by Dana Reviewer.
  replace_all: no "service window" left in the current body text and
      "maintenance window" appears as many times as "service window" did.
  insert_after: the paragraph right after the heading reads the inserted text;
      its style is recorded (not judged).
  add_comment: comments.xml has one more w:comment, one of them reads
      "Check this clause.", and document.xml has one more commentRangeStart.
  accept_author: no w:ins / w:del by Bo Lindqvist; the other authors' counts are
      unchanged.
  fill_cell: the cell reads "filled".
Also recorded: integrity_fast() of the kept output (parts changed, bytes changed).

Usage: DOCX_WORK=/scratch python3 -I docx_perf.py [RUNS]
       DOCX_WORK=/scratch python3 -I docx_perf.py --reintegrity
         recompute only the integrity entries from the kept outputs (used once,
         after integrity_fast's big-part measure changed from a prefix/suffix span,
         which counted paper-docx's re-serialized XML declaration as a whole-part
         change, to the multiset difference; timings untouched)
Writes results/docx-perf.json.
"""

from __future__ import annotations

import json
import shutil
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
from common import HERE  # noqa: E402
from docx_common import (RESULTS, WORK, body_texts, integrity_fast, last_json, lumeo_apply_cmd, paper_cmd, paragraphs,  # noqa: E402
                         part_xml, ptext, revision_authors, style_of, summarize_runs, table_cell_text, timed,
                         write_json)

A = "Dana Reviewer"
UNIQUE, NEW = "the Halvorsen clause", "the Marlowe clause"
REP, REP_NEW = "service window", "maintenance window"
HEADING, INSERTED = "Delivery schedule", "Inserted paragraph for the benchmark."
CTEXT = "Check this clause."
ACCEPT_AUTHOR = "Bo Lindqvist"

OPS = {
    "replace_one": ({"needle": UNIQUE, "new": NEW},
                    [{"op": "replace_text", "target": {"text": UNIQUE}, "with": NEW}]),
    "replace_all": ({"needle": REP, "new": REP_NEW},
                    [{"op": "replace_text", "target": {"text": REP}, "with": REP_NEW, "all": True}]),
    "tracked_replace": ({"needle": UNIQUE, "new": NEW, "author": A},
                        [{"op": "replace_text", "target": {"text": UNIQUE}, "with": NEW, "track": {"author": A}}]),
    "insert_after": ({"anchor": HEADING, "text": INSERTED},
                     [{"op": "insert_paragraph", "after": {"text": HEADING}, "text": INSERTED}]),
    "add_comment": ({"needle": UNIQUE, "text": CTEXT, "author": A, "initials": "DR"},
                    [{"op": "add_comment", "target": {"text": UNIQUE}, "text": CTEXT, "author": A, "initials": "DR"}]),
    "accept_author": ({"author": ACCEPT_AUTHOR}, [{"op": "accept_revisions", "author": ACCEPT_AUTHOR}]),
    "fill_cell": ({"table": 149, "row": 9, "col": 2, "text": "filled"},
                  [{"op": "set_cell", "table": "t150", "row": 10, "col": 3, "text": "filled"}]),
}
PLAN = {d: ["replace_one", "replace_all", "tracked_replace", "insert_after", "add_comment"]
        for d in ("paras", "tables", "comments", "revisions")}
PLAN["revisions"].append("accept_author")
PLAN["tables"].append("fill_cell")


def count(texts, s):
    return sum(t.count(s) for t in texts)


def check(op: str, src: Path, out: Path) -> dict:
    if not out.exists():
        return {"pass": False, "why": "no output"}
    try:
        tin, tout = body_texts(src), body_texts(out)
    except Exception as exc:  # noqa: BLE001
        return {"pass": False, "why": f"unreadable: {exc}"}
    r: dict = {}
    if op in ("replace_one", "tracked_replace"):
        r["new_count"], r["old_count"] = count(tout, NEW), count(tout, UNIQUE)
        ok = r["new_count"] == 1 and r["old_count"] == 0
        if op == "tracked_replace":
            ra = revision_authors(part_xml(out, "word/document.xml"))
            r["ins_by_reviewer"], r["del_by_reviewer"] = ra.get(f"ins:{A}", 0), ra.get(f"del:{A}", 0)
            ok = ok and r["ins_by_reviewer"] > 0 and r["del_by_reviewer"] > 0
    elif op == "replace_all":
        r["before"], r["left"], r["new_count"] = count(tin, REP), count(tout, REP), count(tout, REP_NEW)
        ok = r["left"] == 0 and r["new_count"] == r["before"]
    elif op == "insert_after":
        ps = paragraphs(part_xml(out, "word/document.xml"))
        idx = [i for i, p in enumerate(ps) if ptext(p) == HEADING]
        ok = len(idx) == 1 and idx[0] + 1 < len(ps) and ptext(ps[idx[0] + 1]) == INSERTED
        if ok:
            r["inserted_style"] = style_of(ps[idx[0] + 1])
        r["paragraphs_before"], r["paragraphs_after"] = len(tin), len(tout)
    elif op == "add_comment":
        cin, cout = part_xml(src, "word/comments.xml") or b"", part_xml(out, "word/comments.xml") or b""
        din, dout = part_xml(src, "word/document.xml"), part_xml(out, "word/document.xml")
        r["comments_before"], r["comments_after"] = cin.count(b"<w:comment "), cout.count(b"<w:comment ")
        r["ranges_before"], r["ranges_after"] = din.count(b"commentRangeStart"), dout.count(b"commentRangeStart")
        ok = (r["comments_after"] == r["comments_before"] + 1 and CTEXT.encode() in cout
              and r["ranges_after"] == r["ranges_before"] + 1)
    elif op == "accept_author":
        a, b = revision_authors(part_xml(src, "word/document.xml")), revision_authors(part_xml(out, "word/document.xml"))
        r["before"], r["after"] = a, b
        others = {k: v for k, v in a.items() if ACCEPT_AUTHOR not in k}
        ok = not any(ACCEPT_AUTHOR in k for k in b) and all(b.get(k) == v for k, v in others.items())
    elif op == "fill_cell":
        r["cell"] = table_cell_text(out, 149, 9, 2)
        ok = r["cell"] == "filled"
    else:
        raise ValueError(op)
    r["pass"] = bool(ok)
    return r


def reintegrity() -> int:
    d = WORK / "perf"
    res = json.loads((RESULTS / "docx-perf.json").read_text())
    for key, row in res["ops"].items():
        doc, op = key.split("/")
        for name in ("paper", "lumeo"):
            out = d / "out" / f"{doc}.{op}.{name}.docx"
            if out.exists():
                row[name]["integrity"] = integrity_fast(d / "src" / f"{doc}.docx", out)
        row["lumeo-nv"].pop("integrity", None)
        row["lumeo-nv"]["integrity_note"] = "output not kept; see lumeo (same ops)"
    res["integrity_recomputed"] = "integrity_fast multiset measure, from kept outputs"
    write_json(RESULTS / "docx-perf.json", res)
    return 0


def main(argv) -> int:
    if argv and argv[0] == "--reintegrity":
        return reintegrity()
    runs = int(argv[0]) if argv else 5
    d = WORK / "perf"
    if d.exists():
        shutil.rmtree(d)
    src_dir, out_dir = d / "src", d / "out"
    out_dir.mkdir(parents=True)
    p = timed(["python3", "-I", HERE / "docx_make.py", src_dir])[0]
    assert p.returncode == 0, p.stderr
    import os

    results = {"inputs": json.loads(p.stdout), "runs": runs, "ops": {},
               "load_average_start": os.getloadavg(),
               "note": "other agents shared the machine during the run; see load averages"}
    for doc, ops in PLAN.items():
        src = src_dir / f"{doc}.docx"
        for op in ops:
            params, lops = OPS[op]
            ops_file = d / f"{op}.ops.json"
            ops_file.write_text(json.dumps(lops))
            variants = {
                "paper": lambda out: paper_cmd(op, src, out, params),
                "lumeo": lambda out: lumeo_apply_cmd(src, ops_file, out),
                "lumeo-nv": lambda out: lumeo_apply_cmd(src, ops_file, out, "--no-verify"),
            }
            row = {}
            for name, cmd in variants.items():
                out = out_dir / f"{doc}.{op}.{name}.docx"
                walls, rsss, exits = [], [], []
                for _ in range(runs):
                    if out.exists():
                        out.unlink()
                    proc, rss, wall = timed(cmd(out))
                    walls.append(wall)
                    rsss.append(rss)
                    exits.append(proc.returncode)
                e = {"exit_codes": exits, "wall_s": walls, "peak_rss_bytes": rsss, **summarize_runs(walls, rsss)}
                j = last_json(proc.stdout)
                if name == "paper":
                    e["result"] = {k: v for k, v in (j or {}).items() if k in ("ok", "refused", "error_type", "message", "error", "detail", "phases_s", "save")}
                    if j and j.get("refused"):
                        e["status"] = "refused"
                    elif j and j.get("ok"):
                        e["status"] = "ok"
                    else:
                        e["status"] = "error"
                else:
                    if j and "refusal" in j:
                        e["status"] = "refused"
                        e["refusal"] = {k: j["refusal"].get(k) for k in ("kind", "where", "why")}
                        if j["refusal"].get("kind", "").startswith(("file_too_large", "too_many", "part_too_large", "suspicious")):
                            e["size_limit"] = True
                    elif proc.returncode == 0:
                        e["status"] = "ok"
                        e["warnings"] = (j or {}).get("warnings")
                    else:
                        e["status"] = f"error exit {proc.returncode}"
                        e["stderr"] = proc.stderr[-400:]
                e["check"] = check(op, src, out)
                if out.exists():
                    e["integrity"] = integrity_fast(src, out)
                    if name == "lumeo-nv":
                        out.unlink()  # keep paper and lumeo outputs for validity
                row[name] = e
                print(f"{doc:9s} {op:15s} {name:8s} {e['status']:8s} median {e['median_wall_s']}s "
                      f"rss {e['median_peak_rss_mb']} MB check {e['check'].get('pass')} exits {exits}", flush=True)
            results["ops"][f"{doc}/{op}"] = row
    results["load_average_end"] = os.getloadavg()
    write_json(RESULTS / "docx-perf.json", results)
    return 0


if __name__ == "__main__":
    raise SystemExit(main(sys.argv[1:]))
