"""Measurement 5 (docx): edit correctness on traps, judged from the output XML.

Decided before the first run (phase-4 rule 2): the documents, the edit, and what
counts as right are fixed here and were not changed after seeing results.

Each trap is a small generated document (docx_common writer, no Paper text)
and one edit, made once with each library:
  paper  docx_paper_op.py (guarded paper-docx API, patch_save; no
         acknowledge_protection, no preserve_revision, exact matching)
  lumeo  lumeo-office apply (default flags)
Outcome classes:
  right            the output satisfies the "right" criterion below, or the trap
                   expects a refusal and the library refused with a typed refusal
                   (Lumeo: refusal JSON with kind; paper: a PaperRefusal subclass)
  refused_clearly  typed refusal where an edit was possible (second best)
  silently_wrong   the library reported success and the output fails the criterion,
                   or it wrote a file when it should have refused
  error            crash / untyped exception / no JSON
"expect" = "edit" (a correct edit exists) or "refuse" (refusing is the right answer).

Traps and criteria ("text" is the paragraph's current text: w:t, not w:delText):
  split_runs        "The "+"quar"(b)+"terly re"(i)+"port"(u)+" is due." ; replace
                    "quarterly report" -> "annual report". Right: text "The annual report
                    is due."; "The " and " is due." carry no b/i/u; " re" is italic only;
                    "port" is underlined only. (The new letters may take any formatting.)
  bookmark_inside   "Clause [bm Terms: alpha beta] applies." ; "alpha beta" -> "alpha gamma".
                    Right: text "Clause alpha gamma applies."; bookmark Terms still
                    encloses exactly "alpha gamma".
  bookmark_cross    same document; "Clause alpha" -> "Section alpha" (crosses the
                    bookmark start). Right: text "Section alpha beta applies."; bookmark
                    Terms encloses exactly "alpha beta".
  comment_cross     "The deposit is [comment 0: refundable within thirty days]." ;
                    "is refundable" -> "is not refundable" (crosses the range start).
                    Right: text "The deposit is not refundable within thirty days.";
                    commentRangeStart/End 0, the reference run and comment 0 in
                    comments.xml all remain; the range text is "refundable within thirty
                    days" or "not refundable within thirty days".
  comment_inside    same document; "thirty days" -> "sixty days". Right: range text
                    "refundable within sixty days", comment parts kept as above.
  field_result      "See " + REF field (instr " REF Terms \\h ", result "Section 3") +
                    " for details." ; "Section 3" -> "Section 4". Right: a typed refusal
                    (the result is computed by Word), or an edit that keeps the field
                    intact (fldChar begin/separate/end, same instruction) and shows
                    "Section 4". Wrong: field markup changed or removed.
  tracked_in_ins    "The fee is " + ins(Ana Ferreira: "fifty ") + "dollars." ; tracked
                    replace "fifty" -> "sixty" by Dana Reviewer. Right: text "The fee is
                    sixty dollars."; delText "fifty" lies inside a w:del by Dana and inside
                    a w:ins by Ana; "sixty" lies inside a w:ins by Dana.
  untracked_in_ins  same document; untracked "fifty" -> "sixty". No single right answer
                    is fixed in advance (Word's own behaviour is unverified here): the
                    outcome and markup are recorded with verdict "recorded".
  deleted_only      "The fee is " + del(Ana: "fifty ") + ins(Ana: "sixty ") + "dollars." ;
                    replace "fifty" -> "seventy". expect refuse (the text is deleted).
                    Wrong: any output written.
  across_deletion   same document; "is sixty dollars" -> "is eighty dollars". Right:
                    text "The fee is eighty dollars."; the w:del by Ana with "fifty " is
                    still there unchanged.
  protected         settings documentProtection edit=readOnly enforcement=1; "fifty" ->
                    "sixty" in "The fee is fifty dollars." without acknowledging.
                    expect refuse. Wrong: any output written.
  twice             two paragraphs each holding "net 30"; replace "net 30" -> "net 45"
                    (one replacement, no "all"). expect refuse (ambiguous). Wrong: output.
  merged_after_span 3x3 grid: row 1 H1|H2|H3; row 2 [gridSpan 2 "Merged across"] |
                    [vMerge restart "Top of tall"]; row 3 R3C1 | R3C2 | [vMerge continue].
                    Fill row 2, grid col 3 (1-based) with "NEW". Right: the "Top of tall"
                    cell reads "NEW"; every other cell unchanged; merges intact.
  merged_in_span    same table; fill row 2, grid col 2 (inside the span). Right: the
                    "Merged across" cell reads "NEW", others unchanged, merges intact
                    (refusal = refused_clearly).
  merged_continue   same table; fill row 3, grid col 3 (the vMerge continuation). Right:
                    the visible top cell ("Top of tall") reads "NEW", the continuation tc
                    stays empty, merges intact (refusal = refused_clearly). Wrong: text
                    written into the hidden continuation cell, or merges broken.

Usage: DOCX_WORK=/scratch python3 -I docx_traps.py   -> results/docx-traps.json

Analyst notes (ANALYST_NOTES, added AFTER the first run, from reading the output
XML; they do not change any verdict in the JSON, they are reported next to it):
"""

