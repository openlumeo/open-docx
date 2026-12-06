"""Shared helpers for the Lumeo vs paper-docx head-to-head (docx_*.py).

Standard library only. Run every script with `python3 -I`.

  - a small WordprocessingML writer for generated documents (no Paper fixture
    text, no python-docx template: both libraries open the same neutral bytes)
  - text views of document.xml read with xml.etree (current text: w:t, w:tab;
    pending deletions are not current text)
  - a timed runner (/usr/bin/time -l), and the Lumeo / paper-docx invocations
  - LibreOffice Writer headless conversion inside the Docker image lumeo-lo-writer:1

Generated parts follow Word's serialization habits: the declaration Word writes
followed by CRLF, and no white space between elements. (Changed after the first
smoke run of docx_perf.py: styles.xml had newlines between elements, which Word
never writes, and paper-docx's patch_save rewrote styles.xml because of them. The
fix removes an artifact that counted against paper-docx.)

$DOCX_WORK names the scratch folder (default bench/office-h2h/work/docx). Large
generated files and outputs go there, never into the repository.
"""

from __future__ import annotations

import json
import os
import random
import re
import statistics
import subprocess
import sys
import xml.etree.ElementTree as ET
import zipfile
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
from common import HERE, REPO, RESULTS, lumeo_bin, run, write_json  # noqa: E402,F401

WORK = Path(os.environ.get("DOCX_WORK", str(HERE / "work" / "docx")))
PAPER_DOCX_PY = HERE / "venvs" / "paper-docx" / "bin" / "python"
PAPER_OP = HERE / "docx_paper_op.py"
LO_IMAGE = os.environ.get("DOCX_LO_IMAGE", "lumeo-lo-writer:1")  # python:3.13-slim + libreoffice-writer (agent-ab-base:1 has Calc only)

W = "http://schemas.openxmlformats.org/wordprocessingml/2006/main"
R = "http://schemas.openxmlformats.org/officeDocument/2006/relationships"
WQ = "{%s}" % W
NS = f'xmlns:w="{W}" xmlns:r="{R}"'
XML = '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>\r\n'  # as Word writes it

# ---------------------------------------------------------------- writer

VOCAB = (
    "account action address advice agreement amount answer area balance basis board budget "
    "building business capacity carrier change channel charge check claim client code "
    "committee community condition contact content contract control cost council county "
    "course credit customer data date decision delay demand department deposit design detail "
    "development device director district document duty effect energy entry equipment estimate "
    "event evidence exchange expense facility factor feature figure file finance floor form "
    "framework fund future garden grant group growth guidance habit harbour health history "
    "holder hour house income index industry input inquiry item journey judge kitchen label "
    "labour land layer lease level library licence limit line list load loan location machine "
    "manager margin market material matter meeting member method model month motion network "
    "notice number object office operator option order owner package panel parcel partner "
    "payment period permit person phase plan policy portion position power practice premium "
    "price process product profile program project property proposal provider purpose quality "
    "quarter question range rate reader record region register report request resource result "
    "review right river route rule safety sample schedule scope season sector security series "
    "service session share signal site source space staff stage standard station status step "
    "stock storage store street structure subject supply support surface survey system table "
    "target task team term test theme threshold ticket timber total track trade traffic training "
    "transfer travel treaty trust unit update usage user value vehicle venue version vessel "
    "visit volume voucher warrant water week weight worker year zone"
).split()
VERBS = (
    "covers lists records sets shows notes keeps holds moves names marks links tracks checks "
    "lowers raises limits opens closes follows meets reaches supports replaces extends"
).split()
FORBIDDEN = ("service window", "halvorsen", "marlowe", "delivery schedule")


def esc(s: str) -> str:
    return s.replace("&", "&amp;").replace("<", "&lt;").replace(">", "&gt;").replace('"', "&quot;")


