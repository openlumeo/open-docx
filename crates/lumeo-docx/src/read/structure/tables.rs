//! Tables: ids, the visual grid and its merge chains.
//!
//! A table is named `t2` (the second table directly in its story), a nested
//! one `t2/r1/c3/t1`. Ops and reads place cells on the visual grid: `row`
//! counts `w:tr` from 1, `col` counts grid columns from 1, after
//! `w:gridBefore`, `w:gridSpan` and `w:vMerge` are applied
//! ([`crate::model::table_grid`]).

use super::super::ReadCtx;
use crate::anchor::{clip, Loaded, Resolved};
use crate::model::{grid_width, table_grid, tables, RowModel, View};
use crate::names::W;
use lumeo_core::xmltree::{NodeId, XmlDoc};
use lumeo_core::Result;
use serde_json::{json, Map, Value};

fn collect_ids(l: &Loaded, container: NodeId, prefix: &str, out: &mut Vec<(NodeId, String)>) {
    let doc = &*l.doc;
    for (ti, t) in tables(doc, container).into_iter().enumerate() {
        let id = format!("{prefix}t{}", ti + 1);
        out.push((t, id.clone()));
        for (ri, row) in table_grid(doc, t).iter().enumerate() {
            for (ci, c) in row.cells.iter().enumerate() {
                collect_ids(l, c.node, &format!("{id}/r{}/c{}/", ri + 1, ci + 1), out);
            }
        }
    }
}

/// Every table of a story with its id, a nested table right after the table
/// that holds it.
pub(crate) fn table_ids(l: &Loaded) -> Vec<(NodeId, String)> {
    let mut out = vec![];
    collect_ids(l, l.story.root, "", &mut out);
    out
}

/// `t2` in the body, `header1/t2` elsewhere.
pub(crate) fn qualified(l: &Loaded, id: &str) -> String {
    if l.story.name == "body" {
        id.to_string()
    } else {
        format!("{}/{id}", l.story.name)
    }
}

/// What sits at a grid column of a row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Slot {
    /// Index into [`RowModel::cells`].
    Cell(usize),
    /// Columns the row leaves empty before its first cell (`w:gridBefore`).
    Before,
    /// Columns the row leaves empty after its last cell (`w:gridAfter`), or
    /// that the row does not reach at all.
    After,
}

/// What row `row` holds at grid column `col` (0-based).
pub(crate) fn slot(row: &RowModel, col: usize) -> Slot {
    if col < row.grid_before {
        return Slot::Before;
    }
    match row
        .cells
        .iter()
        .position(|c| c.col <= col && col < c.col + c.span)
    {
        Some(i) => Slot::Cell(i),
        None => Slot::After,
    }
}

/// The cell of `row` that starts at grid column `col` and spans `span`.
pub(crate) fn same_shape(row: &RowModel, col: usize, span: usize) -> Option<usize> {
    row.cells
        .iter()
        .position(|c| c.col == col && c.span == span)
}

/// The row a (possibly continued) vertically merged cell starts in.
pub(crate) fn merge_origin(grid: &[RowModel], r: usize, ci: usize) -> (usize, usize) {
    let (mut r, mut ci) = (r, ci);
    while grid[r].cells[ci].vmerge == Some(false) && r > 0 {
        let c = &grid[r].cells[ci];
        match same_shape(&grid[r - 1], c.col, c.span) {
            Some(up) if grid[r - 1].cells[up].vmerge.is_some() => {
                r -= 1;
                ci = up;
            }
            _ => break,
        }
    }
    (r, ci)
}

/// How many rows the cell at `(r, ci)` covers downwards (1: not merged).
pub(crate) fn merge_rows(grid: &[RowModel], r: usize, ci: usize) -> usize {
    let c = &grid[r].cells[ci];
    if c.vmerge.is_none() {
        return 1;
    }
    let mut n = 1;
    while r + n < grid.len() {
        match same_shape(&grid[r + n], c.col, c.span) {
            Some(i) if grid[r + n].cells[i].vmerge == Some(false) => n += 1,
            _ => break,
        }
    }
    n
}

/// Grid columns a row covers, gaps included.
pub(crate) fn row_width(row: &RowModel) -> usize {
    row.cells.last().map_or(row.grid_before, |c| c.col + c.span) + row.grid_after
}