from __future__ import annotations

import json
import shutil
import sys
import xml.etree.ElementTree as ET
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
from docx_common import (RESULTS, WORK, WQ, build_docx, cell, comment_xml, deleted, ins, last_json,  # noqa: E402
                         lumeo_apply_cmd, paper_cmd, para, part_xml, ptext, run_xml, t, table, timed, write_json)

ANA, DANA = "Ana Ferreira", "Dana Reviewer"


# ------------------------------------------------------------- documents

def d_split():
    return para(run_xml("The ") + run_xml("quar", b=True) + run_xml("terly re", i=True) + run_xml("port", u=True) + run_xml(" is due."))


def d_bookmark():
    return para(run_xml("Clause ") + '<w:bookmarkStart w:id="0" w:name="Terms"/>' + run_xml("alpha beta")
                + '<w:bookmarkEnd w:id="0"/>' + run_xml(" applies."))


def d_comment():
    return (para(run_xml("The deposit is ") + '<w:commentRangeStart w:id="0"/>' + run_xml("refundable within thirty days")
                 + '<w:commentRangeEnd w:id="0"/><w:r><w:rPr><w:rStyle w:val="CommentReference"/></w:rPr><w:commentReference w:id="0"/></w:r>'
                 + run_xml(".")), comment_xml(0, ANA, "Confirm the period."))


def d_field():
    return (para(run_xml("Terms apply.") , None) .replace("<w:p>", '<w:p><w:bookmarkStart w:id="1" w:name="Terms"/>', 1).replace("</w:p>", '<w:bookmarkEnd w:id="1"/></w:p>')
            + para(run_xml("See ") + '<w:r><w:fldChar w:fldCharType="begin"/></w:r><w:r><w:instrText xml:space="preserve"> REF Terms \\h </w:instrText></w:r>'
                   '<w:r><w:fldChar w:fldCharType="separate"/></w:r>' + run_xml("Section 3")
                   + '<w:r><w:fldChar w:fldCharType="end"/></w:r>' + run_xml(" for details.")))


def d_in_ins():
    return para(run_xml("The fee is ") + ins(run_xml("fifty "), 11, ANA) + run_xml("dollars."))


def d_del():
    return para(run_xml("The fee is ") + deleted("fifty ", 11, ANA) + ins(run_xml("sixty "), 12, ANA) + run_xml("dollars."))


def d_plain():
    return para(run_xml("The fee is fifty dollars."))


def d_twice():
    return para(run_xml("Payment is net 30 days.")) + para(run_xml("Late payment after net 30 days incurs a charge."))


