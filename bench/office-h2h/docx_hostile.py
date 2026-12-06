"""Measurement 1 (docx): unsafe packages, now that Lumeo has a real Word engine.

Decided before the first run (phase-4 rule 2).

hostile.py (last run when Lumeo's docx support was a read-only generic engine)
is re-run for docx only, with its own functions, and extended:

Sets
  corpus          tests/corpus/hostile/*.zip copied to .docx (hostile.py's set).
  wrapped_paper   hostile.py's variants() on hostile.py's docx base (a Paper eval
                  fixture, as before, so the rows compare with results/hostile.json).
  wrapped_gen     the same variants on a generated document (docx_common writer:
                  "The fee is fifty dollars."), so no row depends on a Paper input.
  xml             docx-specific XML attacks on the generated document's
                  word/document.xml:
                    dtd_entity_expansion  a DOCTYPE with 9 levels of 10x nested
                                          entities ("billion laughs"), used in a w:t
                    external_entity       a DOCTYPE with an external entity
                                          SYSTEM "file:///etc/passwd", used in a w:t
                    deep_nesting          20,000 nested w:sdt / w:sdtContent
                                          around one paragraph
Per variant and side, four runs, each one process under /usr/bin/time -l:
  lumeo check     `lumeo-office check FILE` (as hostile.py)
  lumeo apply     `lumeo-office apply FILE --ops [replace W -> "Kestrel"] --out OUT`
  paper open      hostile.py's paper_open.py: docx.Document(FILE) + Document.save
  paper edit      docx_paper_op.py replace_one W -> "Kestrel" + patch_save
W is "fifty" in the generated document and docx_preserve.pick_word() of the
Paper base. Recorded: verdict (accepted = exit 0 / saved; refused = typed
refusal or exception before saving; the kind or exception text), peak RSS, wall
time; for saved outputs: hostile part names carried into the output (as
hostile.py), and for external_entity whether the output contains "root:" (the
first bytes of /etc/passwd), i.e. whether the file's contents leaked in.
"Refused" is the safe outcome for every variant except control_valid and the
corpus valid_minimal (which has no document, so a refusal there is expected too).

Usage: DOCX_WORK=/scratch python3 -I docx_hostile.py   -> results/docx-hostile.json
"""

from __future__ import annotations

import json
import shutil
import sys
import zipfile
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import hostile  # noqa: E402
from common import HOSTILE  # noqa: E402
from docx_common import (RESULTS, WORK, build_docx, last_json, lumeo_apply_cmd, paper_cmd, para, run_xml,  # noqa: E402
                         timed, write_json)
from docx_preserve import pick_word  # noqa: E402

NEW = "Kestrel"


def lumeo_apply(path: Path, word: str, d: Path) -> dict:
    ops = d / "ops.json"
    ops.write_text(json.dumps([{"op": "replace_text", "target": {"text": word}, "with": NEW}]))
    out = d / (path.stem + ".lumeo-out.docx")
    p, rss, wall = timed(lumeo_apply_cmd(path, ops, out), timeout=600)
    res = {"exit": p.returncode, "peak_rss_bytes": rss, "wall_s": wall}
    j = last_json(p.stdout) or {}
    if "refusal" in j:
        res.update(verdict="refused", kind=j["refusal"].get("kind"), why=(j["refusal"].get("why") or "")[:200])
    elif p.returncode == 0 and out.exists():
        res["verdict"] = "accepted"
    else:
        res.update(verdict=f"error exit {p.returncode}", stderr=(p.stderr or p.stdout)[-300:])
    res.update(saved_facts(out))
    return res


def paper_edit(path: Path, word: str, d: Path) -> dict:
    out = d / (path.stem + ".paper-out.docx")
    p, rss, wall = timed(paper_cmd("replace_one", path, out, {"needle": word, "new": NEW}), timeout=600)
    j = last_json(p.stdout) or {"raw": p.stdout[-300:], "stderr": p.stderr[-300:]}
    res = {"peak_rss_bytes": rss, "wall_s": wall}
    if j.get("ok") and out.exists():
        res["verdict"] = "accepted"
    else:
        res["verdict"] = "refused"
        res["why"] = (j.get("error_type", "") + ": " + (j.get("message") or j.get("error") or "")).strip(": ")[:300]
    res.update(saved_facts(out))
    return res


