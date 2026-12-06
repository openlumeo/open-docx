//! Table ops on the visual grid.
//!
//! Every op here names a place by `table`, `row` and `col`: the row counted
//! from 1 and the grid column counted from 1, once `w:gridBefore`,
//! `w:gridSpan` and `w:vMerge` are applied. The stored cell is found from
//! that; a model never counts `w:tc` elements.

use super::{clone_ppr, insert_ordered, mark_rpr, set_prop};
use crate::anchor::{clip, parse_address, Anchor, Loaded, Resolved};
use crate::edit::{dominant_run, new_run, IdAlloc};
use crate::model::{blocks, grid_width, table_grid, Block, RowModel, View};
use crate::names::{W, W14};
use crate::ops::paragraphs::mark_paragraph;
use crate::ops::OpCtx;
use crate::read::structure::tables::{dxa, merge_origin, qualified, slot, table_ids, Slot};
use crate::story::live_descendants;
use crate::track::{new_revision, Track};
use crate::{invalid, refuse, DocxEngine};
use lumeo_core::xmltree::{NodeId, XmlDoc};
use lumeo_core::{FixOption, RefusalKind, Result};
use serde_json::{json, Value};

pub(super) const TCPR_ORDER: &[&str] = &[
    "cnfStyle",
    "tcW",
    "gridSpan",
    "hMerge",
    "vMerge",
    "tcBorders",
    "shd",
    "noWrap",
    "tcMar",
    "textDirection",
    "tcFitText",
    "vAlign",
    "hideMark",
    "headers",
    "cellIns",
    "cellDel",
    "cellMerge",
    "tcPrChange",
];

/// A table an op names, with its grid as it is before the op.
pub(super) struct TableRef {
    pub(super) l: Loaded,
    pub(super) tbl: NodeId,
    /// `t2`, `header1/t1`, `t3/r1/c2/t1`.
    pub(super) id: String,
    pub(super) grid: Vec<RowModel>,
    pub(super) width: usize,
}

pub(super) fn read_table(id: &str) -> FixOption {
    FixOption::call(
        format!("Read the grid of {id}"),
        json!({"tool": "read", "target": id}),
    )
}

/// The innermost table of the story that holds a node.
pub(super) fn table_around(l: &Loaded, node: NodeId) -> Option<NodeId> {
    let doc = &*l.doc;
    let mut cur = doc.parent(node);
    while let Some(c) = cur {
        if c == l.story.root {
            return None;
        }
        if doc.is(c, W, "tbl") {
            return Some(c);
        }
        cur = doc.parent(c);
    }
    None
}

pub(super) fn resolve_table(engine: &DocxEngine, op: &Value) -> Result<TableRef> {
    let v = &op["table"];
    let not_in_table = |l: &Loaded, pi: usize| {
        refuse(
            RefusalKind::TargetNotFound,
            format!(
                "\"table\" names {}, which is not inside a table. Name a table by its id (t1, t2, ...) or by text one of its cells holds",
                l.address(pi)
            ),
        )
        .at("table")
        .with_option(FixOption::call(
            "List the tables",
            json!({"tool": "read", "target": "tables"}),
        ))
    };
    let address = v
        .as_str()
        .and_then(parse_address)
        .filter(|a| a.place.is_some());
    let (l, tbl) = match (address, v.as_str()) {
        (Some(addr), Some(spelled)) => {
            let styles = engine.styles()?;
            let story = engine.story(addr.story.as_deref().unwrap_or("body"))?;
            let l = engine.load_story(&story, &styles)?;
            let place = addr.place.expect("filtered above");
            let found = l.resolve(&place, spelled).map_err(|r| {
                r.at("table").with_option(FixOption::call(
                    "List the tables",
                    json!({"tool": "read", "target": "tables"}),
                ))
            })?;
            match found {
                Resolved::Table(t) => (l, t),
                Resolved::Row(..) | Resolved::Cell(_) => {
                    // t2/r1/c3 -> t2: the last t step and what follows it name the table
                    let steps: Vec<&str> = spelled.split('/').collect();
                    let last_t = steps
                        .iter()
                        .rposition(|s| s.starts_with(['t', 'T']) && !s.contains(':'))
                        .unwrap_or(0);
                    let table_id = steps[..=last_t].join("/");
                    let mut fixed = op.clone();
                    fixed["table"] = json!(table_id);
                    return Err(invalid(format!(
                        "\"table\" must name a table, and '{spelled}' names a row or a cell. Give the table ({table_id}) and say the place with \"row\" and \"col\""
                    ))
                    .at("table")
                    .with_option(FixOption::ops(format!("Use table {table_id}"), vec![fixed])));
                }
                Resolved::Paras(ps) => {
                    let Some(&pi) = ps.first().filter(|_| ps.len() == 1) else {
                        return Err(invalid(format!(
                            "\"table\" must name one table; '{spelled}' names {} paragraphs",
                            ps.len()
                        ))
                        .at("table"));
                    };
                    match table_around(&l, l.model.paras[pi].node) {
                        Some(t) => (l, t),
                        None => return Err(not_in_table(&l, pi)),
                    }
                }
            }
        }
        _ => {
            let a = Anchor::parse(v, "table")?;
            let (l, pi) = engine.resolve_paragraph(&a, op, "table")?;
            match table_around(&l, l.model.paras[pi].node) {
                Some(t) => (l, t),
                None => return Err(not_in_table(&l, pi)),
            }
        }
    };
    let id = table_ids(&l)
        .into_iter()
        .find(|(n, _)| *n == tbl)
        .map(|(_, id)| qualified(&l, &id))
        .unwrap_or_else(|| "the table".to_string());
    let grid = table_grid(&l.doc, tbl);
    let width = grid_width(&l.doc, tbl, &grid);
    Ok(TableRef {
        l,
        tbl,
        id,
        grid,
        width,
    })
}