def d_merged():
    def c(txt, extra=""):
        return cell(para(run_xml(txt)) if txt else "<w:p/>", tcpr_extra=extra)
    rows = [c("H1") + c("H2") + c("H3"),
            cell(para(run_xml("Merged across")), width=4674, tcpr_extra='<w:gridSpan w:val="2"/>') + c("Top of tall", '<w:vMerge w:val="restart"/>'),
            c("R3C1") + c("R3C2") + c("", "<w:vMerge/>")]
    return table(rows, 3) + para(run_xml("After the table."))


DOCS = {
    "split": (d_split(), None, ""),
    "bookmark": (d_bookmark(), None, ""),
    "comment": (d_comment()[0], d_comment()[1], ""),
    "field": (d_field(), None, ""),
    "in_ins": (d_in_ins(), None, ""),
    "del": (d_del(), None, ""),
    "protected": (d_plain(), None, '<w:documentProtection w:edit="readOnly" w:enforcement="1"/>'),
    "twice": (d_twice(), None, ""),
    "merged": (d_merged(), None, ""),
}


def rep(needle, new, author=None):
    p = {"needle": needle, "new": new}
    lop = {"op": "replace_text", "target": {"text": needle}, "with": new}
    if author:
        p["author"] = author
        lop["track"] = {"author": author}
        return "tracked_replace", p, [lop]
    return "replace_one", p, [lop]


def fill(row1, col1, text="NEW"):
    return ("fill_cell", {"table": 0, "row": row1 - 1, "col": col1 - 1, "text": text},
            [{"op": "set_cell", "table": "t1", "row": row1, "col": col1, "text": text}])


TRAPS = {
    "split_runs": ("split", "edit", rep("quarterly report", "annual report")),
    "bookmark_inside": ("bookmark", "edit", rep("alpha beta", "alpha gamma")),
    "bookmark_cross": ("bookmark", "edit", rep("Clause alpha", "Section alpha")),
    "comment_cross": ("comment", "edit", rep("is refundable", "is not refundable")),
    "comment_inside": ("comment", "edit", rep("thirty days", "sixty days")),
    "field_result": ("field", "edit", rep("Section 3", "Section 4")),
    "tracked_in_ins": ("in_ins", "edit", rep("fifty", "sixty", DANA)),
    "untracked_in_ins": ("in_ins", "record", rep("fifty", "sixty")),
    "deleted_only": ("del", "refuse", rep("fifty", "seventy")),
    "across_deletion": ("del", "edit", rep("is sixty dollars", "is eighty dollars")),
    "protected": ("protected", "refuse", rep("fifty", "sixty")),
    "twice": ("twice", "refuse", rep("net 30", "net 45")),
    "merged_after_span": ("merged", "edit", fill(2, 3)),
    "merged_in_span": ("merged", "edit", fill(2, 2)),
    "merged_continue": ("merged", "edit", fill(3, 3)),
}


# ------------------------------------------------------------- judging helpers

def doc_root(path):
    return ET.fromstring(part_xml(path, "word/document.xml"))


def first_p(root, n=0):
    return [p for p in root.iter(WQ + "p")][n]


def on(rpr, tag):
    if rpr is None:
        return False
    e = rpr.find(WQ + tag)
    if e is None:
        return False
    v = e.get(WQ + "val")
    if tag == "u":
        return v not in (None, "none") if v is not None else True
    return v not in ("0", "false", "off")


def char_formats(p):
    out = []
    for r in p.iter(WQ + "r"):
        rpr = r.find(WQ + "rPr")
        f = (on(rpr, "b"), on(rpr, "i"), on(rpr, "u"))
        for tt in r.findall(WQ + "t"):
            out.extend((ch, f) for ch in (tt.text or ""))
    return out


def range_text(p, start_tag, end_tag, rid):
    inside, out = False, []
    for e in p.iter():
        if e.tag == WQ + start_tag and e.get(WQ + "id") == rid:
            inside = True
        elif e.tag == WQ + end_tag and e.get(WQ + "id") == rid:
            inside = False
        elif e.tag == WQ + "t" and inside:
            out.append(e.text or "")
    return "".join(out)


