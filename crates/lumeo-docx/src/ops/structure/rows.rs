//! `insert_table_row` and `delete_table_row`.

use super::tables::*;
use super::{need_uint, uint};
use crate::anchor::Resolved;
use crate::edit::{wrap_deleted, IdAlloc};
use crate::model::para_mark_revision;
use crate::names::W;
use crate::ops::paragraphs::mark_paragraph;
use crate::ops::OpCtx;
use crate::read::structure::tables::same_shape;
use crate::track::{author_of, new_revision, Track};
use crate::{invalid, unsupported, DocxEngine};
use lumeo_core::xmltree::NodeId;
use lumeo_core::Result;
use serde_json::{json, Value};

pub(super) fn insert_table_row(engine: &mut DocxEngine, op: &Value, ctx: &mut OpCtx) -> Result<()> {
    let t = resolve_table(engine, op)?;
    let track = Track::parse(op)?;
    let n = t.grid.len();
    if n == 0 {
        return Err(unsupported(format!("{} has no rows to shape a new row on", t.id)).at("table"));
    }
    let (before, after) = (uint(op, "before")?, uint(op, "after")?);
    // `at`: the index the new row gets; `neighbour`: the row it is put next to
    let (at, neighbour) = match (before, after) {
        (Some(_), Some(_)) => {
            return Err(
                invalid("give \"before\" or \"after\" (a row number), not both").at("after"),
            )
        }
        (Some(b), None) => {
            let i = t.row(b, "before")?;
            (i, i)
        }
        (None, Some(a)) => {
            let i = t.row(a, "after")?;
            (i + 1, i)
        }
        (None, None) => (n, n - 1),
    };
    let like = match uint(op, "like")? {
        Some(k) => t.row(k, "like")?,
        None => neighbour,
    };
    let texts = parse_texts(op, "cells")?;
    let shape = &t.grid[like];
    if texts.len() > shape.cells.len() {
        return Err(invalid(format!(
            "\"cells\" gives {} texts, but a row shaped like row {} of {} has {} cell(s)",
            texts.len(),
            like + 1,
            t.id,
            shape.cells.len()
        ))
        .at("cells")
        .with_option(read_table(&t.id)));
    }
    // a vertical merge that passes through the insertion point goes on
    // through the new row
    let passing = |col: usize, span: usize| -> bool {
        at > 0
            && at < n
            && same_shape(&t.grid[at], col, span)
                .is_some_and(|i| t.grid[at].cells[i].vmerge == Some(false))
            && same_shape(&t.grid[at - 1], col, span)
                .is_some_and(|i| t.grid[at - 1].cells[i].vmerge.is_some())
    };
    if at > 0 && at < n {
        for c in &t.grid[at].cells {
            if c.vmerge == Some(false)
                && passing(c.col, c.span)
                && same_shape(shape, c.col, c.span).is_none()
            {
                return Err(unsupported(format!(
                    "a vertically merged cell at grid column {} runs through the place of the new row, and row {} (the row to shape it on) has no cell of the same width there, so the merge would be cut. Shape the new row on a row next to it (\"like\": {})",
                    c.col + 1,
                    like + 1,
                    neighbour + 1
                ))
                .at("like"));
            }
        }
    }
    let continues: Vec<bool> = shape.cells.iter().map(|c| passing(c.col, c.span)).collect();
    for (k, text) in texts.iter().enumerate() {
        if continues[k] && text.as_ref().is_some_and(|s| !s.is_empty()) {
            return Err(invalid(format!(
                "cells[{k}] gives text for a cell that continues a vertically merged cell from the row above; it shows that cell's content. Give null there"
            ))
            .at(format!("cells[{k}]")));
        }
    }
    let templates: Vec<Template> = shape.cells.iter().map(|c| t.template(c.node)).collect();
    let spans: Vec<usize> = shape.cells.iter().map(|c| c.span).collect();
    let like_tr = shape.node;
    let anchor_tr = if at < n {
        t.grid[at].node
    } else {
        t.grid[n - 1].node
    };

    let part = t.l.story.part.clone();
    let mut ids = match &track {
        Some(_) => Some(IdAlloc::start(engine)?),
        None => None,
    };
    let mut revisions: Vec<u64> = vec![];
    let doc = engine.doc_mut(&part)?;
    let tr = doc.shallow_clone(like_tr);
    strip_unique(doc, tr);
    for c in doc.elements(like_tr).collect::<Vec<_>>() {
        if doc.is(c, W, "tblPrEx") {
            let copy = doc.deep_clone(c);
            doc.append(tr, copy);
        } else if doc.is(c, W, "trPr") {
            let copy = doc.deep_clone(c);
            for k in doc.elements(copy).collect::<Vec<_>>() {
                // revision marks belong to the original row; a repeated header
                // row stays one row
                if doc.ns(k) == W
                    && matches!(doc.local(k), "ins" | "del" | "trPrChange" | "tblHeader")
                {
                    doc.detach(k);
                }
            }
            if doc.elements(copy).next().is_some() {
                doc.append(tr, copy);
            }
        }
    }
    if let (Some(tk), Some(ids)) = (&track, ids.as_mut()) {
        let id = ids.take();
        revisions.push(id);
        let pr = ensure_trpr(doc, tr);
        let ins = new_revision(doc, pr, "ins", id, tk);
        doc.append(pr, ins);
    }
    for (k, like_cell) in templates.iter().enumerate() {
        let text = texts.get(k).cloned().flatten().unwrap_or_default();
        let fill = Fill {
            text: &text,
            span: spans[k],
            continues: continues[k],
            width: None,
        };
        let tracking = match (&track, ids.as_mut()) {
            (Some(tk), Some(i)) => Some((tk, i)),
            _ => None,
        };
        let tc = new_cell(doc, like_cell, &fill, tracking, &mut revisions);
        doc.append(tr, tc);
    }
    let tbl = t.tbl;
    let top = top_under(doc, tbl, anchor_tr);
    if at < n {
        doc.insert_before(top, tr);
    } else {
        doc.insert_after(top, tr);
    }
    if let Some(i) = ids {
        i.finish(engine);
    }

    let shown: Vec<Value> = (0..templates.len())
        .map(|k| json!(texts.get(k).cloned().flatten().unwrap_or_default()))
        .collect();
    let mut after_value = json!({"cells": shown, "like_row": like + 1});
    if track.is_some() {
        after_value["revisions"] = json!(revisions);
    }
    ctx.requested(
        format!("{}/r{}", t.id, at + 1),
        if track.is_some() {
            "tracked_table_row"
        } else {
            "table_row"
        },
        None,
        Some(after_value),
    );
    if at < n {
        ctx.shifted(
            format!("{}/r{}-r{}", t.id, at + 2, n + 1),
            "row_numbers",
            Some(json!(format!("r{}-r{}", at + 1, n))),
            Some(json!(format!("r{}-r{}", at + 2, n + 1))),
        );
    }
    // paragraph ids after the new row move by one per new cell
    let total = t.l.model.paras.len();
    let first_after = if at < n {
        t.l.paras_of(&Resolved::Row(tbl, t.grid[at].node))
            .first()
            .copied()
    } else {
        t.l.paras_of(&Resolved::Table(tbl)).last().map(|p| p + 1)
    };
    if let Some(f) = first_after.filter(|f| *f < total) {
        let k = templates.len();
        ctx.shifted(
            format!("{}/p{}-p{}", t.l.story.name, f + 1 + k, total + k),
            "paragraph_ids",
            Some(json!(format!("p{}-p{}", f + 1, total))),
            Some(json!(format!("p{}-p{}", f + 1 + k, total + k))),
        );
    }
    Ok(())
}

