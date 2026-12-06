//! `merge_cells` and `split_cell`.

use super::tables::*;
use super::{clone_ppr, need_uint};
use crate::anchor::clip;
use crate::names::W;
use crate::ops::OpCtx;
use crate::read::structure::tables::{
    dxa, grid_cols, merge_origin, merge_rows, same_shape, slot, Slot,
};
use crate::{invalid, unsupported, DocxEngine};
use lumeo_core::xmltree::{NodeId, XmlDoc};
use lumeo_core::{FixOption, Result};
use serde_json::{json, Value};

/// True when a block is a paragraph that shows nothing.
fn is_blank_paragraph(doc: &XmlDoc, node: NodeId) -> bool {
    doc.is(node, W, "p")
        && !doc
            .descendants(node)
            .into_iter()
            .any(|n| doc.is(n, W, "r") || doc.is(n, W, "sdt") || doc.is(n, W, "hyperlink"))
}

fn content_of(doc: &XmlDoc, tc: NodeId) -> Vec<NodeId> {
    doc.elements(tc)
        .filter(|&k| !doc.is(k, W, "tcPr"))
        .collect()
}

/// An empty paragraph for a cell, formatted like the cell's first paragraph.
fn blank_like(doc: &mut XmlDoc, tc: NodeId, like: Option<NodeId>) -> NodeId {
    let p = doc.new_element(tc, W, "p", "w");
    if let Some(ppr) = like.and_then(|l| clone_ppr(doc, l)) {
        doc.append(p, ppr);
    }
    p
}