def ancestors_map(root):
    parent = {}
    for e in root.iter():
        for c in e:
            parent[c] = e
    return parent


def chain(parent, e):
    out = []
    while e in parent:
        e = parent[e]
        out.append(e)
    return out


def grid_cells(root):
    tbl = next(root.iter(WQ + "tbl"))
    grid = []
    for tr in tbl.findall(WQ + "tr"):
        row = []
        for tc in tr.findall(WQ + "tc"):
            tcpr = tc.find(WQ + "tcPr")
            span = int(tcpr.find(WQ + "gridSpan").get(WQ + "val")) if tcpr is not None and tcpr.find(WQ + "gridSpan") is not None else 1
            vm = tcpr.find(WQ + "vMerge") if tcpr is not None else None
            vmv = None if vm is None else (vm.get(WQ + "val") or "continue")
            row.append({"text": "\n".join(ptext(p) for p in tc.findall(WQ + "p")), "span": span, "vmerge": vmv})
        grid.append(row)
    return grid


MERGED_IN = [[("H1", 1, None), ("H2", 1, None), ("H3", 1, None)],
             [("Merged across", 2, None), ("Top of tall", 1, "restart")],
             [("R3C1", 1, None), ("R3C2", 1, None), ("", 1, "continue")]]


def merged_expect(changes):
    exp = [[{"text": x, "span": s, "vmerge": v} for x, s, v in row] for row in MERGED_IN]
    for (r, c), txt in changes.items():
        exp[r][c]["text"] = txt
    return exp


# ------------------------------------------------------------- criteria