def saved_facts(out: Path) -> dict:
    if not out.exists():
        return {}
    facts = {}
    try:
        with zipfile.ZipFile(out) as z:
            names = z.namelist()
            facts["hostile_parts_in_saved_output"] = [n for n in names if n.startswith("/") or ".." in n.split("/") or "bomb" in n or n.isupper()]
            facts["etc_passwd_leaked"] = any(b"root:" in z.read(n) for n in names if n.endswith(".xml"))
    except zipfile.BadZipFile:
        facts["saved_output_not_a_zip"] = True
    out.unlink()
    return facts


def xml_variants(base: Path, d: Path) -> dict[str, Path]:
    v = {}
    main = "word/document.xml"

    def inject(name, fn):
        p = d / f"{name}.docx"
        hostile.rebuild(base, p, replace=(main, fn))
        v[name] = p

    ents = '<!ENTITY lol0 "lol">' + "".join(f'<!ENTITY lol{i} "{("&lol%d;" % (i - 1)) * 10}">' for i in range(1, 10))

    def laughs(x: bytes) -> bytes:
        decl, rest = x.split(b"?>", 1)
        rest = rest.replace(b"fifty", b"fifty &lol9;", 1)
        return decl + b"?>" + f"<!DOCTYPE w:document [{ents}]>".encode() + rest

    def xxe(x: bytes) -> bytes:
        decl, rest = x.split(b"?>", 1)
        rest = rest.replace(b"fifty", b"fifty &ext;", 1)
        return decl + b'?><!DOCTYPE w:document [<!ENTITY ext SYSTEM "file:///etc/passwd">]>' + rest

    def deep(x: bytes) -> bytes:
        n = 20000
        open_ = b"<w:sdt><w:sdtContent>" * n
        close = b"</w:sdtContent></w:sdt>" * n
        return x.replace(b"<w:body>", b"<w:body>" + open_ + b"<w:p><w:r><w:t>deep</w:t></w:r></w:p>" + close, 1)

    inject("dtd_entity_expansion", laughs)
    inject("external_entity", xxe)
    inject("deep_nesting", deep)
    return v


def row_for(p: Path, word: str, d: Path) -> dict:
    out = d / (p.stem + ".open-out.docx")
    r = {"input_bytes": p.stat().st_size,
         "lumeo_check": hostile.lumeo_check(p),
         "lumeo_apply": lumeo_apply(p, word, d),
         "paper_open": hostile.paper_open("docx", p, out),
         "paper_edit": paper_edit(p, word, d)}
    if out.exists():
        r["paper_open"].update({k: v for k, v in saved_facts(out).items() if k == "etc_passwd_leaked"})
    return r


def main() -> int:
    base = WORK / "hostile"
    if base.exists():
        shutil.rmtree(base)
    base.mkdir(parents=True)
    gen = build_docx(base / "generated_base.docx", para(run_xml("The fee is fifty dollars.")))
    paper_base = hostile.BASES["docx"]
    paper_word = pick_word(paper_base)
    results = {"bases": {"wrapped_paper": {"file": paper_base.name, "word": paper_word},
                         "wrapped_gen": {"file": "generated", "word": "fifty"}}}
    sets = {}
    d = base / "corpus"
    d.mkdir()
    corpus = {}
    for z in sorted(HOSTILE.glob("*.zip")):
        p = d / (z.stem + ".docx")
        shutil.copy2(z, p)
        corpus[z.stem] = (p, "fifty")
    sets["corpus"] = corpus
    for name, b, word in (("wrapped_paper", paper_base, paper_word), ("wrapped_gen", gen, "fifty")):
        d = base / name
        d.mkdir()
        hb = hostile.BASES["docx"]
        hostile.BASES["docx"] = b
        try:
            sets[name] = {k: (p, word) for k, p in hostile.variants("docx", d).items()}
        finally:
            hostile.BASES["docx"] = hb
    d = base / "xml"
    d.mkdir()
    sets["xml"] = {k: (p, "fifty") for k, p in xml_variants(gen, d).items()}
    for set_name, items in sets.items():
        results[set_name] = {}
        for name, (p, word) in items.items():
            r = row_for(p, word, p.parent)
            results[set_name][name] = r
            print(f"{set_name:13s} {name:30s} check={r['lumeo_check']['verdict']:9s} apply={r['lumeo_apply']['verdict']:9s} "
                  f"paper_open={r['paper_open']['verdict']:9s} paper_edit={r['paper_edit']['verdict']:9s} "
                  f"rss MB lumeo={(r['lumeo_apply']['peak_rss_bytes'] or 0) / 2**20:.0f} paper={(r['paper_edit']['peak_rss_bytes'] or 0) / 2**20:.0f}",
                  flush=True)
            if "bomb" in name:
                p.unlink()
    write_json(RESULTS / "docx-hostile.json", results)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