impl TableRef {
    pub(super) fn row(&self, row: usize, field: &str) -> Result<usize> {
        if row > self.grid.len() {
            return Err(refuse(
                RefusalKind::TargetNotFound,
                format!(
                    "{} has {} row(s); there is no row {row}",
                    self.id,
                    self.grid.len()
                ),
            )
            .at(field.to_string())
            .with_option(read_table(&self.id)));
        }
        Ok(row - 1)
    }

    pub(super) fn col(&self, col: usize, field: &str) -> Result<usize> {
        if col > self.width {
            return Err(refuse(
                RefusalKind::TargetNotFound,
                format!(
                    "{} has {} grid column(s); there is no column {col}",
                    self.id, self.width
                ),
            )
            .at(field.to_string())
            .with_option(read_table(&self.id)));
        }
        Ok(col - 1)
    }

    /// The stored cell that shows at `(row, col)`: `(row index, cell index)`
    /// of the cell a merge starts in.
    pub(super) fn locate(&self, row: usize, col: usize, op: &Value) -> Result<(usize, usize)> {
        let (r, c) = (self.row(row, "row")?, self.col(col, "col")?);
        let line = &self.grid[r];
        match slot(line, c) {
            Slot::Cell(ci) => Ok(merge_origin(&self.grid, r, ci)),
            gap => {
                let (first, last) = match (line.cells.first(), line.cells.last()) {
                    (Some(a), Some(b)) => (a.col + 1, b.col + b.span),
                    _ => (0, 0),
                };
                let mut refusal = refuse(
                    RefusalKind::TargetNotFound,
                    format!(
                        "row {row} of {} has no cell at grid column {col}: the row leaves that column empty ({}). Its cells cover columns {first} to {last}",
                        self.id,
                        if gap == Slot::Before { "w:gridBefore" } else { "w:gridAfter" }
                    ),
                )
                .at("col");
                if first > 0 {
                    let near = if gap == Slot::Before { first } else { last };
                    let mut fixed = op.clone();
                    fixed["col"] = json!(near);
                    refusal = refusal.with_option(FixOption::ops(
                        format!("Use the cell at column {near} of that row"),
                        vec![fixed],
                    ));
                }
                Err(refusal.with_option(read_table(&self.id)))
            }
        }
    }

    pub(super) fn cell_address(&self, r: usize, ci: usize) -> String {
        format!("{}/r{}/c{}", self.id, r + 1, ci + 1)
    }

    pub(super) fn para_text(&self, p: NodeId) -> String {
        self.l
            .model
            .index_of(p)
            .map(|i| self.l.model.paras[i].text(View::Current))
            .unwrap_or_default()
    }

    /// The text of a cell, its paragraphs joined by line breaks.
    pub(super) fn cell_text(&self, cell: NodeId) -> String {
        let t: Vec<String> = self
            .l
            .paras_of(&Resolved::Cell(cell))
            .into_iter()
            .map(|p| self.l.model.paras[p].text(View::Current))
            .collect();
        t.join("\n")
    }

