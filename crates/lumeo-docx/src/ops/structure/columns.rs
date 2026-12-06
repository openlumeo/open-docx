//! `insert_table_column` and `delete_table_column`.

use super::tables::*;
use super::{need_uint, uint};
use crate::anchor::clip;
use crate::model::table_grid;
use crate::names::W;
use crate::ops::OpCtx;
use crate::read::structure::tables::{broken_merges, dxa, grid_cols, merge_rows, slot, Slot};
use crate::{invalid, unsupported, DocxEngine};
use lumeo_core::Result;
use serde_json::{json, Value};

fn parse_width(op: &Value) -> Result<Option<i64>> {
    match op.get("width") {
        None | Some(Value::Null) => Ok(None),
        Some(v) => v
            .as_i64()
            .filter(|w| (1..=31_680).contains(w))
            .map(Some)
            .ok_or_else(|| {
                invalid(format!(
                    "\"width\" is the column width in twentieths of a point, a whole number from 1 to 31680 (1440 = 1 inch); got {v}"
                ))
                .at("width")
            }),
    }
}

/// What inserting a grid column does to one row.
enum ColumnEdit {
    /// A new cell next to the cell at this index, before or after it.
    NewCell {
        beside: usize,
        before: bool,
    },
    /// The spanning cell at this index gets one column wider.
    Widen(usize),
    GapBefore,
    GapAfter,
    /// The row does not reach the column: nothing to do.
    Nothing,
}

