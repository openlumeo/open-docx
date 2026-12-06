"""Generate the four large documents for docx_perf.py (standard library only).

Deterministic (seeded filler from a generic vocabulary; no text from Paper's
tasks). Every document contains, exactly once each, the phrase
"the Halvorsen clause" and a Heading 2 "Delivery schedule", and many times the
phrase "service window" (counts below), so every operation has a target.

  paras.docx      5,000 body paragraphs: Heading 1 every 250, Heading 2 every 25,
                  in each Heading-2 section 5 bullet items, 5 numbered items and
                  body paragraphs of 1-3 runs (some bold / italic).
                  "service window" in every 10th body paragraph.
  tables.docx     200 tables of 20 rows x 4 columns (header row + 19), each after
                  a Heading 2 and a short paragraph. "service window" in one cell
                  per table. Table 150 row 10 col 3 holds "pending". A last paragraph
                  follows the last table, as Word always writes (added after the first
                  validity run: a body ending in a table made LibreOffice's text export
                  loop forever, writing a 6.7 GB file).
  comments.docx   paragraphs with a Heading 2 every 50; every other paragraph
                  carries one comment on its first three words: 2,000 comments by
                  4 authors (2,041 paragraphs).
  revisions.docx  paragraphs with a Heading 2 every 50; every other paragraph has
                  one insertion and one deletion: 3,000 tracked revisions by 3
                  authors (Ana Ferreira, Bo Lindqvist, Chidi Okafor) in rotation,
                  1,000 each (1,531 paragraphs).

usage: python3 -I docx_make.py OUTDIR [NAME ...]
Prints a JSON summary (paragraph, table, comment, revision and phrase counts).
"""

from __future__ import annotations

import json
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
from docx_common import Words, build_docx, cell, comment_xml, commented, deleted, ins, para, run_xml, table  # noqa: E402

UNIQUE = "the Halvorsen clause"
HEADING = "Delivery schedule"
REPEAT = "service window"
AUTHORS3 = ["Ana Ferreira", "Bo Lindqvist", "Chidi Okafor"]
AUTHORS4 = ["Ana Ferreira", "Bo Lindqvist", "Chidi Okafor", "Dev Raman"]


def body_runs(w: Words, k: int, phrase: str | None = None) -> str:
    s = w.sentence()
    if phrase:
        words = s[:-1].split(" ")
        cut = len(words) // 2
        s = " ".join(words[:cut] + [phrase] + words[cut:]) + "."
    parts = k % 3
    if parts == 0:
        return run_xml(s)
    words = s.split(" ")
    if phrase:  # keep the phrase inside one plain run so it is a clean target
        return run_xml(s)
    a = len(words) // 3
    return run_xml(" ".join(words[:a]) + " ", b=True) + run_xml(" ".join(words[a:]), i=(parts == 2))


def make_paras(out: Path) -> dict:
    w = Words(1)
    ps, n_body, n_repeat = [], 0, 0
    h2 = 0
    for i in range(5000):
        if i % 250 == 0:
            ps.append(para(run_xml(f"Part {i // 250 + 1}: {w.title()}"), "Heading1"))
            continue
        if i % 25 == 1:
            h2 += 1
            title = HEADING if h2 == 100 else f"{h2}. {w.title()}"
            ps.append(para(run_xml(title), "Heading2"))
            continue
        pos = i % 25
        if 2 <= pos <= 6:
            ps.append(para(run_xml(w.sentence(4, 9)), "ListParagraph", (1, 0)))
            continue
        if 7 <= pos <= 11:
            ps.append(para(run_xml(w.sentence(4, 9)), "ListParagraph", (2, 0)))
            continue
        n_body += 1
        phrase = None
        if i == 2513:
            phrase = UNIQUE
        elif n_body % 10 == 0:
            phrase = REPEAT
            n_repeat += 1
        ps.append(para(body_runs(w, i, phrase)))
    assert len(ps) == 5000
    build_docx(out, "".join(ps))
    return {"paragraphs": len(ps), "repeat": n_repeat}