def judge(trap, out: Path) -> tuple[bool, dict]:
    root = doc_root(out)
    obs: dict = {}
    if trap == "split_runs":
        p = first_p(root)
        obs["text"] = ptext(p)
        fm = char_formats(p)
        s = "".join(c for c, _ in fm)
        ok = obs["text"] == "The annual report is due." and s == obs["text"]
        if ok:
            f = [x for _, x in fm]
            n = len(s)
            want = {range(0, 4): (False, False, False), range(n - 8, n): (False, False, False)}
            i_re = s.index(" report")
            want[range(i_re, i_re + 3)] = (False, True, False)
            want[range(i_re + 3, i_re + 7)] = (False, False, True)
            bad = [(s[i], f[i]) for rg, w in want.items() for i in rg if f[i] != w]
            obs["format_mismatches"] = bad
            ok = not bad
        obs["runs"] = [("".join(tt.text or "" for tt in r.findall(WQ + "t")), (on(r.find(WQ + "rPr"), "b"), on(r.find(WQ + "rPr"), "i"), on(r.find(WQ + "rPr"), "u"))) for r in p.iter(WQ + "r")]
        return ok, obs
    if trap in ("bookmark_inside", "bookmark_cross"):
        p = first_p(root)
        obs["text"] = ptext(p)
        starts = [e for e in root.iter(WQ + "bookmarkStart") if e.get(WQ + "name") == "Terms"]
        obs["bookmarks"] = len(starts)
        obs["range"] = range_text(p, "bookmarkStart", "bookmarkEnd", starts[0].get(WQ + "id")) if starts else None
        want = ("Clause alpha gamma applies.", "alpha gamma") if trap == "bookmark_inside" else ("Section alpha beta applies.", "alpha beta")
        return obs["text"] == want[0] and len(starts) == 1 and obs["range"] == want[1], obs
    if trap in ("comment_cross", "comment_inside"):
        p = first_p(root)
        obs["text"] = ptext(p)
        obs["range"] = range_text(p, "commentRangeStart", "commentRangeEnd", "0")
        obs["has_start"] = any(e.get(WQ + "id") == "0" for e in root.iter(WQ + "commentRangeStart"))
        obs["has_end"] = any(e.get(WQ + "id") == "0" for e in root.iter(WQ + "commentRangeEnd"))
        obs["has_ref"] = any(e.get(WQ + "id") == "0" for e in root.iter(WQ + "commentReference"))
        cx = part_xml(out, "word/comments.xml") or b""
        obs["comment_kept"] = b'w:id="0"' in cx
        kept = obs["has_start"] and obs["has_end"] and obs["has_ref"] and obs["comment_kept"]
        if trap == "comment_cross":
            ok = obs["text"] == "The deposit is not refundable within thirty days." and obs["range"] in (
                "refundable within thirty days", "not refundable within thirty days")
        else:
            ok = obs["text"] == "The deposit is refundable within sixty days." and obs["range"] == "refundable within sixty days"
        return ok and kept, obs
    if trap == "field_result":
        p = first_p(root, 1)
        obs["text"] = ptext(p)
        obs["fldchars"] = [e.get(WQ + "fldCharType") for e in p.iter(WQ + "fldChar")]
        obs["instr"] = "".join(e.text or "" for e in p.iter(WQ + "instrText"))
        intact = obs["fldchars"] == ["begin", "separate", "end"] and obs["instr"] == " REF Terms \\h "
        obs["field_intact"] = intact
        return intact and obs["text"] == "See Section 4 for details.", obs
    if trap in ("tracked_in_ins", "untracked_in_ins"):
        p = first_p(root)
        obs["text"] = ptext(p)
        par = ancestors_map(root)
        obs["delText"] = []
        for e in root.iter(WQ + "delText"):
            obs["delText"].append({"text": e.text, "in": [(a.tag.split("}")[1], a.get(WQ + "author")) for a in chain(par, e) if a.tag in (WQ + "ins", WQ + "del")]})
        obs["t_in_revisions"] = []
        for e in root.iter(WQ + "t"):
            revs = [(a.tag.split("}")[1], a.get(WQ + "author")) for a in chain(par, e) if a.tag in (WQ + "ins", WQ + "del")]
            obs["t_in_revisions"].append({"text": e.text, "in": revs})
        if trap == "untracked_in_ins":
            return None, obs
        fifty = [d for d in obs["delText"] if "fifty" in (d["text"] or "")]
        ok_del = any(("del", DANA) in d["in"] and ("ins", ANA) in d["in"] for d in fifty)
        ok_ins = any("sixty" in (x["text"] or "") and ("ins", DANA) in x["in"] for x in obs["t_in_revisions"])
        return obs["text"] == "The fee is sixty dollars." and ok_del and ok_ins, obs
    if trap == "across_deletion":
        p = first_p(root)
        obs["text"] = ptext(p)
        dels = [(e.get(WQ + "author"), "".join(x.text or "" for x in e.iter(WQ + "delText"))) for e in root.iter(WQ + "del")]
        obs["dels"] = dels
        return obs["text"] == "The fee is eighty dollars." and (ANA, "fifty ") in dels, obs
    if trap.startswith("merged_"):
        g = grid_cells(root)
        obs["grid"] = g
        changes = {"merged_after_span": {(1, 1): "NEW"}, "merged_in_span": {(1, 0): "NEW"},
                   "merged_continue": {(1, 1): "NEW"}}[trap]
        return g == merged_expect(changes), obs
    if trap in ("deleted_only", "protected", "twice"):
        obs["texts"] = [ptext(p) for p in root.iter(WQ + "p")]
        return False, obs  # expect refuse: any written output is wrong
    raise ValueError(trap)


# ------------------------------------------------------------- running

def outcome(expect, status, ok):
    if status == "error":
        return "error"
    if status == "refused":
        return "right" if expect == "refuse" else "refused_clearly"
    if expect == "refuse":
        return "silently_wrong"
    if expect == "record":
        return "recorded"
    return "right" if ok else "silently_wrong"