class Words:
    """Deterministic filler text."""

    def __init__(self, seed: int):
        self.r = random.Random(seed)

    def sentence(self, lo=8, hi=18) -> str:
        n = self.r.randint(lo, hi)
        out = []
        for i in range(n):
            out.append(self.r.choice(VERBS) if i == 2 else self.r.choice(VOCAB))
        s = " ".join(out)
        s = s[0].upper() + s[1:] + "."
        low = s.lower()
        assert not any(f in low for f in FORBIDDEN), s
        return s

    def title(self, lo=2, hi=4) -> str:
        return " ".join(w.capitalize() for w in self.r.sample(VOCAB, self.r.randint(lo, hi)))


def t(text: str) -> str:
    return f'<w:t xml:space="preserve">{esc(text)}</w:t>'


def run_xml(text: str, b=False, i=False, u=False, extra_rpr="") -> str:
    rpr = ("<w:b/>" if b else "") + ("<w:i/>" if i else "") + ('<w:u w:val="single"/>' if u else "") + extra_rpr
    return f"<w:r>{'<w:rPr>' + rpr + '</w:rPr>' if rpr else ''}{t(text)}</w:r>"


def para(inner: str, style: str | None = None, num: tuple[int, int] | None = None, ppr_extra="") -> str:
    ppr = ""
    if style:
        ppr += f'<w:pStyle w:val="{style}"/>'
    if num:
        ppr += f'<w:numPr><w:ilvl w:val="{num[1]}"/><w:numId w:val="{num[0]}"/></w:numPr>'
    ppr += ppr_extra
    return f"<w:p>{'<w:pPr>' + ppr + '</w:pPr>' if ppr else ''}{inner}</w:p>"


def ins(inner: str, rid: int, author: str, date="2026-01-12T09:00:00Z") -> str:
    return f'<w:ins w:id="{rid}" w:author="{esc(author)}" w:date="{date}">{inner}</w:ins>'


def deleted(text: str, rid: int, author: str, date="2026-01-12T09:00:00Z") -> str:
    return (f'<w:del w:id="{rid}" w:author="{esc(author)}" w:date="{date}"><w:r>'
            f'<w:delText xml:space="preserve">{esc(text)}</w:delText></w:r></w:del>')


def cell(inner_paras: str, width=2337, tcpr_extra="") -> str:
    return f'<w:tc><w:tcPr><w:tcW w:w="{width}" w:type="dxa"/>{tcpr_extra}</w:tcPr>{inner_paras}</w:tc>'


def table(rows: list[str], cols: int, width=2337) -> str:
    grid = "".join(f'<w:gridCol w:w="{width}"/>' for _ in range(cols))
    return ('<w:tbl><w:tblPr><w:tblStyle w:val="TableGrid"/><w:tblW w:w="0" w:type="auto"/>'
            '<w:tblLook w:val="04A0" w:firstRow="1" w:lastRow="0" w:firstColumn="1" w:lastColumn="0" w:noHBand="0" w:noVBand="1"/>'
            f"</w:tblPr><w:tblGrid>{grid}</w:tblGrid>" + "".join(f"<w:tr>{r}</w:tr>" for r in rows) + "</w:tbl>")


