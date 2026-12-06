//! `set_cell`: what one cell reads.

use super::controls::lock_around;
use super::tables::*;
use super::{mark_rpr, need_uint, uint};
use crate::anchor::clip;
use crate::edit::{dominant_run, new_run, replace_range, wrap_deleted, IdAlloc, SAME_AUTHOR};
use crate::model::{tables, View};
use crate::names::W;
use crate::ops::paragraphs::set_run_toggle;
use crate::ops::OpCtx;
use crate::track::{new_revision, Track};
use crate::{invalid, refuse, unsupported, DocxEngine};
use lumeo_core::xmltree::{NodeId, XmlDoc};
use lumeo_core::{FixOption, RefusalKind, Result};
use serde_json::{json, Value};

struct RunSpec {
    text: String,
    bold: Option<bool>,
    italic: Option<bool>,
    underline: Option<bool>,
}

enum CellContent {
    Text(String),
    Runs(Vec<RunSpec>),
}

fn parse_cell_content(op: &Value) -> Result<CellContent> {
    match (op.get("text"), op.get("runs")) {
        (Some(Value::String(t)), None | Some(Value::Null)) => Ok(CellContent::Text(t.clone())),
        (None | Some(Value::Null), Some(Value::Array(items))) if !items.is_empty() => items
            .iter()
            .enumerate()
            .map(|(i, r)| {
                let at = format!("runs[{i}]");
                if let Some(s) = r.as_str() {
                    return Ok(RunSpec {
                        text: s.to_string(),
                        bold: None,
                        italic: None,
                        underline: None,
                    });
                }
                let m = r.as_object().ok_or_else(|| {
                    invalid(format!("{at} must be {{\"text\": \"...\", \"bold\"?: true, \"italic\"?: true, \"underline\"?: true}}")).at(at.clone())
                })?;
                if let Some(k) = m
                    .keys()
                    .find(|k| !matches!(k.as_str(), "text" | "bold" | "italic" | "underline"))
                {
                    return Err(invalid(format!(
                        "unknown field '{k}' in {at}; a run takes text, bold, italic, underline"
                    ))
                    .at(format!("{at}.{k}")));
                }
                let flag = |k: &str| -> Result<Option<bool>> {
                    match m.get(k) {
                        None | Some(Value::Null) => Ok(None),
                        Some(Value::Bool(b)) => Ok(Some(*b)),
                        Some(other) => Err(invalid(format!(
                            "{at}.{k} must be true or false, got {other}"
                        ))
                        .at(format!("{at}.{k}"))),
                    }
                };
                Ok(RunSpec {
                    text: m
                        .get("text")
                        .and_then(Value::as_str)
                        .ok_or_else(|| invalid(format!("{at} needs \"text\"")).at(at.clone()))?
                        .to_string(),
                    bold: flag("bold")?,
                    italic: flag("italic")?,
                    underline: flag("underline")?,
                })
            })
            .collect::<Result<Vec<_>>>()
            .map(CellContent::Runs),
        (Some(Value::String(_)), Some(_)) => {
            Err(invalid("give \"text\" or \"runs\", not both").at("runs"))
        }
        (Some(other), _) if !other.is_null() => {
            Err(invalid(format!("\"text\" must be a string, got {other}")).at("text"))
        }
        _ => Err(invalid(
            "set_cell needs \"text\": \"...\" or \"runs\": [{\"text\": \"...\", \"bold\": true}, ...]",
        )
        .at("text")),
    }
}