pub(super) fn delete_table_row(engine: &mut DocxEngine, op: &Value, ctx: &mut OpCtx) -> Result<()> {
    let t = resolve_table(engine, op)?;
    let row = need_uint(op, "row")?;
    let track = Track::parse(op)?;
    let r = t.row(row, "row")?;
    let n = t.grid.len();
    let line = &t.grid[r];
    let tr = line.node;
    let src = &*t.l.doc;
    let here = format!("{}/r{row}", t.id);
    let before = t.row_texts(r);
    let part = t.l.story.part.clone();
    let row_paras = t.l.paras_of(&Resolved::Row(t.tbl, tr));

    if let Some(tk) = &track {
        if src
            .child(tr, W, "trPr")
            .is_some_and(|pr| src.child(pr, W, "del").is_some())
        {
            return Err(invalid(format!(
                "row {row} of {} is already marked as a tracked deletion",
                t.id
            ))
            .at("row"));
        }
        for &pi in &row_paras {
            for it in &t.l.model.paras[pi].items {
                if let Some(ins) = it.ctx.ins.filter(|_| it.ctx.del.is_none()) {
                    if author_of(src, ins) == tk.author {
                        return Err(unsupported(format!(
                            "{} holds a pending insertion by {} (the author of this tracked deletion); Word removes its own pending insertion instead of recording a deletion of it. Delete the row without \"track\", or reject that insertion first",
                            t.l.address(pi),
                            tk.author
                        )));
                    }
                }
            }
        }
        let mut ids = IdAlloc::start(engine)?;
        let mut revisions: Vec<u64> = vec![];
        let doc = engine.doc_mut(&part)?;
        let id = ids.take();
        revisions.push(id);
        let pr = ensure_trpr(doc, tr);
        let del = new_revision(doc, pr, "del", id, tk);
        match doc.child(pr, W, "trPrChange") {
            Some(change) => doc.insert_before(change, del),
            None => doc.append(pr, del),
        }
        for &pi in &row_paras {
            let pm = &t.l.model.paras[pi];
            let mut runs: Vec<NodeId> = vec![];
            for it in &pm.items {
                if let Some(run) = it.run.filter(|_| !it.is_deleted()) {
                    if !runs.contains(&run) {
                        runs.push(run);
                    }
                }
            }
            wrap_deleted(doc, &runs, tk, &mut ids, &mut revisions);
            if !matches!(para_mark_revision(doc, pm.node), Some(("del", _))) {
                let id = ids.take();
                revisions.push(id);
                mark_paragraph(doc, pm.node, "del", id, tk);
            }
        }
        ids.finish(engine);
        ctx.requested(
            here,
            "tracked_table_row_deletion",
            Some(json!(before)),
            Some(json!({"revisions": revisions})),
        );
        return Ok(());
    }

    if n == 1 {
        return Err(unsupported(format!(
            "row {row} is the only row of {}; a table keeps at least one row",
            t.id
        ))
        .at("row"));
    }
    if let Some(what) = anchors_in(src, tr) {
        return Err(unsupported(format!(
            "row {row} of {} {what}; removing the row would leave the comment or note without its place in the text. Remove that first, or use \"track\" to record the deletion as a revision",
            t.id
        ))
        .at("row"));
    }
    if let Some(name) = split_bookmark(src, tr) {
        return Err(unsupported(format!(
            "the bookmark {name} has one end in row {row} of {} and the other outside it; removing the row would leave half a bookmark",
            t.id
        ))
        .at("row"));
    }
    // merges that start in the row move down; merges that end with it may
    // leave a single cell behind
    let mut moved: Vec<(NodeId, NodeId, bool)> = vec![]; // (from, to, still merged)
    let mut single: Vec<NodeId> = vec![];
    for c in &line.cells {
        let below = (r + 1 < n)
            .then(|| same_shape(&t.grid[r + 1], c.col, c.span))
            .flatten()
            .map(|i| &t.grid[r + 1].cells[i])
            .filter(|b| b.vmerge == Some(false));
        match (c.vmerge, below) {
            (Some(true), Some(b)) => {
                let goes_on = r + 2 < n
                    && same_shape(&t.grid[r + 2], c.col, c.span)
                        .is_some_and(|i| t.grid[r + 2].cells[i].vmerge == Some(false));
                moved.push((c.node, b.node, goes_on));
            }
            (Some(false), None) if r > 0 => {
                // the merge ended here: is the cell above its only other row?
                if let Some(i) = same_shape(&t.grid[r - 1], c.col, c.span) {
                    let up = &t.grid[r - 1].cells[i];
                    if up.vmerge == Some(true) {
                        single.push(up.node);
                    }
                }
            }
            _ => {}
        }
    }
    let tbl = t.tbl;
    let doc = engine.doc_mut(&part)?;
    for &(from, to, goes_on) in &moved {
        for k in doc.children(to).to_vec() {
            if !doc.is(k, W, "tcPr") {
                doc.detach(k);
            }
        }
        for k in doc.children(from).to_vec() {
            if !doc.is(k, W, "tcPr") {
                doc.detach(k);
                doc.append(to, k);
            }
        }
        if goes_on {
            set_tc_prop(doc, to, "vMerge", Some(Some("restart")));
        } else {
            set_tc_prop(doc, to, "vMerge", None);
        }
    }
    for &cell in &single {
        set_tc_prop(doc, cell, "vMerge", None);
    }
    detach_pruning(doc, tr, tbl);

    ctx.requested(here, "table_row", Some(json!(before)), None);
    if !moved.is_empty() {
        ctx.side_effect(
            format!("{}/r{row}", t.id),
            "merged_cell",
            None,
            Some(json!(format!(
                "{} vertically merged cell(s) started in the deleted row; their content now sits in the row that took its place",
                moved.len()
            ))),
        );
    }
    if r + 1 < n {
        ctx.shifted(
            format!("{}/r{}-r{}", t.id, r + 1, n - 1),
            "row_numbers",
            Some(json!(format!("r{}-r{}", r + 2, n))),
            Some(json!(format!("r{}-r{}", r + 1, n - 1))),
        );
    }
    let total = t.l.model.paras.len();
    if let (Some(&first), Some(&last)) = (row_paras.first(), row_paras.last()) {
        // content moved down keeps its paragraphs, so the count is the row's own
        let gone = row_paras.len();
        if last + 1 < total && moved.is_empty() {
            ctx.shifted(
                format!("{}/p{}-p{}", t.l.story.name, first + 1, total - gone),
                "paragraph_ids",
                Some(json!(format!("p{}-p{}", last + 2, total))),
                Some(json!(format!("p{}-p{}", first + 1, total - gone))),
            );
        } else if last + 1 < total {
            t.renumbered(ctx);
        }
    }
    Ok(())
}