STYLES = f"""{XML}<w:styles {NS}><w:docDefaults><w:rPrDefault><w:rPr><w:rFonts w:ascii="Calibri" w:hAnsi="Calibri" w:eastAsia="Calibri" w:cs="Calibri"/><w:sz w:val="22"/><w:szCs w:val="22"/><w:lang w:val="en-GB"/></w:rPr></w:rPrDefault><w:pPrDefault><w:pPr><w:spacing w:after="160" w:line="259" w:lineRule="auto"/></w:pPr></w:pPrDefault></w:docDefaults><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/><w:qFormat/></w:style><w:style w:type="paragraph" w:styleId="Heading1"><w:name w:val="heading 1"/><w:basedOn w:val="Normal"/><w:next w:val="Normal"/><w:qFormat/><w:pPr><w:keepNext/><w:spacing w:before="240" w:after="0"/><w:outlineLvl w:val="0"/></w:pPr><w:rPr><w:b/><w:sz w:val="32"/></w:rPr></w:style><w:style w:type="paragraph" w:styleId="Heading2"><w:name w:val="heading 2"/><w:basedOn w:val="Normal"/><w:next w:val="Normal"/><w:qFormat/><w:pPr><w:keepNext/><w:spacing w:before="40" w:after="0"/><w:outlineLvl w:val="1"/></w:pPr><w:rPr><w:b/><w:sz w:val="26"/></w:rPr></w:style><w:style w:type="paragraph" w:styleId="Heading3"><w:name w:val="heading 3"/><w:basedOn w:val="Normal"/><w:next w:val="Normal"/><w:qFormat/><w:pPr><w:keepNext/><w:outlineLvl w:val="2"/></w:pPr><w:rPr><w:b/></w:rPr></w:style><w:style w:type="paragraph" w:styleId="ListParagraph"><w:name w:val="List Paragraph"/><w:basedOn w:val="Normal"/><w:qFormat/><w:pPr><w:ind w:left="720"/><w:contextualSpacing/></w:pPr></w:style><w:style w:type="paragraph" w:styleId="CommentText"><w:name w:val="annotation text"/><w:basedOn w:val="Normal"/><w:rPr><w:sz w:val="20"/></w:rPr></w:style><w:style w:type="character" w:default="1" w:styleId="DefaultParagraphFont"><w:name w:val="Default Paragraph Font"/><w:uiPriority w:val="1"/><w:semiHidden/></w:style><w:style w:type="character" w:styleId="CommentReference"><w:name w:val="annotation reference"/><w:basedOn w:val="DefaultParagraphFont"/><w:rPr><w:sz w:val="16"/></w:rPr></w:style><w:style w:type="table" w:default="1" w:styleId="TableNormal"><w:name w:val="Normal Table"/><w:semiHidden/><w:tblPr><w:tblInd w:w="0" w:type="dxa"/><w:tblCellMar><w:top w:w="0" w:type="dxa"/><w:left w:w="108" w:type="dxa"/><w:bottom w:w="0" w:type="dxa"/><w:right w:w="108" w:type="dxa"/></w:tblCellMar></w:tblPr></w:style><w:style w:type="table" w:styleId="TableGrid"><w:name w:val="Table Grid"/><w:basedOn w:val="TableNormal"/><w:pPr><w:spacing w:after="0" w:line="240" w:lineRule="auto"/></w:pPr><w:tblPr><w:tblBorders><w:top w:val="single" w:sz="4" w:space="0" w:color="auto"/><w:left w:val="single" w:sz="4" w:space="0" w:color="auto"/><w:bottom w:val="single" w:sz="4" w:space="0" w:color="auto"/><w:right w:val="single" w:sz="4" w:space="0" w:color="auto"/><w:insideH w:val="single" w:sz="4" w:space="0" w:color="auto"/><w:insideV w:val="single" w:sz="4" w:space="0" w:color="auto"/></w:tblBorders></w:tblPr></w:style></w:styles>"""

NUMBERING = f"""{XML}<w:numbering {NS}><w:abstractNum w:abstractNumId="0"><w:multiLevelType w:val="hybridMultilevel"/><w:lvl w:ilvl="0"><w:start w:val="1"/><w:numFmt w:val="bullet"/><w:lvlText w:val="•"/><w:lvlJc w:val="left"/><w:pPr><w:ind w:left="720" w:hanging="360"/></w:pPr><w:rPr><w:rFonts w:ascii="Symbol" w:hAnsi="Symbol" w:hint="default"/></w:rPr></w:lvl></w:abstractNum><w:abstractNum w:abstractNumId="1"><w:multiLevelType w:val="hybridMultilevel"/><w:lvl w:ilvl="0"><w:start w:val="1"/><w:numFmt w:val="decimal"/><w:lvlText w:val="%1."/><w:lvlJc w:val="left"/><w:pPr><w:ind w:left="720" w:hanging="360"/></w:pPr></w:lvl></w:abstractNum><w:num w:numId="1"><w:abstractNumId w:val="0"/></w:num><w:num w:numId="2"><w:abstractNumId w:val="1"/></w:num></w:numbering>"""