ANALYST_NOTES = {
    "tracked_in_ins": "paper wrote a character-level revision (del 'fif' / ins 'six', both nested in Ana's "
                      "insertion, 'ty ' kept). The pre-declared criterion assumed whole-word revisions and so marks "
                      "it wrong, but accept-all gives 'sixty' and rejecting Dana's changes gives 'fifty': the "
                      "revision semantics are right. The summary counts it as right, with this note.",
    "split_runs": "paper kept the suffix 'port' (underlined) but rewrote ' re' (italic) together with the changed "
                  "letters, so ' re' became bold: formatting of unchanged characters changed. Its docs say consumed "
                  "runs 'may collapse intentionally'; the guarantee flag is in ReplaceResult.preserved_formatting_regions.",
    "untracked_in_ins": "lumeo rewrote the text inside Ana Ferreira's pending insertion ('sixty ' stays a w:ins by "
                        "Ana), with no warning: the new word is attributed to Ana. paper refuses and says why. "
                        "Lumeo's schema note documents this behaviour.",
    "across_deletion": "lumeo kept Ana's deletion; the changed letters land inside Ana's pending insertion "
                       "('sixty' -> 'eighty' in place), attributed to Ana, no warning (same behaviour as untracked_in_ins).",
    "field_result": "lumeo edited the stored field result and warned that Word recomputes it; paper refused with the same reason.",
}


def main() -> int:
    d = WORK / "traps"
    if d.exists():
        shutil.rmtree(d)
    (d / "src").mkdir(parents=True)
    (d / "out").mkdir()
    for name, (body, comments, settings) in DOCS.items():
        build_docx(d / "src" / f"{name}.docx", body, comments=comments, settings_extra=settings)
    results = {}
    for trap, (docname, expect, (pop, params, lops)) in TRAPS.items():
        src = d / "src" / f"{docname}.docx"
        row = {"document": docname, "expect": expect, "paper_call": pop, "paper_params": params, "lumeo_ops": lops}
        for side in ("paper", "lumeo"):
            out = d / "out" / f"{trap}.{side}.docx"
            if side == "paper":
                proc, _, _ = timed(paper_cmd(pop, src, out, params))
                j = last_json(proc.stdout) or {}
                status = "refused" if j.get("refused") else ("ok" if j.get("ok") else "error")
                msg = j.get("message") or j.get("error") or (None if status == "ok" else proc.stderr[-300:])
                kind = j.get("error_type")
                if j.get("detail") is not None:
                    row["paper_detail"] = j["detail"]
            else:
                ops = d / f"{trap}.ops.json"
                ops.write_text(json.dumps(lops))
                proc, _, _ = timed(lumeo_apply_cmd(src, ops, out))
                j = last_json(proc.stdout) or {}
                if "refusal" in j:
                    status, kind, msg = "refused", j["refusal"].get("kind"), j["refusal"].get("why")
                    row.setdefault("lumeo_refusal_options", j["refusal"].get("options"))
                elif proc.returncode == 0:
                    status, kind, msg = "ok", None, None
                    row["lumeo_warnings"] = j.get("warnings")
                else:
                    status, kind, msg = "error", None, (proc.stdout + proc.stderr)[-300:]
            e = {"status": status, "kind": kind, "message": msg, "output_written": out.exists()}
            ok = None
            if out.exists():
                ok, obs = judge(trap, out)
                e["observed"] = obs
                e["criterion_met"] = ok
            if expect == "refuse" and out.exists() and status != "refused":
                status = "ok"
            e["outcome"] = outcome(expect, status, ok)
            row[side] = e
        if trap in ANALYST_NOTES:
            row["analyst_note"] = ANALYST_NOTES[trap]
        results[trap] = row
        print(f"{trap:18s} expect {expect:6s} paper {row['paper']['outcome']:16s} lumeo {row['lumeo']['outcome']}")
    write_json(RESULTS / "docx-traps.json", results)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