pub(super) fn insert_table_column(
    engine: &mut DocxEngine,
    op: &Value,
    ctx: &mut OpCtx,
) -> Result<()> {
    let t = resolve_table(engine, op)?;
    let w = t.width;
    if w == 0 || t.grid.is_empty() {
        return Err(unsupported(format!("{} has no cells to shape a column on", t.id)).at("table"));
    }
    let (before, after) = (uint(op, "before")?, uint(op, "after")?);
    // `q`: the index the new grid column gets; `beside`: the column it is put next to
    let (q, beside, on_left) = match (before, after) {
        (Some(_), Some(_)) => {
            return Err(
                invalid("give \"before\" or \"after\" (a grid column number), not both")
                    .at("after"),
            )
        }
        (Some(b), None) => {
            let c = t.col(b, "before")?;
            (c, c, true)
        }
        (None, Some(a)) => {
            let c = t.col(a, "after")?;
            (c + 1, c, false)
        }
        (None, None) => (w, w - 1, false),
    };
    let like = match uint(op, "like")? {
        Some(k) => Some(t.col(k, "like")?),
        None => None,
    };
    let texts = parse_texts(op, "cells")?;
    if texts.len() > t.grid.len() {
        return Err(invalid(format!(
            "\"cells\" gives {} texts, but {} has {} row(s)",
            texts.len(),
            t.id,
            t.grid.len()
        ))
        .at("cells"));
    }
    let src = &*t.l.doc;
    let cols = grid_cols(src, t.tbl);
    let grid_matches = cols.len() == w;
    let template_col = like.unwrap_or(beside);
    let width = match parse_width(op)? {
        Some(x) => Some(x),
        None => grid_matches
            .then(|| dxa(src, cols[template_col]))
            .flatten()
            .or_else(|| {
                t.grid.iter().find_map(|row| match slot(row, template_col) {
                    Slot::Cell(i) if row.cells[i].span == 1 => cell_width(src, row.cells[i].node),
                    _ => None,
                })
            }),
    };
    // plan every row before anything changes
    let mut plan: Vec<(ColumnEdit, Option<Template>)> = vec![];
    for (ri, row) in t.grid.iter().enumerate() {
        let edit = match slot(row, beside) {
            Slot::Before => ColumnEdit::GapBefore,
            Slot::After if row.grid_after > 0 => ColumnEdit::GapAfter,
            Slot::After => ColumnEdit::Nothing,
            Slot::Cell(i) => {
                let c = &row.cells[i];
                let inside = if on_left {
                    c.col < q
                } else {
                    q < c.col + c.span
                };
                if inside {
                    ColumnEdit::Widen(i)
                } else {
                    ColumnEdit::NewCell {
                        beside: i,
                        before: on_left,
                    }
                }
            }
        };
        let template = match &edit {
            ColumnEdit::NewCell { beside, .. } => {
                let shaped = match like.map(|k| slot(row, k)) {
                    Some(Slot::Cell(i)) => i,
                    _ => *beside,
                };
                Some(t.template(row.cells[shaped].node))
            }
            _ => None,
        };
        let has_text = texts
            .get(ri)
            .is_some_and(|x| x.as_ref().is_some_and(|s| !s.is_empty()));
        if template.is_none() && has_text {
            return Err(invalid(format!(
                "cells[{ri}] gives text for row {}, which gets no cell of its own in the new column (a cell that spans the place is widened, or the row leaves that column empty). Give null there",
                ri + 1
            ))
            .at(format!("cells[{ri}]"))
            .with_option(read_table(&t.id)));
        }
        plan.push((edit, template));
    }

    let part = t.l.story.part.clone();
    let tbl = t.tbl;
    let doc = engine.doc_mut(&part)?;
    let mut widened = 0usize;
    let mut added = 0usize;
    for (ri, (edit, template)) in plan.iter().enumerate() {
        let row = &t.grid[ri];
        match edit {
            ColumnEdit::Nothing => {}
            ColumnEdit::GapBefore => {
                change_gap(doc, row.node, true, row.grid_before, 1, width);
                widened += 1;
            }
            ColumnEdit::GapAfter => {
                change_gap(doc, row.node, false, row.grid_after, 1, width);
                widened += 1;
            }
            ColumnEdit::Widen(i) => {
                let c = &row.cells[*i];
                set_span(doc, c.node, c.span + 1);
                if let (Some(old), Some(x)) = (cell_width(doc, c.node), width) {
                    set_cell_width(doc, c.node, old + x);
                }
                widened += 1;
            }
            ColumnEdit::NewCell { beside, before } => {
                let text = texts.get(ri).cloned().flatten().unwrap_or_default();
                let fill = Fill {
                    text: &text,
                    span: 1,
                    continues: false,
                    width,
                };
                let like_cell = template.expect("planned with a template");
                let tc = new_cell(doc, &like_cell, &fill, None, &mut vec![]);
                let next_to = top_under(doc, row.node, row.cells[*beside].node);
                if *before {
                    doc.insert_before(next_to, tc);
                } else {
                    doc.insert_after(next_to, tc);
                }
                added += 1;
            }
        }
    }
    if let Some(grid) = doc.child(tbl, W, "tblGrid") {
        let col = doc.new_element(grid, W, "gridCol", "w");
        if let Some(x) = width {
            doc.set_attr(col, W, "w", "w", &x.to_string());
        }
        match cols.get(q) {
            Some(&next) => doc.insert_before(next, col),
            None => doc.append(grid, col),
        }
    }
    if let Some(x) = width {
        change_table_width(doc, tbl, x);
    }

    let shown: Vec<Value> = (0..t.grid.len())
        .map(|k| json!(texts.get(k).cloned().flatten()))
        .collect();
    ctx.requested(
        t.id.clone(),
        "table_column",
        None,
        Some(json!({"col": q + 1, "cells": shown, "width": width, "new_cells": added})),
    );
    if widened > 0 {
        ctx.side_effect(
            t.id.clone(),
            "spans_widened",
            None,
            Some(json!(format!(
                "in {widened} row(s) a cell that spans the new column (or the empty columns the row leaves) was widened instead of getting a new cell"
            ))),
        );
    }
    if q < w {
        ctx.shifted(
            t.id.clone(),
            "column_numbers",
            Some(json!(format!("col {} to {}", q + 1, w))),
            Some(json!(format!("col {} to {}", q + 2, w + 1))),
        );
    }
    if added > 0 {
        t.renumbered(ctx);
    }
    Ok(())
}