SECT = ('<w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" '
        'w:left="1440" w:header="720" w:footer="720" w:gutter="0"/><w:cols w:space="720"/></w:sectPr>')

CT_MAIN = "application/vnd.openxmlformats-officedocument.wordprocessingml"


def build_docx(path: Path, body: str, *, comments: str | None = None, settings_extra: str = "") -> Path:
    """Write a complete, minimal docx: document, styles, numbering, settings, props."""
    rels = [("styles", "styles.xml"), ("numbering", "numbering.xml"), ("settings", "settings.xml")]
    over = [("/word/document.xml", f"{CT_MAIN}.document.main+xml"), ("/word/styles.xml", f"{CT_MAIN}.styles+xml"),
            ("/word/numbering.xml", f"{CT_MAIN}.numbering+xml"), ("/word/settings.xml", f"{CT_MAIN}.settings+xml"),
            ("/docProps/core.xml", "application/vnd.openxmlformats-package.core-properties+xml"),
            ("/docProps/app.xml", "application/vnd.openxmlformats-officedocument.extended-properties+xml")]
    parts = {
        "word/document.xml": f"{XML}<w:document {NS}><w:body>{body}{SECT}</w:body></w:document>",
        "word/styles.xml": STYLES,
        "word/numbering.xml": NUMBERING,
        "word/settings.xml": f'{XML}<w:settings {NS}><w:zoom w:percent="100"/>{settings_extra}<w:defaultTabStop w:val="720"/><w:compat><w:compatSetting w:name="compatibilityMode" w:uri="http://schemas.microsoft.com/office/word" w:val="15"/></w:compat></w:settings>',
        "docProps/core.xml": f'{XML}<cp:coreProperties xmlns:cp="http://schemas.openxmlformats.org/package/2006/metadata/core-properties" xmlns:dc="http://purl.org/dc/elements/1.1/" xmlns:dcterms="http://purl.org/dc/terms/" xmlns:xsi="http://www.w3.org/2001/XMLSchema-instance"><dc:title>Generated benchmark document</dc:title><dc:creator>bench</dc:creator><dcterms:created xsi:type="dcterms:W3CDTF">2026-01-01T00:00:00Z</dcterms:created></cp:coreProperties>',
        "docProps/app.xml": f'{XML}<Properties xmlns="http://schemas.openxmlformats.org/officeDocument/2006/extended-properties"><Application>bench generator</Application></Properties>',
    }
    if comments is not None:
        parts["word/comments.xml"] = f"{XML}<w:comments {NS}>{comments}</w:comments>"
        rels.append(("comments", "comments.xml"))
        over.append(("/word/comments.xml", f"{CT_MAIN}.comments+xml"))
    doc_rels = "".join(f'<Relationship Id="rId{i}" Type="{R}/{typ}" Target="{tgt}"/>' for i, (typ, tgt) in enumerate(rels, 1))
    parts["word/_rels/document.xml.rels"] = f'{XML}<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">{doc_rels}</Relationships>'
    parts["_rels/.rels"] = (f'{XML}<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">'
                            f'<Relationship Id="rId1" Type="{R}/officeDocument" Target="word/document.xml"/>'
                            '<Relationship Id="rId2" Type="http://schemas.openxmlformats.org/package/2006/relationships/metadata/core-properties" Target="docProps/core.xml"/>'
                            f'<Relationship Id="rId3" Type="{R}/extended-properties" Target="docProps/app.xml"/></Relationships>')
    ct = (f'{XML}<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">'
          '<Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>'
          '<Default Extension="xml" ContentType="application/xml"/>'
          + "".join(f'<Override PartName="{n}" ContentType="{c}"/>' for n, c in over) + "</Types>")
    path.parent.mkdir(parents=True, exist_ok=True)
    with zipfile.ZipFile(path, "w", zipfile.ZIP_DEFLATED) as z:
        z.writestr("[Content_Types].xml", ct)
        z.writestr("_rels/.rels", parts.pop("_rels/.rels"))
        for name in ("word/document.xml", "word/_rels/document.xml.rels"):
            z.writestr(name, parts.pop(name))
        for name, data in parts.items():
            z.writestr(name, data)
    return path