pub(super) fn merge_cells(engine: &mut DocxEngine, op: &Value, ctx: &mut OpCtx) -> Result<()> {
    let t = resolve_table(engine, op)?;
    let (ra, ca) = (
        t.row(need_uint(op, "row")?, "row")?,
        t.col(need_uint(op, "col")?, "col")?,
    );
    let (rb, cb) = (
        t.row(need_uint(op, "to_row")?, "to_row")?,
        t.col(need_uint(op, "to_col")?, "to_col")?,
    );
    let (asked_r, asked_c) = ((ra.min(rb), ra.max(rb)), (ca.min(cb), ca.max(cb)));
    let ((mut r1, mut r2), (mut c1, mut c2)) = (asked_r, asked_c);
    // grow the rectangle until it holds whole cells
    loop {
        let before = (r1, r2, c1, c2);
        for r in before.0..=before.1 {
            for (i, cell) in t.grid[r].cells.iter().enumerate() {
                if cell.col > c2 || cell.col + cell.span <= c1 {
                    continue;
                }
                c1 = c1.min(cell.col);
                c2 = c2.max(cell.col + cell.span - 1);
                let (top, ti) = merge_origin(&t.grid, r, i);
                r1 = r1.min(top);
                r2 = r2.max(top + merge_rows(&t.grid, top, ti) - 1);
            }
        }
        if before == (r1, r2, c1, c2) {
            break;
        }
    }
    for r in r1..=r2 {
        for c in c1..=c2 {
            if !matches!(slot(&t.grid[r], c), Slot::Cell(_)) {
                return Err(unsupported(format!(
                    "row {} of {} has no cell at grid column {} (the row leaves it empty), so the range is not a block of cells",
                    r + 1,
                    t.id,
                    c + 1
                ))
                .at("to_col")
                .with_option(read_table(&t.id)));
            }
        }
    }
    let Slot::Cell(first_i) = slot(&t.grid[r1], c1) else {
        unreachable!("checked above")
    };
    let first = &t.grid[r1].cells[first_i];
    if first.col == c1
        && first.span == c2 - c1 + 1
        && merge_rows(&t.grid, r1, first_i) == r2 - r1 + 1
    {
        if (r1, r2) != asked_r || (c1, c2) != asked_c {
            return Err(invalid(format!(
                "rows {}-{}, columns {}-{} of {} lie inside one merged cell (rows {}-{}, columns {}-{}): there is nothing to merge",
                asked_r.0 + 1, asked_r.1 + 1, asked_c.0 + 1, asked_c.1 + 1, t.id,
                r1 + 1, r2 + 1, c1 + 1, c2 + 1
            ))
            .at("to_col")
            .with_option(read_table(&t.id)));
        }
        return Err(invalid(format!(
            "rows {}-{}, columns {}-{} of {} are one cell already",
            r1 + 1,
            r2 + 1,
            c1 + 1,
            c2 + 1,
            t.id
        ))
        .at("to_col"));
    }
    // a range that cuts through a merged cell: offer the whole cells around it
    if (r1, r2) != asked_r || (c1, c2) != asked_c {
        let mut fixed = op.clone();
        fixed["row"] = json!(r1 + 1);
        fixed["col"] = json!(c1 + 1);
        fixed["to_row"] = json!(r2 + 1);
        fixed["to_col"] = json!(c2 + 1);
        return Err(unsupported(format!(
            "the range rows {}-{}, columns {}-{} of {} cuts through a merged cell; whole cells only can be merged. The smallest range of whole cells around it is rows {}-{}, columns {}-{}",
            asked_r.0 + 1, asked_r.1 + 1, asked_c.0 + 1, asked_c.1 + 1, t.id,
            r1 + 1, r2 + 1, c1 + 1, c2 + 1
        ))
        .at("to_col")
        .with_option(FixOption::ops("Merge the widened range", vec![fixed]))
        .with_option(read_table(&t.id)));
    }
    // per row: the cells of the range, the first one stays
    let in_range = |r: usize| -> Vec<&crate::model::CellModel> {
        t.grid[r]
            .cells
            .iter()
            .filter(|c| c.col >= c1 && c.col + c.span - 1 <= c2)
            .collect()
    };
    let src = &*t.l.doc;
    let keep = first.node;
    let keep_para = t.cell_paragraphs(keep).first().copied();
    let mut texts: Vec<String> = vec![];
    // blocks that move into the kept cell, in reading order
    let mut moving: Vec<NodeId> = vec![];
    for r in r1..=r2 {
        for c in in_range(r) {
            if c.vmerge == Some(false)
                && merge_origin(
                    &t.grid,
                    r,
                    same_shape(&t.grid[r], c.col, c.span).expect("own shape"),
                )
                .0 != r
            {
                continue; // shows the content of the cell above
            }
            let text = t.cell_text(c.node);
            if !text.is_empty() {
                texts.push(clip(&text, 80));
            }
            if c.node == keep {
                continue;
            }
            moving.extend(
                content_of(src, c.node)
                    .into_iter()
                    .filter(|&b| !is_blank_paragraph(src, b)),
            );
        }
    }
    let rows_spanned = r2 - r1 + 1;
    let span = c2 - c1 + 1;
    let row_plans: Vec<(NodeId, Vec<NodeId>, Option<i64>, NodeId)> = (r1..=r2)
        .map(|r| {
            let cells = in_range(r);
            let widths: Option<i64> = cells
                .iter()
                .map(|c| cell_width(src, c.node))
                .sum::<Option<i64>>();
            (
                cells[0].node,
                cells[1..].iter().map(|c| c.node).collect(),
                widths,
                t.grid[r].node,
            )
        })
        .collect();

    let part = t.l.story.part.clone();
    let doc = engine.doc_mut(&part)?;
    if !moving.is_empty() {
        let own = content_of(doc, keep);
        if own.len() == 1 && is_blank_paragraph(doc, own[0]) {
            doc.detach(own[0]);
        }
        for b in moving {
            doc.detach(b);
            doc.append(keep, b);
        }
    }
    // a cell ends with a paragraph
    if !content_of(doc, keep)
        .last()
        .is_some_and(|&l| doc.is(l, W, "p"))
    {
        let p = blank_like(doc, keep, keep_para);
        doc.append(keep, p);
    }
    for (k, (first_cell, others, width, tr)) in row_plans.iter().enumerate() {
        for &o in others {
            detach_pruning(doc, o, *tr);
        }
        set_span(doc, *first_cell, span);
        set_tc_prop(doc, *first_cell, "hMerge", None);
        if let Some(w) = width {
            set_cell_width(doc, *first_cell, *w);
        }
        if rows_spanned == 1 {
            set_tc_prop(doc, *first_cell, "vMerge", None);
        } else if k == 0 {
            set_tc_prop(doc, *first_cell, "vMerge", Some(Some("restart")));
        } else {
            set_tc_prop(doc, *first_cell, "vMerge", Some(None));
            // a continued cell shows the cell above: it keeps one empty paragraph
            let kids = content_of(doc, *first_cell);
            let like = kids.iter().copied().find(|&b| doc.is(b, W, "p"));
            let blank = blank_like(doc, *first_cell, like);
            for b in kids {
                doc.detach(b);
            }
            doc.append(*first_cell, blank);
        }
    }

    ctx.requested(
        t.cell_address(r1, first_i),
        "merged_cells",
        Some(json!(texts)),
        Some(json!({"rows": format!("{}-{}", r1 + 1, r2 + 1), "cols": format!("{}-{}", c1 + 1, c2 + 1)})),
    );
    t.renumbered(ctx);
    Ok(())
}

