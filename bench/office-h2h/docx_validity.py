"""Measurement 4 (docx): do the outputs open in a word processor and show the edit?

Decided before the first run (phase-4 rule 2).

Word is not available. LibreOffice Writer 25.x runs headless inside the Docker
image lumeo-lo-writer:1 (python:3.13-slim + libreoffice-writer; --network none).
Each file is converted twice (one soffice per file, 900 s timeout, file-size cap): to UTF-8 text, and re-saved as
.docx by LibreOffice (its "MS Word 2007 XML" filter), so comments and tracked
changes, which the text export does not show, can be checked in what LibreOffice
itself read and wrote back.

Files: every output kept by docx_perf.py ($DOCX_WORK/perf/out, paper and lumeo)
and docx_preserve.py ($DOCX_WORK/preserve/out), plus their inputs as controls
(a control that fails means the instrument, not a library, failed).

"opens": the text conversion produced a non-empty file.
"shows the edit" (per operation; LO-docx = the re-saved .docx):
  replace_one           txt contains "the Marlowe clause" and not "the Halvorsen clause"
  tracked_replace       LO-docx has a w:ins by "Dana Reviewer" whose text has "Marlowe"
                        and a w:del by "Dana Reviewer" (text export shows both sides)
  replace_all           txt: "maintenance window" occurs as often as "service window"
                        did in the input's txt, and "service window" not at all
  insert_after          txt has "Inserted paragraph for the benchmark." on the line
                        after "Delivery schedule"
  add_comment           LO-docx comments.xml contains "Check this clause."
  accept_author         LO-docx has no w:ins / w:del by "Bo Lindqvist" and still has
                        revisions by both other authors
  fill_cell             txt contains "filled"
  preserve (one word)   txt contains "Kestrel" and not the replaced word
For a txt line comparison, lines are stripped of surrounding white space.

Usage: DOCX_WORK=/scratch python3 -I docx_validity.py   -> results/docx-validity.json
"""

from __future__ import annotations

import json
import re
import shutil
import subprocess
import sys
import zipfile
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
from docx_common import LO_IMAGE, RESULTS, WORK, write_json  # noqa: E402

A, B = "Dana Reviewer", "Bo Lindqvist"


def convert(files: list[Path], outdir: Path) -> dict:
    if outdir.exists():
        shutil.rmtree(outdir)
    (outdir / "in").mkdir(parents=True)
    for f in files:
        shutil.copy2(f, outdir / "in" / f.name)
    # One soffice per file, each under `timeout 900` and a 1 GB file-size limit, so one
    # file that makes LibreOffice loop cannot stall the batch or fill the disk.
    sh = ("cd /w/in && export HOME=/tmp && ulimit -f 2000000 && for f in *.docx; do "
          "timeout 900 soffice --headless --norestore --convert-to 'txt:Text (encoded):UTF8' --outdir /w/txt \"$f\" >> /w/txt.log 2>&1 || echo \"FAILED txt $f exit $?\" >> /w/txt.log; "
          "timeout 900 soffice --headless --norestore --convert-to 'docx:MS Word 2007 XML' --outdir /w/lodocx \"$f\" >> /w/docx.log 2>&1 || echo \"FAILED docx $f exit $?\" >> /w/docx.log; "
          "rm -f /w/txt/*.tmp /w/lodocx/*.tmp; done; true")
    p = subprocess.run(["docker", "run", "--rm", "--network", "none", "-v", f"{outdir}:/w", LO_IMAGE, "sh", "-c", sh],
                       capture_output=True, text=True, timeout=7200)
    return {"exit": p.returncode, "stderr": p.stderr[-500:],
            "txt_log": (outdir / "txt.log").read_text()[-3000:] if (outdir / "txt.log").exists() else None,
            "docx_log": (outdir / "docx.log").read_text()[-3000:] if (outdir / "docx.log").exists() else None}


def txt_of(outdir: Path, name: str) -> str | None:
    f = outdir / "txt" / (Path(name).stem + ".txt")
    return f.read_text(encoding="utf-8", errors="replace") if f.exists() else None


def lodocx(outdir: Path, name: str, part: str) -> str | None:
    f = outdir / "lodocx" / name
    if not f.exists():
        return None
    try:
        with zipfile.ZipFile(f) as z:
            return z.read(part).decode("utf-8", "replace") if part in z.namelist() else ""
    except zipfile.BadZipFile:
        return None


def revs(xml: str) -> list[tuple[str, str, str]]:
    """(tag, author, inner xml) of every w:ins / w:del in LibreOffice's re-saved document.xml."""
    out = []
    for m in re.finditer(r'<w:(ins|del)\b([^>]*)>(.*?)</w:\1>', xml, re.S):
        a = re.search(r'w:author="([^"]*)"', m.group(2))
        out.append((m.group(1), a.group(1) if a else "", m.group(3)))
    return out