pub(super) fn delete_table_column(
    engine: &mut DocxEngine,
    op: &Value,
    ctx: &mut OpCtx,
) -> Result<()> {
    let t = resolve_table(engine, op)?;
    let col = need_uint(op, "col")?;
    let c = t.col(col, "col")?;
    let w = t.width;
    if w <= 1 {
        return Err(unsupported(format!(
            "column {col} is the only grid column of {}; a table keeps at least one column",
            t.id
        ))
        .at("col"));
    }
    let src = &*t.l.doc;
    let cols = grid_cols(src, t.tbl);
    let width = (cols.len() == w).then(|| dxa(src, cols[c])).flatten();
    let mut removed: Vec<Value> = vec![];
    for (ri, row) in t.grid.iter().enumerate() {
        let Slot::Cell(i) = slot(row, c) else {
            removed.push(Value::Null);
            continue;
        };
        let cell = &row.cells[i];
        if cell.span > 1 {
            removed.push(Value::Null);
            continue;
        }
        if row.cells.len() == 1 {
            return Err(unsupported(format!(
                "row {} of {} has only the cell in column {col}; removing the column would leave the row without cells. Delete that row first (delete_table_row), or merge it away",
                ri + 1,
                t.id
            ))
            .at("col")
            .with_option(read_table(&t.id)));
        }
        if let Some(what) = anchors_in(src, cell.node) {
            return Err(unsupported(format!(
                "the cell at row {} of column {col} {what}; removing it would leave the comment or note without its place in the text. Remove that first",
                ri + 1
            ))
            .at("col"));
        }
        if let Some(name) = split_bookmark(src, cell.node) {
            return Err(unsupported(format!(
                "the bookmark {name} has one end in the cell at row {} of column {col} and the other outside it",
                ri + 1
            ))
            .at("col"));
        }
        removed.push(json!(clip(&t.cell_text(cell.node), 120)));
    }
    let broken_before = broken_merges(&t.grid);
    let part = t.l.story.part.clone();
    let tbl = t.tbl;
    let doc = engine.doc_mut(&part)?;
    let mut narrowed = 0usize;
    for row in &t.grid {
        match slot(row, c) {
            Slot::Before => {
                change_gap(doc, row.node, true, row.grid_before, -1, width);
                narrowed += 1;
            }
            Slot::After if row.grid_after > 0 => {
                change_gap(doc, row.node, false, row.grid_after, -1, width);
                narrowed += 1;
            }
            Slot::After => {}
            Slot::Cell(i) => {
                let cell = &row.cells[i];
                if cell.span > 1 {
                    set_span(doc, cell.node, cell.span - 1);
                    if let (Some(old), Some(x)) = (cell_width(doc, cell.node), width) {
                        set_cell_width(doc, cell.node, old - x);
                    }
                    narrowed += 1;
                } else {
                    detach_pruning(doc, cell.node, row.node);
                }
            }
        }
    }
    if let Some(&g) = cols.get(c) {
        doc.detach(g);
    }
    if let Some(x) = width {
        change_table_width(doc, tbl, -x);
    }
    // a vertical merge that lost the cell it started in starts one row lower
    let after = table_grid(doc, tbl);
    for node in broken_merges(&after) {
        if broken_before.contains(&node) {
            continue;
        }
        let Some((r, i)) = after.iter().enumerate().find_map(|(r, row)| {
            row.cells
                .iter()
                .position(|x| x.node == node)
                .map(|i| (r, i))
        }) else {
            continue;
        };
        if merge_rows(&after, r, i) > 1 {
            set_tc_prop(doc, node, "vMerge", Some(Some("restart")));
        } else {
            set_tc_prop(doc, node, "vMerge", None);
        }
    }

    ctx.requested(
        t.id.clone(),
        "table_column",
        Some(json!({"col": col, "cells": removed})),
        None,
    );
    if narrowed > 0 {
        ctx.side_effect(
            t.id.clone(),
            "spans_narrowed",
            None,
            Some(json!(format!(
                "in {narrowed} row(s) a cell that spans the column (or the empty columns the row leaves) was narrowed instead of removed"
            ))),
        );
    }
    if c + 1 < w {
        ctx.shifted(
            t.id.clone(),
            "column_numbers",
            Some(json!(format!("col {} to {}", c + 2, w))),
            Some(json!(format!("col {} to {}", c + 1, w - 1))),
        );
    }
    t.renumbered(ctx);
    Ok(())
}