/// True when a paragraph holds nothing but plain runs of text (and marks
/// that a rewrite of its runs keeps: bookmarks, proofing marks).
fn only_plain_runs(doc: &XmlDoc, p: NodeId) -> std::result::Result<Vec<NodeId>, String> {
    let mut runs = vec![];
    for c in doc.elements(p) {
        if doc.ns(c) != W {
            return Err(format!("<{}>", doc.el(c).name));
        }
        match doc.local(c) {
            "pPr" | "proofErr" | "bookmarkStart" | "bookmarkEnd" => {}
            "r" => {
                if let Some(odd) = doc.elements(c).find(|&k| {
                    doc.ns(k) != W
                        || !matches!(
                            doc.local(k),
                            "rPr"
                                | "t"
                                | "tab"
                                | "br"
                                | "cr"
                                | "noBreakHyphen"
                                | "softHyphen"
                                | "lastRenderedPageBreak"
                        )
                }) {
                    return Err(format!("<{}>", doc.el(odd).name));
                }
                runs.push(c);
            }
            _ => return Err(format!("<{}>", doc.el(c).name)),
        }
    }
    Ok(runs)
}

pub(super) fn set_cell(engine: &mut DocxEngine, op: &Value, ctx: &mut OpCtx) -> Result<()> {
    let t = resolve_table(engine, op)?;
    let (row, col) = (need_uint(op, "row")?, need_uint(op, "col")?);
    let track = Track::parse(op)?;
    let content = parse_cell_content(op)?;
    let (r, ci) = t.locate(row, col, op)?;
    let doc = &*t.l.doc;
    let cell = t.grid[r].cells[ci].node;
    let here = t.cell_address(r, ci);
    let paras = t.cell_paragraphs(cell);
    let target = match uint(op, "paragraph")? {
        Some(k) => *paras.get(k - 1).ok_or_else(|| {
            refuse(
                RefusalKind::TargetNotFound,
                format!(
                    "the cell {here} has {} paragraph(s); there is no paragraph {k}",
                    paras.len()
                ),
            )
            .at("paragraph")
        })?,
        None => {
            if !tables(doc, cell).is_empty() {
                return Err(unsupported(format!(
                    "the cell {here} holds a nested table ({here}/t1) besides its own text; set_cell sets what a whole cell reads. Name the paragraph of the cell to change with \"paragraph\": n, set a cell of the nested table (\"table\": \"{here}/t1\"), or change words with replace_text"
                ))
                .at("table")
                .with_option(FixOption::call(
                    "Read the cell",
                    json!({"tool": "read", "target": here}),
                )));
            }
            let full: Vec<usize> = (0..paras.len())
                .filter(|&k| !t.para_text(paras[k]).is_empty())
                .collect();
            match full.as_slice() {
                [] => *paras.first().ok_or_else(|| {
                    unsupported(format!("the cell {here} has no paragraph to hold text"))
                })?,
                [one] => paras[*one],
                many => {
                    let mut refusal = refuse(
                        RefusalKind::AmbiguousTarget,
                        format!(
                            "the cell {here} has {} paragraphs with text; say which one to set with \"paragraph\": n (the others are left as they are)",
                            many.len()
                        ),
                    )
                    .at("paragraph");
                    for &k in many.iter().take(8) {
                        let mut fixed = op.clone();
                        fixed["paragraph"] = json!(k + 1);
                        refusal = refusal.with_option(FixOption::ops(
                            format!("Paragraph {}: {}", k + 1, clip(&t.para_text(paras[k]), 60)),
                            vec![fixed],
                        ));
                    }
                    return Err(refusal);
                }
            }
        }
    };
    if let Some(c) = lock_around(doc, target, Some(cell)) {
        super::controls::refuse_locked(op, &c)?;
    }
    let pi = t.l.model.index_of(target).ok_or_else(|| {
        unsupported(format!(
            "the paragraph of {here} is not part of the story's text"
        ))
    })?;
    let old = t.l.model.paras[pi].text(View::Current);
    let part = t.l.story.part.clone();
    let mut ids = match &track {
        Some(_) => Some(IdAlloc::start(engine)?),
        None => None,
    };
    let mut revisions: Vec<u64> = vec![];
    let new_text: String = match &content {
        CellContent::Text(new) => {
            if *new == old {
                return Err(invalid(format!(
                    "nothing to change: the cell {here} already reads '{}'",
                    clip(&old, 60)
                ))
                .at("text"));
            }
            let doc = engine.doc_mut(&part)?;
            if old.is_empty() {
                // typing into an empty paragraph: the text takes the
                // formatting of the paragraph mark
                let run = new_run(doc, target, None, new);
                if let Some(rpr) = mark_rpr(doc, target) {
                    doc.insert(run, 0, rpr);
                }
                doc.append(target, run);
                if let (Some(tr), Some(ids)) = (&track, ids.as_mut()) {
                    let id = ids.take();
                    revisions.push(id);
                    let ins = new_revision(doc, target, "ins", id, tr);
                    doc.wrap(run, run, ins);
                }
            } else {
                let tracking = match (&track, ids.as_mut()) {
                    (Some(tr), Some(i)) => Some((tr, i)),
                    _ => None,
                };
                let done = replace_range(doc, &t.l.model, pi, 0, old.len(), new, tracking)
                    .map_err(|mut refusal| {
                        refusal.why = format!("{here}: {}", refusal.why);
                        if refusal.location.as_deref() == Some(SAME_AUTHOR) {
                            let mut untracked = op.clone();
                            if let Some(o) = untracked.as_object_mut() {
                                o.remove("track");
                            }
                            refusal = refusal.with_option(FixOption::ops(
                                "Edit the pending insertion in place, without a new revision",
                                vec![untracked],
                            ));
                        }
                        refusal.at("text")
                    })?;
                revisions = done.revision_ids;
                for note in done.notes {
                    ctx.warn(format!("{here}: {note}"));
                }
            }
            new.clone()
        }
        CellContent::Runs(specs) => {
            let old_runs = only_plain_runs(doc, target).map_err(|odd| {
                unsupported(format!(
                    "the paragraph of {here} holds {odd} besides plain text; \"runs\" rewrites the paragraph's runs and would lose it. Use \"text\" (it changes only the characters that differ), or replace_text"
                ))
                .at("runs")
            })?;
            let base = dominant_run(&t.l.model.paras[pi]);
            let doc = engine.doc_mut(&part)?;
            let mut new_runs = vec![];
            for spec in specs {
                if spec.text.is_empty() {
                    continue;
                }
                let run = new_run(doc, target, base, &spec.text);
                if base.is_none() {
                    if let Some(rpr) = mark_rpr(doc, target) {
                        doc.insert(run, 0, rpr);
                    }
                }
                for (local, on, val) in [
                    ("b", spec.bold, None),
                    ("i", spec.italic, None),
                    ("u", spec.underline, Some("single")),
                ] {
                    if let Some(on) = on {
                        set_run_toggle(doc, run, local, on, val);
                    }
                }
                new_runs.push(run);
            }
            match old_runs.last() {
                Some(&last) => {
                    let mut after = last;
                    for &n in &new_runs {
                        doc.insert_after(after, n);
                        after = n;
                    }
                }
                None => {
                    for &n in &new_runs {
                        doc.append(target, n);
                    }
                }
            }
            match (&track, ids.as_mut()) {
                (Some(tr), Some(ids)) => {
                    wrap_deleted(doc, &old_runs, tr, ids, &mut revisions);
                    if let (Some(&first), Some(&last)) = (new_runs.first(), new_runs.last()) {
                        let id = ids.take();
                        revisions.push(id);
                        let ins = new_revision(doc, target, "ins", id, tr);
                        doc.wrap(first, last, ins);
                    }
                }
                _ => {
                    for &o in &old_runs {
                        doc.detach(o);
                    }
                }
            }
            specs.iter().map(|s| s.text.as_str()).collect()
        }
    };
    if let Some(i) = ids {
        i.finish(engine);
    }
    if track.is_some() {
        ctx.requested(
            here,
            "tracked_cell_text",
            Some(json!(old)),
            Some(json!({"text": new_text, "revisions": revisions})),
        );
    } else {
        ctx.requested(here, "cell_text", Some(json!(old)), Some(json!(new_text)));
    }
    Ok(())
}