def shows(op: str, txt: str, outdir: Path, name: str, src_txt: str | None, word: str | None) -> tuple[bool, dict]:
    obs: dict = {}
    lines = [ln.strip() for ln in txt.splitlines()]
    if op == "replace_one":
        return "the Marlowe clause" in txt and "the Halvorsen clause" not in txt, obs
    if op == "tracked_replace":
        r = revs(lodocx(outdir, name, "word/document.xml") or "")
        obs["dana_revisions"] = [(t, x[:120]) for t, a, x in r if a == A]
        ok = any(t == "ins" and "Marlowe" in x for t, a, x in r if a == A) and any(t == "del" for t, a, _ in r if a == A)
        return ok, obs
    if op == "replace_all":
        obs["before"] = src_txt.count("service window") if src_txt else None
        obs["new"], obs["left"] = txt.count("maintenance window"), txt.count("service window")
        return obs["before"] is not None and obs["new"] == obs["before"] and obs["left"] == 0, obs
    if op == "insert_after":
        idx = [i for i, ln in enumerate(lines) if ln == "Delivery schedule"]
        obs["next_line"] = lines[idx[0] + 1] if idx and idx[0] + 1 < len(lines) else None
        return obs["next_line"] == "Inserted paragraph for the benchmark.", obs
    if op == "add_comment":
        c = lodocx(outdir, name, "word/comments.xml")
        return c is not None and "Check this clause." in c, obs
    if op == "accept_author":
        r = revs(lodocx(outdir, name, "word/document.xml") or "")
        authors = {a for _, a, _ in r}
        obs["authors_left"] = sorted(authors)
        return B not in authors and {"Ana Ferreira", "Chidi Okafor"} <= authors, obs
    if op == "fill_cell":
        return "filled" in txt, obs
    if op == "preserve":
        return "Kestrel" in txt and (word is None or word not in txt), obs
    raise ValueError(op)


def main() -> int:
    results = {"image": LO_IMAGE}
    lo_version = subprocess.run(["docker", "run", "--rm", "--network", "none", LO_IMAGE, "soffice", "--version"],
                                capture_output=True, text=True, timeout=300)
    results["libreoffice"] = lo_version.stdout.strip()
    # perf outputs
    perf_dir = WORK / "perf"
    outs = sorted((perf_dir / "out").glob("*.docx"))
    srcs = sorted((perf_dir / "src").glob("*.docx"))
    od = WORK / "validity" / "perf"
    results["perf_convert"] = convert(outs + srcs, od)
    rows = {}
    for s in srcs:
        t = txt_of(od, s.name)
        rows[f"control:{s.name}"] = {"opens": bool(t), "chars": len(t or "")}
    for f in outs:
        doc, op, lib = f.name.split(".")[:3]
        t = txt_of(od, f.name)
        row = {"doc": doc, "op": op, "lib": lib, "opens": bool(t), "chars": len(t or "")}
        if t:
            row["shows_edit"], row["observed"] = shows(op, t, od, f.name, txt_of(od, f"{doc}.docx"), None)
        rows[f.name] = row
        print(f"{f.name:45s} opens={row['opens']} edit={row.get('shows_edit')}", flush=True)
    results["perf"] = rows
    # preserve outputs
    pres = json.loads((RESULTS / "docx-preserve.json").read_text())
    pdir = WORK / "preserve" / "out"
    outs = sorted(pdir.glob("*.docx"))
    from common import REPO
    srcs = sorted({REPO / v["file"] for v in pres.values()})
    od = WORK / "validity" / "preserve"
    results["preserve_convert"] = convert(outs + srcs, od)
    rows = {}
    for s in srcs:
        t = txt_of(od, s.name)
        rows[f"control:{s.name}"] = {"opens": bool(t), "chars": len(t or "")}
    for f in outs:
        stem, lib = f.name.rsplit(".", 2)[0], f.name.rsplit(".", 2)[1]
        word = pres.get(stem + ".docx", {}).get("word")
        t = txt_of(od, f.name)
        row = {"file": stem, "lib": lib, "word": word, "opens": bool(t), "chars": len(t or "")}
        if t:
            row["shows_edit"], _ = shows("preserve", t, od, f.name, None, word)
        rows[f.name] = row
        print(f"{f.name[:60]:60s} opens={row['opens']} edit={row.get('shows_edit')}", flush=True)
    results["preserve"] = rows
    write_json(RESULTS / "docx-validity.json", results)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