    pub(super) fn row_texts(&self, r: usize) -> Vec<String> {
        self.grid[r]
            .cells
            .iter()
            .map(|c| clip(&self.cell_text(c.node), 120))
            .collect()
    }

    /// Paragraphs of the cell itself (not of tables nested in it).
    pub(super) fn cell_paragraphs(&self, cell: NodeId) -> Vec<NodeId> {
        direct_paragraphs(&self.l.doc, cell)
    }

    /// Where the formatting of a new cell shaped like `cell` comes from: the
    /// cell's first paragraph with text (else its first paragraph) and the
    /// run formatting that covers most of that paragraph.
    pub(super) fn template(&self, cell: NodeId) -> Template {
        let paras = self.cell_paragraphs(cell);
        let para = paras
            .iter()
            .copied()
            .find(|&p| !self.para_text(p).is_empty())
            .or_else(|| paras.first().copied());
        let run = para
            .and_then(|p| self.l.model.index_of(p))
            .and_then(|i| dominant_run(&self.l.model.paras[i]));
        Template { cell, para, run }
    }

    /// Tell the caller that paragraph ids inside and after the table moved.
    pub(super) fn renumbered(&self, ctx: &mut OpCtx) {
        if let Some(first) = self.l.paras_of(&Resolved::Table(self.tbl)).first() {
            ctx.shifted(
                self.l.address(*first),
                "paragraph_ids",
                None,
                Some(json!(
                    "paragraph ids from here to the end of the story changed; read again before using them"
                )),
            );
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub(super) struct Template {
    pub(super) cell: NodeId,
    pub(super) para: Option<NodeId>,
    pub(super) run: Option<NodeId>,
}

pub(super) fn direct_paragraphs(doc: &XmlDoc, cell: NodeId) -> Vec<NodeId> {
    blocks(doc, cell)
        .into_iter()
        .filter_map(|b| match b {
            Block::Para(p) => Some(p),
            Block::Table(_) => None,
        })
        .collect()
}

/// The child of `ancestor` that holds `node` (the node itself, or the
/// outermost wrapper around it).
pub(super) fn top_under(doc: &XmlDoc, ancestor: NodeId, node: NodeId) -> NodeId {
    let mut cur = node;
    while let Some(p) = doc.parent(cur) {
        if p == ancestor {
            break;
        }
        cur = p;
    }
    cur
}

/// Remove a node, and any wrapper (content control, custom XML) it leaves
/// without content.
pub(super) fn detach_pruning(doc: &mut XmlDoc, node: NodeId, stop: NodeId) {
    let mut parent = doc.parent(node);
    doc.detach(node);
    while let Some(p) = parent.filter(|&p| p != stop) {
        let wrapper = doc.ns(p) == W && matches!(doc.local(p), "sdtContent" | "sdt" | "customXml");
        let empty = !doc.elements(p).any(|c| {
            !doc.is(c, W, "sdtPr") && !doc.is(c, W, "sdtEndPr") && !doc.is(c, W, "customXmlPr")
        });
        if !wrapper || !empty {
            break;
        }
        parent = doc.parent(p);
        doc.detach(p);
    }
}

pub(super) fn ensure_tcpr(doc: &mut XmlDoc, tc: NodeId) -> NodeId {
    if let Some(pr) = doc.child(tc, W, "tcPr") {
        return pr;
    }
    let pr = doc.new_element(tc, W, "tcPr", "w");
    doc.insert(tc, 0, pr);
    pr
}

/// Set or remove one property of a cell.
pub(super) fn set_tc_prop(doc: &mut XmlDoc, tc: NodeId, local: &str, val: Option<Option<&str>>) {
    match val {
        None => {
            if let Some(old) = doc.path(tc, W, &["tcPr", local]) {
                doc.detach(old);
            }
        }
        Some(v) => {
            let pr = ensure_tcpr(doc, tc);
            let n = set_prop(doc, pr, local, v, TCPR_ORDER);
            if v.is_none() {
                doc.remove_attr(n, W, "val");
            }
        }
    }
}

pub(super) fn set_span(doc: &mut XmlDoc, tc: NodeId, span: usize) {
    if span > 1 {
        set_tc_prop(doc, tc, "gridSpan", Some(Some(&span.to_string())));
    } else {
        set_tc_prop(doc, tc, "gridSpan", None);
    }
}

pub(super) fn cell_width(doc: &XmlDoc, tc: NodeId) -> Option<i64> {
    dxa(doc, doc.path(tc, W, &["tcPr", "tcW"])?)
}

pub(super) fn set_cell_width(doc: &mut XmlDoc, tc: NodeId, width: i64) {
    let pr = ensure_tcpr(doc, tc);
    let w = match doc.child(pr, W, "tcW") {
        Some(w) => w,
        None => {
            let w = doc.new_element(pr, W, "tcW", "w");
            insert_ordered(doc, pr, w, TCPR_ORDER);
            w
        }
    };
    doc.set_attr(w, W, "w", "w", &width.max(0).to_string());
    doc.set_attr(w, W, "type", "w", "dxa");
}

pub(super) fn ensure_trpr(doc: &mut XmlDoc, tr: NodeId) -> NodeId {
    if let Some(pr) = doc.child(tr, W, "trPr") {
        return pr;
    }
    let pr = doc.new_element(tr, W, "trPr", "w");
    // w:tblPrEx comes first in a row, then w:trPr
    let at = doc
        .child(tr, W, "tblPrEx")
        .and_then(|x| doc.index_in_parent(x))
        .map_or(0, |i| i + 1);
    doc.insert(tr, at, pr);
    pr
}

/// Change `w:gridBefore` / `w:gridAfter` of a row by `delta` columns, and
/// the width that goes with it by `width`.
pub(super) fn change_gap(
    doc: &mut XmlDoc,
    tr: NodeId,
    before: bool,
    now: usize,
    delta: i64,
    width: Option<i64>,
) {
    let (count, size) = if before {
        ("gridBefore", "wBefore")
    } else {
        ("gridAfter", "wAfter")
    };
    let pr = ensure_trpr(doc, tr);
    let next = (now as i64 + delta).max(0);
    match doc.child(pr, W, count) {
        Some(n) if next == 0 => doc.detach(n),
        Some(n) => doc.set_attr(n, W, "val", "w", &next.to_string()),
        None if next > 0 => {
            let n = doc.new_element(pr, W, count, "w");
            doc.set_attr(n, W, "val", "w", &next.to_string());
            doc.insert(pr, 0, n);
        }
        None => {}
    }
    if let (Some(w), Some(n)) = (width, doc.child(pr, W, size)) {
        if let Some(old) = dxa(doc, n).filter(|_| doc.attr(n, W, "type").as_deref() == Some("dxa"))
        {
            doc.set_attr(
                n,
                W,
                "w",
                "w",
                &(old + delta.signum() * w).max(0).to_string(),
            );
        }
        if next == 0 {
            doc.detach(n);
        }
    }
}

/// Grow or shrink a fixed table width.
pub(super) fn change_table_width(doc: &mut XmlDoc, tbl: NodeId, delta: i64) {
    if let Some(w) = doc.path(tbl, W, &["tblPr", "tblW"]) {
        if doc.attr(w, W, "type").as_deref() == Some("dxa") {
            if let Some(old) = dxa(doc, w).filter(|o| *o > 0) {
                doc.set_attr(w, W, "w", "w", &(old + delta).max(0).to_string());
            }
        }
    }
}

/// Properties of a new cell shaped like `like`: a copy without the merge
/// flags and the revision records of the original.
pub(super) fn clone_tcpr(doc: &mut XmlDoc, like: NodeId) -> Option<NodeId> {
    let pr = doc.child(like, W, "tcPr")?;
    let copy = doc.deep_clone(pr);
    for c in doc.elements(copy).collect::<Vec<_>>() {
        if doc.ns(c) == W
            && matches!(
                doc.local(c),
                "vMerge"
                    | "hMerge"
                    | "gridSpan"
                    | "tcPrChange"
                    | "cellIns"
                    | "cellDel"
                    | "cellMerge"
            )
        {
            doc.detach(c);
        }
    }
    Some(copy)
}

/// Attributes that must be unique in a document do not go onto a copy.
pub(super) fn strip_unique(doc: &mut XmlDoc, node: NodeId) {
    for local in ["paraId", "textId"] {
        doc.remove_attr(node, W14, local);
    }
}

/// What a new cell holds and how it is recorded.
pub(super) struct Fill<'a> {
    pub(super) text: &'a str,
    pub(super) span: usize,
    /// Continues a vertical merge.
    pub(super) continues: bool,
    pub(super) width: Option<i64>,
}

/// Build a cell shaped like the template: its properties, one paragraph with
/// the template paragraph's formatting, and `text` in the template's run
/// formatting. Returns the cell and, for a tracked insertion, its paragraph
/// and run.
pub(super) fn new_cell(
    doc: &mut XmlDoc,
    like: &Template,
    fill: &Fill,
    track: Option<(&Track, &mut IdAlloc)>,
    revisions: &mut Vec<u64>,
) -> NodeId {
    let tc = doc.shallow_clone(like.cell);
    doc.remove_attr(tc, W, "id");
    if let Some(pr) = clone_tcpr(doc, like.cell) {
        doc.append(tc, pr);
    }
    set_span(doc, tc, fill.span);
    if fill.continues {
        set_tc_prop(doc, tc, "vMerge", Some(None));
    }
    if let Some(w) = fill.width {
        set_cell_width(doc, tc, w);
    }
    if let Some(pr) = doc.child(tc, W, "tcPr") {
        if doc.elements(pr).next().is_none() {
            doc.detach(pr);
        }
    }
    let p = doc.new_element(tc, W, "p", "w");
    if let Some(ppr) = like.para.and_then(|sp| clone_ppr(doc, sp)) {
        doc.append(p, ppr);
    }
    let mut run = None;
    if !fill.text.is_empty() {
        let r = new_run(doc, p, like.run, fill.text);
        if like.run.is_none() {
            if let Some(rpr) = like.para.and_then(|sp| mark_rpr(doc, sp)) {
                doc.insert(r, 0, rpr);
            }
        }
        doc.append(p, r);
        run = Some(r);
    }
    if let Some((t, ids)) = track {
        let id = ids.take();
        revisions.push(id);
        mark_paragraph(doc, p, "ins", id, t);
        if let Some(r) = run {
            let id = ids.take();
            revisions.push(id);
            let ins = new_revision(doc, p, "ins", id, t);
            doc.wrap(r, r, ins);
        }
    }
    doc.append(tc, p);
    tc
}

/// The list of cell texts an op gives (`cells`): strings, or null for "none".
pub(super) fn parse_texts(op: &Value, k: &str) -> Result<Vec<Option<String>>> {
    match op.get(k) {
        None | Some(Value::Null) => Ok(vec![]),
        Some(Value::Array(items)) => items
            .iter()
            .enumerate()
            .map(|(i, v)| match v {
                Value::Null => Ok(None),
                Value::String(s) => Ok(Some(s.clone())),
                Value::Number(n) => Ok(Some(n.to_string())),
                other => Err(invalid(format!(
                    "{k}[{i}] must be the text of a cell (a string, or null to leave it empty), got {other}"
                ))
                .at(format!("{k}[{i}]"))),
            })
            .collect(),
        Some(other) => Err(invalid(format!(
            "\"{k}\" must be a list of cell texts like [\"Lighthouse\", \"Tuesdays\"], got {other}"
        ))
        .at(k.to_string())),
    }
}

/// What a row or cell anchors that would be left dangling if it were removed
/// without a revision record.
pub(super) fn anchors_in(doc: &XmlDoc, node: NodeId) -> Option<&'static str> {
    for n in live_descendants(doc, node) {
        if doc.ns(n) != W || doc.ancestor(n, W, "del").is_some() {
            continue;
        }
        match doc.local(n) {
            "commentRangeStart" | "commentRangeEnd" | "commentReference" => {
                return Some("anchors a comment")
            }
            "footnoteReference" => return Some("holds a footnote reference"),
            "endnoteReference" => return Some("holds an endnote reference"),
            _ => {}
        }
    }
    None
}

/// A bookmark with one end inside `node` and the other outside it.
pub(super) fn split_bookmark(doc: &XmlDoc, node: NodeId) -> Option<String> {
    let inside = doc.descendants(node);
    let ids = |local: &str| -> Vec<(String, NodeId)> {
        inside
            .iter()
            .filter(|&&n| doc.is(n, W, local))
            .filter_map(|&n| Some((doc.attr(n, W, "id")?, n)))
            .collect()
    };
    let (starts, ends) = (ids("bookmarkStart"), ids("bookmarkEnd"));
    for (id, n) in &starts {
        if !ends.iter().any(|(e, _)| e == id) {
            return Some(doc.attr(*n, W, "name").unwrap_or_else(|| id.clone()));
        }
    }
    ends.iter()
        .find(|(id, _)| !starts.iter().any(|(s, _)| s == id))
        .map(|(id, _)| format!("id {id}"))
}
