"""Measurement 3 (docx): preservation under a one-word replacement.

Decided before the first run (phase-4 rule 2).

Inputs: every .docx under tests/corpus/ (today: Paper's MIT eval fixtures in
tests/corpus/paper-evals/; used here only as realistic packages, no task is
solved or graded).

The word, chosen per file by this script before either library runs: scan the
paragraphs of word/document.xml in order, split each paragraph's current text
on non-letters, and take the first token of 5+ ASCII letters that occurs exactly
once as a substring in all the text of the package (w:t, w:delText and
w:instrText of every XML part), so the anchor is unique for both libraries. It
is replaced with "Kestrel" (an untracked, exact replacement).
  paper  docx_paper_op.py replace_one (find_one().replace, patch_save)
  lumeo  lumeo-office apply, replace_text {target: {text: W}, with: "Kestrel"}

Recorded per file and side: status (ok / refused / error, with the message);
whether the edit is there (W gone from, and "Kestrel" present in, the current
text of document.xml); the parts whose bytes changed, were added or removed;
`only_document_xml_changed` (every other part byte-identical, which is the
expectation: a one-word body edit needs only word/document.xml); bytes changed
inside document.xml (docx_common.integrity_fast).
Outputs are kept under $DOCX_WORK/preserve/out for docx_validity.py.

Usage: DOCX_WORK=/scratch python3 -I docx_preserve.py   -> results/docx-preserve.json
"""

from __future__ import annotations

import json
import re
import shutil
import sys
import xml.etree.ElementTree as ET
import zipfile
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
from common import REPO  # noqa: E402
from docx_common import (RESULTS, WORK, WQ, body_texts, integrity_fast, last_json, lumeo_apply_cmd,  # noqa: E402
                         paper_cmd, paragraphs, part_xml, ptext, timed, write_json)

NEW = "Kestrel"


def all_text(path: Path) -> str:
    out = []
    with zipfile.ZipFile(path) as z:
        for n in z.namelist():
            if not n.endswith(".xml"):
                continue
            try:
                root = ET.fromstring(z.read(n))
            except ET.ParseError:
                continue
            for e in root.iter():
                if e.tag in (WQ + "t", WQ + "delText", WQ + "instrText"):
                    out.append(e.text or "")
                elif e.tag in (WQ + "p",):
                    out.append("\n")
    return "".join(out)


def pick_word(path: Path) -> str | None:
    text = all_text(path)
    for p in paragraphs(part_xml(path, "word/document.xml")):
        for tok in re.split(r"[^A-Za-z]+", ptext(p)):
            if len(tok) >= 5 and text.count(tok) == 1:
                return tok
    return None


def main() -> int:
    d = WORK / "preserve"
    if d.exists():
        shutil.rmtree(d)
    (d / "out").mkdir(parents=True)
    files = sorted((REPO / "tests" / "corpus").rglob("*.docx"))
    results = {}
    for src in files:
        word = pick_word(src)
        row = {"file": str(src.relative_to(REPO)), "word": word}
        if word is None:
            row["skipped"] = "no unique 5+ letter word"
            results[src.name] = row
            continue
        ops = d / "ops.json"
        ops.write_text(json.dumps([{"op": "replace_text", "target": {"text": word}, "with": NEW}]))
        for side in ("paper", "lumeo"):
            out = d / "out" / f"{src.stem}.{side}.docx"
            if side == "paper":
                proc, _, _ = timed(paper_cmd("replace_one", src, out, {"needle": word, "new": NEW}))
                j = last_json(proc.stdout) or {}
                status = "refused" if j.get("refused") else ("ok" if j.get("ok") else "error")
                msg = j.get("message") or j.get("error")
                if j.get("save"):
                    row["paper_patch_save"] = j["save"]
            else:
                proc, _, _ = timed(lumeo_apply_cmd(src, ops, out))
                j = last_json(proc.stdout) or {}
                if "refusal" in j:
                    status, msg = "refused", f"{j['refusal'].get('kind')}: {j['refusal'].get('why')}"
                else:
                    status, msg = ("ok", None) if proc.returncode == 0 else ("error", (proc.stdout + proc.stderr)[-300:])
            e = {"status": status, "message": msg}
            if out.exists():
                texts = body_texts(out)
                e["edit_present"] = not any(word in t for t in texts) and any(NEW in t for t in texts)
                integ = integrity_fast(src, out)
                touched = integ["changed"] + integ["added"] + integ["removed"]
                e["parts_changed"] = integ["changed"]
                e["parts_added"] = integ["added"]
                e["parts_removed"] = integ["removed"]
                e["parts_total_in"] = integ["parts_total_in"]
                e["only_document_xml_changed"] = set(touched) <= {"word/document.xml"}
                e["bytes_changed"] = integ["bytes_changed"]
            row[side] = e
        results[src.name] = row
        p, lu = row["paper"], row["lumeo"]
        print(f"{src.name[:60]:60s} {word:14s} paper {p['status']:7s} {p.get('parts_changed')} {p.get('parts_added') or ''} "
              f"| lumeo {lu['status']:7s} {lu.get('parts_changed')} {lu.get('parts_added') or ''}")
    write_json(RESULTS / "docx-preserve.json", results)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