def comment_xml(cid: int, author: str, text: str, date="2026-01-10T12:00:00Z") -> str:
    initials = "".join(p[0] for p in author.split())
    return (f'<w:comment w:id="{cid}" w:author="{esc(author)}" w:initials="{initials}" w:date="{date}">'
            f'<w:p><w:pPr><w:pStyle w:val="CommentText"/></w:pPr><w:r><w:rPr><w:rStyle w:val="CommentReference"/></w:rPr><w:annotationRef/></w:r>'
            f"{run_xml(text)}</w:p></w:comment>")


def commented(inner_runs: str, cid: int) -> str:
    return (f'<w:commentRangeStart w:id="{cid}"/>{inner_runs}<w:commentRangeEnd w:id="{cid}"/>'
            f'<w:r><w:rPr><w:rStyle w:val="CommentReference"/></w:rPr><w:commentReference w:id="{cid}"/></w:r>')


# ---------------------------------------------------------------- reading

def part_xml(path: Path, name: str) -> bytes | None:
    with zipfile.ZipFile(path) as z:
        try:
            return z.read(name)
        except KeyError:
            return None


def paragraphs(xml: bytes) -> list[ET.Element]:
    """Every w:p of the body (cell paragraphs included), document order."""
    root = ET.fromstring(xml)
    return list(root.iter(WQ + "p"))


def ptext(p: ET.Element) -> str:
    """Current text of one paragraph: w:t and w:tab, skipping w:del content."""
    out = []

    def walk(e):
        tag = e.tag
        if tag == WQ + "del" or tag == WQ + "moveFrom":
            return
        if tag == WQ + "t":
            out.append(e.text or "")
        elif tag == WQ + "tab":
            out.append("\t")
        for c in e:
            if c.tag == WQ + "p":  # nested (text box) paragraphs are their own
                continue
            walk(c)

    walk(p)
    return "".join(out)


def body_texts(path: Path) -> list[str]:
    return [ptext(p) for p in paragraphs(part_xml(path, "word/document.xml"))]


def style_of(p: ET.Element) -> str | None:
    ppr = p.find(WQ + "pPr")
    if ppr is None:
        return None
    s = ppr.find(WQ + "pStyle")
    return s.get(WQ + "val") if s is not None else None


def table_cell_text(path: Path, ti: int, row: int, grid_col: int) -> str | None:
    """Text of the tc covering 0-based grid column `grid_col` in 0-based row `row` of top-level body table `ti`."""
    root = ET.fromstring(part_xml(path, "word/document.xml"))
    body = root.find(WQ + "body")
    tbls = [e for e in body if e.tag == WQ + "tbl"]
    if ti >= len(tbls):
        return None
    trs = tbls[ti].findall(WQ + "tr")
    if row >= len(trs):
        return None
    g = 0
    for tc in trs[row].findall(WQ + "tc"):
        span = 1
        tcpr = tc.find(WQ + "tcPr")
        if tcpr is not None and tcpr.find(WQ + "gridSpan") is not None:
            span = int(tcpr.find(WQ + "gridSpan").get(WQ + "val"))
        if g <= grid_col < g + span:
            return "\n".join(ptext(p) for p in tc.findall(WQ + "p"))
        g += span
    return None


def revision_authors(xml: bytes) -> dict[str, int]:
    root = ET.fromstring(xml)
    out: dict[str, int] = {}
    for tag in ("ins", "del"):
        for e in root.iter(WQ + tag):
            a = e.get(WQ + "author")
            out[f"{tag}:{a}"] = out.get(f"{tag}:{a}", 0) + 1
    return out


# ---------------------------------------------------------------- running

def timed(cmd, timeout=1800, cwd=None):
    p = subprocess.run(["/usr/bin/time", "-l", *[str(c) for c in cmd]], capture_output=True, text=True,
                       timeout=timeout, cwd=cwd)
    rss = re.search(r"(\d+)\s+maximum resident set size", p.stderr)
    wall = re.search(r"([\d.]+) real", p.stderr)
    return p, (int(rss.group(1)) if rss else None), (float(wall.group(1)) if wall else None)


