"""Print the markdown tables of DOCX-H2H.md from results/docx-*.json."""

import json
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
from common import RESULTS  # noqa: E402


def load(name):
    return json.loads((RESULTS / name).read_text())


def mb(b):
    return f"{b / 2**20:.0f}" if b else "-"


def hostile():
    h = load("docx-hostile.json")
    print("| set | variant | lumeo check | lumeo apply | paper open+save | paper edit+patch_save | peak RSS MB lumeo apply / paper edit |")
    print("|---|---|---|---|---|---|---|")
    for s in ("corpus", "wrapped_paper", "wrapped_gen", "xml"):
        for n, r in h[s].items():
            def v(x):
                return x["verdict"] + (f" ({x.get('kind')})" if x.get("kind") else "")
            print(f"| {s} | {n} | {v(r['lumeo_check'])} | {v(r['lumeo_apply'])} | {r['paper_open']['verdict']} | "
                  f"{r['paper_edit']['verdict']} | {mb(r['lumeo_apply']['peak_rss_bytes'])} / {mb(r['paper_edit']['peak_rss_bytes'])} |")


def perf():
    p = load("docx-perf.json")
    print("| document | operation | paper s | lumeo s | lumeo --no-verify s | paper MB | lumeo MB | edit check paper / lumeo | parts changed paper / lumeo | paper open+edit+save s, no import (last run only) |")
    print("|---|---|---|---|---|---|---|---|---|---|")
    for k, row in p["ops"].items():
        doc, op = k.split("/")
        pa, lu, nv = row["paper"], row["lumeo"], row["lumeo-nv"]
        ph = pa.get("result", {}).get("phases_s") or {}
        noimp = round(ph.get("open", 0) + ph.get("edit", 0) + ph.get("save", 0), 3) if ph else "-"

        def parts(e):
            i = e.get("integrity")
            return f"{len(i['changed']) + len(i['added']) + len(i['removed'])}" if i else "-"
        print(f"| {doc} | {op} | {pa['median_wall_s']} | {lu['median_wall_s']} | {nv['median_wall_s']} | {pa['median_peak_rss_mb']} | "
              f"{lu['median_peak_rss_mb']} | {pa['check']['pass']} / {lu['check']['pass']} | {parts(pa)} / {parts(lu)} | {noimp} |")


def preserve():
    p = load("docx-preserve.json")
    print("| file | word | paper | lumeo | paper parts changed | lumeo parts changed | only document.xml (paper / lumeo) | bytes changed (paper / lumeo) |")
    print("|---|---|---|---|---|---|---|---|")
    for k, r in p.items():
        if "skipped" in r:
            print(f"| {k} | - | skipped | skipped | | | | |")
            continue
        pa, lu = r["paper"], r["lumeo"]
        print(f"| {k[:58]} | {r['word']} | {pa['status']} | {lu['status']} | {', '.join(pa.get('parts_changed', []) + pa.get('parts_added', []))} | "
              f"{', '.join(lu.get('parts_changed', []) + lu.get('parts_added', []))} | {pa.get('only_document_xml_changed', '-')} / {lu.get('only_document_xml_changed', '-')} | "
              f"{pa.get('bytes_changed', '-')} / {lu.get('bytes_changed', '-')} |")


def validity():
    v = load("docx-validity.json")
    for sec in ("perf", "preserve"):
        rows = v[sec]
        ctrl = [r for k, r in rows.items() if k.startswith("control:")]
        print(f"{sec}: controls open {sum(r['opens'] for r in ctrl)}/{len(ctrl)}")
        for lib in ("paper", "lumeo"):
            rs = [r for k, r in rows.items() if not k.startswith("control:") and r["lib"] == lib]
            bad = [k for k, r in rows.items() if not k.startswith("control:") and r["lib"] == lib and not (r["opens"] and r.get("shows_edit"))]
            print(f"  {lib}: opens {sum(r['opens'] for r in rs)}/{len(rs)}, shows edit {sum(bool(r.get('shows_edit')) for r in rs)}/{len(rs)}; failing: {bad}")


def traps():
    t = load("docx-traps.json")
    print("| trap | expect | paper | lumeo | paper message / note |")
    print("|---|---|---|---|---|")
    for k, r in t.items():
        msg = r["paper"].get("message") or ""
        print(f"| {k} | {r['expect']} | {r['paper']['outcome']} | {r['lumeo']['outcome']} | {msg[:110]} |")


def readsize():
    r = load("docx-readsize.json")
    print("| document | lumeo written | lumeo read (outline + read comments + read revisions) | paper written (script) | paper read (script output) | lumeo outline alone | paper outline().to_dict() |")
    print("|---|---|---|---|---|---|---|")
    for n, d in r["docs"].items():
        print(f"| {n} | {d['lumeo_equivalent']['written_chars']} | {d['lumeo_equivalent']['read_chars']:,} | {d['paper_equivalent']['written_chars']} | "
              f"{d['paper_equivalent']['read_chars']:,} | {d['lumeo']['outline']['output_chars']:,} | {d['paper']['outline_to_dict_chars']:,} |")
    print(r["guides_chars"])


for name, fn in (("hostile", hostile), ("perf", perf), ("preserve", preserve), ("validity", validity), ("traps", traps), ("readsize", readsize)):
    print(f"\n## {name}\n")
    try:
        fn()
    except FileNotFoundError as e:
        print(f"(missing: {e})")