pub(super) fn split_cell(engine: &mut DocxEngine, op: &Value, ctx: &mut OpCtx) -> Result<()> {
    let t = resolve_table(engine, op)?;
    let (row, col) = (need_uint(op, "row")?, need_uint(op, "col")?);
    let (r, ci) = t.locate(row, col, op)?;
    let cell = &t.grid[r].cells[ci];
    let (span, depth) = (cell.span, merge_rows(&t.grid, r, ci));
    let here = t.cell_address(r, ci);
    let src = &*t.l.doc;
    let cols = grid_cols(src, t.tbl);
    let grid_matches = cols.len() == t.width;
    let part = t.l.story.part.clone();
    let tbl = t.tbl;
    let parts = match op.get("cols") {
        None | Some(Value::Null) => None,
        Some(v) => Some(v.as_u64().filter(|k| (2..=63).contains(k)).ok_or_else(|| {
            invalid(format!(
                "\"cols\" is the number of columns to divide the cell into, from 2 to 63; got {v}"
            ))
            .at("cols")
        })? as usize),
    };

    let Some(k) = parts else {
        // undo the merge
        if span == 1 && depth == 1 {
            let mut fixed = op.clone();
            fixed["cols"] = json!(2);
            return Err(invalid(format!(
                "the cell {here} is not merged: it covers one grid column and one row. To divide it into columns, say how many with \"cols\""
            ))
            .at("col")
            .with_option(FixOption::ops("Divide it into 2 columns", vec![fixed])));
        }
        let chain: Vec<(NodeId, Template, Option<i64>)> = (0..depth)
            .map(|d| {
                let i = same_shape(&t.grid[r + d], cell.col, cell.span).expect("part of the merge");
                let node = t.grid[r + d].cells[i].node;
                (node, t.template(node), cell_width(src, node))
            })
            .collect();
        let col_width = |j: usize, whole: Option<i64>| -> Option<i64> {
            if grid_matches {
                dxa(src, cols[cell.col + j])
            } else {
                whole.map(|w| w / span as i64)
            }
        };
        let doc = engine.doc_mut(&part)?;
        for (node, template, whole) in &chain {
            set_tc_prop(doc, *node, "vMerge", None);
            set_tc_prop(doc, *node, "hMerge", None);
            set_span(doc, *node, 1);
            if span > 1 {
                if let Some(w) = col_width(0, *whole) {
                    set_cell_width(doc, *node, w);
                }
            }
            let mut after = top_under(doc, doc.parent(*node).expect("attached"), *node);
            // the cell may sit in a wrapper: new cells go next to it in the row
            let tr = doc.ancestor(*node, W, "tr").expect("a cell is in a row");
            after = top_under(doc, tr, after);
            for j in 1..span {
                let fill = Fill {
                    text: "",
                    span: 1,
                    continues: false,
                    width: col_width(j, *whole),
                };
                let tc = new_cell(doc, template, &fill, None, &mut vec![]);
                doc.insert_after(after, tc);
                after = tc;
            }
        }
        ctx.requested(
            here,
            "split_cell",
            Some(json!({"cols": span, "rows": depth})),
            Some(json!(format!(
                "{} separate cell(s); the content stays in the first",
                span * depth
            ))),
        );
        t.renumbered(ctx);
        return Ok(());
    };

    if span != 1 || depth != 1 {
        let mut fixed = op.clone();
        if let Some(o) = fixed.as_object_mut() {
            o.remove("cols");
        }
        return Err(unsupported(format!(
            "the cell {here} is merged over {span} column(s) and {depth} row(s); \"cols\" divides a cell that covers one column and one row. Undo the merge first (split_cell without \"cols\")"
        ))
        .at("cols")
        .with_option(FixOption::ops("Undo the merge", vec![fixed])));
    }
    if !grid_matches {
        return Err(unsupported(format!(
            "{} declares {} column(s) in w:tblGrid but its rows cover {}; the engine will not add grid columns to a table whose grid it cannot trust",
            t.id,
            cols.len(),
            t.width
        ))
        .at("table"));
    }
    let whole = dxa(src, cols[cell.col]).or_else(|| cell_width(src, cell.node));
    let piece = whole.map(|w| w / k as i64);
    let last_piece = whole.zip(piece).map(|(w, p)| w - p * (k as i64 - 1));
    let template = t.template(cell.node);
    let doc = engine.doc_mut(&part)?;
    for (ri, line) in t.grid.iter().enumerate() {
        if ri == r {
            continue;
        }
        match slot(line, cell.col) {
            Slot::Before => change_gap(doc, line.node, true, line.grid_before, k as i64 - 1, None),
            Slot::After if line.grid_after > 0 => {
                change_gap(doc, line.node, false, line.grid_after, k as i64 - 1, None)
            }
            Slot::After => {}
            Slot::Cell(i) => set_span(doc, line.cells[i].node, line.cells[i].span + k - 1),
        }
    }
    if let Some(p) = piece {
        set_cell_width(doc, cell.node, p);
        doc.set_attr(cols[cell.col], W, "w", "w", &p.to_string());
    }
    let mut after_cell = top_under(doc, t.grid[r].node, cell.node);
    let mut after_col = cols[cell.col];
    for j in 1..k {
        let w = if j + 1 == k { last_piece } else { piece };
        let fill = Fill {
            text: "",
            span: 1,
            continues: false,
            width: w,
        };
        let tc = new_cell(doc, &template, &fill, None, &mut vec![]);
        doc.insert_after(after_cell, tc);
        after_cell = tc;
        let g = doc.new_element(after_col, W, "gridCol", "w");
        if let Some(w) = w {
            doc.set_attr(g, W, "w", "w", &w.to_string());
        }
        doc.insert_after(after_col, g);
        after_col = g;
    }
    let _ = tbl;
    ctx.requested(
        here,
        "split_cell",
        None,
        Some(json!(format!(
            "divided into {k} columns; the cells above and below now span them"
        ))),
    );
    if cell.col + 1 < t.width {
        ctx.shifted(
            t.id.clone(),
            "column_numbers",
            Some(json!(format!("col {} to {}", cell.col + 2, t.width))),
            Some(json!(format!(
                "col {} to {}",
                cell.col + 1 + k,
                t.width + k - 1
            ))),
        );
    }
    t.renumbered(ctx);
    Ok(())
}