def last_json(text: str):
    for line in reversed(text.strip().splitlines()):
        line = line.strip()
        if line.startswith("{"):
            try:
                return json.loads(line)
            except json.JSONDecodeError:
                pass
    return None


def lumeo_apply_cmd(src: Path, ops_file: Path, out: Path, *flags) -> list:
    return [lumeo_bin(), "apply", src, "--ops", ops_file, "--out", out, *flags]


def integrity_fast(before: Path, after: Path) -> dict:
    """common.integrity, with a linear bytes_changed for big parts.

    common.changed_bytes diffs XML units with difflib (quadratic; a replace-
    everywhere on a 5,000-paragraph body took minutes). When the changed middle of
    a part splits into more than 5,000 units, bytes_changed of that part is the
    multiset difference instead: units are split after every '>', and the result is
    max(bytes of units only in the input, bytes of units only in the output),
    counting duplicates. For edits that change some units in place this equals the
    difflib figure; it ignores pure reordering. parts_changed, the changed / added
    / removed lists and file sizes are exact. Applied the same way to both sides."""
    import collections

    import common

    orig = common.changed_bytes

    def linear(x: bytes, y: bytes) -> int:
        if x == y:
            return 0
        ta, tb = re.split(rb"(?<=>)", x), re.split(rb"(?<=>)", y)
        if max(len(ta), len(tb)) <= 5000:
            return orig(x, y)
        ca, cb = collections.Counter(ta), collections.Counter(tb)
        return max(sum(len(u) * n for u, n in (ca - cb).items()), sum(len(u) * n for u, n in (cb - ca).items()))

    common.changed_bytes = linear
    try:
        return common.integrity(before, after)
    finally:
        common.changed_bytes = orig


def paper_cmd(op: str, src: Path, out: Path, params: dict) -> list:
    return [PAPER_DOCX_PY, "-I", PAPER_OP, op, src, out, json.dumps(params)]


def summarize_runs(walls, rsss) -> dict:
    ok_w = [w for w in walls if w is not None]
    ok_r = [r for r in rsss if r is not None]
    return {
        "median_wall_s": round(statistics.median(ok_w), 3) if ok_w else None,
        "median_peak_rss_mb": round(statistics.median(ok_r) / 2**20, 1) if ok_r else None,
    }


# ---------------------------------------------------------------- LibreOffice

def libreoffice_txt(files: list[Path], outdir: Path, timeout=3600) -> dict[str, dict]:
    """Convert files to UTF-8 text with soffice --headless inside Docker.

    Every file is copied into one mount (inputs keep their file names, which
    must be unique). Returns {file name: {"ok": bool, "chars": n, "txt": path}}.
    """
    import shutil

    outdir.mkdir(parents=True, exist_ok=True)
    ind = outdir / "in"
    txt = outdir / "txt"
    for d in (ind, txt):
        if d.exists():
            shutil.rmtree(d)
        d.mkdir()
    names = []
    for f in files:
        shutil.copy2(f, ind / f.name)
        names.append(f.name)
    cmd = ["docker", "run", "--rm", "--network", "none", "-v", f"{outdir}:/w", LO_IMAGE, "sh", "-c",
           "cd /w/in && HOME=/tmp soffice --headless --norestore --convert-to 'txt:Text (encoded):UTF8' --outdir /w/txt *.docx"]
    p = subprocess.run(cmd, capture_output=True, text=True, timeout=timeout)
    res = {}
    for n in names:
        tf = txt / (Path(n).stem + ".txt")
        res[n] = {"ok": tf.exists() and tf.stat().st_size > 0, "txt": str(tf),
                  "chars": tf.stat().st_size if tf.exists() else 0}
    res["_log"] = {"exit": p.returncode, "stdout_tail": p.stdout[-2000:], "stderr_tail": p.stderr[-2000:]}
    shutil.rmtree(ind)
    return res