/// Continuation cells that continue nothing (their node ids).
pub(crate) fn broken_merges(grid: &[RowModel]) -> Vec<NodeId> {
    let mut out = vec![];
    for (r, row) in grid.iter().enumerate() {
        for c in &row.cells {
            if c.vmerge != Some(false) {
                continue;
            }
            let above = r
                .checked_sub(1)
                .and_then(|u| same_shape(&grid[u], c.col, c.span).map(|i| &grid[u].cells[i]));
            if !above.is_some_and(|a| a.vmerge.is_some()) {
                out.push(c.node);
            }
        }
    }
    out
}

/// Width of a `w:gridCol` or `w:tcW` in twentieths of a point, when given so.
pub(crate) fn dxa(doc: &XmlDoc, node: NodeId) -> Option<i64> {
    if doc.is(node, W, "tcW") && !matches!(doc.attr(node, W, "type").as_deref(), Some("dxa") | None)
    {
        return None;
    }
    doc.attr(node, W, "w")?.trim().parse().ok()
}

/// The `w:gridCol` elements of a table.
pub(crate) fn grid_cols(doc: &XmlDoc, tbl: NodeId) -> Vec<NodeId> {
    doc.child(tbl, W, "tblGrid").map_or_else(Vec::new, |g| {
        doc.elements(g)
            .filter(|&c| doc.is(c, W, "gridCol"))
            .collect()
    })
}

fn cell_text(l: &Loaded, cell: NodeId) -> String {
    let t: Vec<String> = l
        .paras_of(&Resolved::Cell(cell))
        .into_iter()
        .map(|p| l.model.paras[p].text(View::Current))
        .collect();
    t.join(" ")
}

pub(crate) fn list(ctx: &ReadCtx) -> Result<Vec<Value>> {
    let mut out = vec![];
    for l in &ctx.stories {
        let doc = &*l.doc;
        for (tbl, id) in table_ids(l) {
            let grid = table_grid(doc, tbl);
            let first: Vec<String> = grid
                .first()
                .map(|r| {
                    r.cells
                        .iter()
                        .map(|c| clip(&cell_text(l, c.node), 30))
                        .collect()
                })
                .unwrap_or_default();
            let paras = l.paras_of(&Resolved::Table(tbl));
            let mut m = Map::new();
            m.insert("id".into(), json!(qualified(l, &id)));
            m.insert("rows".into(), json!(grid.len()));
            m.insert("cols".into(), json!(grid_width(doc, tbl, &grid)));
            if let (Some(a), Some(b)) = (paras.first(), paras.last()) {
                m.insert("at".into(), json!(format!("p{}-p{}", a + 1, b + 1)));
            }
            let merged = grid.iter().any(|r| {
                r.grid_before > 0
                    || r.grid_after > 0
                    || r.cells.iter().any(|c| c.span > 1 || c.vmerge.is_some())
            });
            if merged {
                m.insert("merged".into(), json!(true));
            }
            m.insert("first_row".into(), json!(first));
            out.push(Value::Object(m));
        }
    }
    Ok(out)
}

pub(crate) fn check_grid(ctx: &ReadCtx) -> Vec<String> {
    let mut out = vec![];
    for l in &ctx.stories {
        let doc = &*l.doc;
        for (tbl, id) in table_ids(l) {
            let grid = table_grid(doc, tbl);
            let declared = grid_cols(doc, tbl).len();
            let widest = grid.iter().map(row_width).max().unwrap_or(0);
            let expected = if declared > 0 { declared } else { widest };
            if grid.is_empty() || grid.iter().any(|r| r.cells.is_empty()) {
                out.push(format!(
                    "{}/{id}: the table has a row without cells, or no row at all",
                    l.story.name
                ));
            } else if grid.iter().any(|r| row_width(r) != expected) {
                out.push(format!(
                    "{}/{id}: its rows do not all cover the table's grid columns",
                    l.story.name
                ));
            }
        }
    }
    out
}

pub(crate) fn check_merges(ctx: &ReadCtx) -> Vec<String> {
    let mut out = vec![];
    for l in &ctx.stories {
        for (tbl, id) in table_ids(l) {
            if !broken_merges(&table_grid(&l.doc, tbl)).is_empty() {
                out.push(format!(
                    "{}/{id}: a cell continues a vertical merge that no cell above it starts",
                    l.story.name
                ));
            }
        }
    }
    out
}