def make_tables(out: Path) -> dict:
    w = Words(2)
    blocks, n_repeat, n_paras = [], 0, 0
    for ti in range(200):
        title = HEADING if ti == 100 else f"Table {ti + 1}: {w.title()}"
        blocks.append(para(run_xml(title), "Heading2"))
        text = w.sentence()
        if ti == 120:
            text = text[:-1] + f", see {UNIQUE}."
        blocks.append(para(run_xml(text)))
        n_paras += 2
        rows = [ "".join(cell(para(run_xml(h, b=True))) for h in ("Item", "Owner", "Status", "Notes"))]
        for r in range(1, 20):
            vals = [f"{w.title(1, 2)} {ti + 1}.{r}", w.title(2, 2), w.title(1, 1), w.sentence(3, 7)]
            if r == 7:
                vals[3] = f"Within the {REPEAT} only."
                n_repeat += 1
            if ti == 149 and r == 9:
                vals[2] = "pending"
            rows.append("".join(cell(para(run_xml(v))) for v in vals))
        blocks.append(table(rows, 4))
        n_paras += 80
    blocks.append(para(run_xml("End of the tables.")))  # Word always ends the body with a paragraph
    n_paras += 1
    build_docx(out, "".join(blocks))
    return {"tables": 200, "paragraphs": n_paras, "repeat": n_repeat}


def make_comments(out: Path) -> dict:
    w = Words(3)
    ps, cms, n_repeat, cid = [], [], 0, 0
    i = -1
    while cid < 2000:
        i += 1
        if i % 50 == 0:
            title = HEADING if i == 1000 else f"{i // 50 + 1}. {w.title()}"
            ps.append(para(run_xml(title), "Heading2"))
            continue
        s = w.sentence()
        if i == 1313:
            s = s[:-1] + f" under {UNIQUE}."
        elif i % 10 == 3:
            s = s[:-1] + f" in the {REPEAT}."
            n_repeat += 1
        words = s.split(" ")
        head, rest = " ".join(words[:3]), " " + " ".join(words[3:])
        ps.append(para(commented(run_xml(head), cid) + run_xml(rest)))
        cms.append(comment_xml(cid, AUTHORS4[cid % 4], w.sentence(5, 12)))
        cid += 1
    build_docx(out, "".join(ps), comments="".join(cms))
    return {"paragraphs": len(ps), "comments": cid, "repeat": n_repeat}


def make_revisions(out: Path) -> dict:
    w = Words(4)
    ps, rid, n_repeat, per_author = [], 1, 0, {}
    k = 0
    i = -1
    while rid - 1 < 3000:
        i += 1
        if i % 50 == 0:
            title = HEADING if i == 750 else f"{i // 50 + 1}. {w.title()}"
            ps.append(para(run_xml(title), "Heading2"))
            continue
        s = w.sentence()
        if i == 777:
            s = s[:-1] + f" under {UNIQUE}."
        elif i % 10 == 3:
            s = s[:-1] + f" in the {REPEAT}."
            n_repeat += 1
        a1, a2 = AUTHORS3[k % 3], AUTHORS3[(k + 1) % 3]
        k += 1
        new_words, old_words = w.sentence(2, 4)[:-1].lower(), w.sentence(2, 4)[:-1].lower()
        inner = (ins(run_xml(new_words + " "), rid, a1) + deleted(old_words + " ", rid + 1, a2) + run_xml(s))
        per_author[a1] = per_author.get(a1, 0) + 1
        per_author[a2] = per_author.get(a2, 0) + 1
        rid += 2
        ps.append(para(inner))
    build_docx(out, "".join(ps))
    return {"paragraphs": len(ps), "revisions": rid - 1, "per_author": per_author, "repeat": n_repeat}


MAKERS = {"paras": make_paras, "tables": make_tables, "comments": make_comments, "revisions": make_revisions}


def main(argv) -> int:
    outdir = Path(argv[0])
    names = argv[1:] or list(MAKERS)
    summary = {}
    for n in names:
        p = outdir / f"{n}.docx"
        info = MAKERS[n](p)
        info["bytes"] = p.stat().st_size
        summary[n] = info
    print(json.dumps(summary))
    return 0


if __name__ == "__main__":
    raise SystemExit(main(sys.argv[1:]))
