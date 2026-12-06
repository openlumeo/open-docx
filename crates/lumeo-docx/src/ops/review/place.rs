//! Where an inline insertion goes: turning an anchor into a place between
//! the runs of a paragraph.
//!
//! Two kinds of place:
//! - a marker place ([`marker_before`], [`marker_after`]) for range markers
//!   (comment ranges, bookmarks), which may stand anywhere;
//! - a content place ([`Spot::cursor`]) for new content (a note reference,
//!   a field), which is never put inside the stored result of a field: at
//!   the end of a result it moves behind the field, in the middle it is
//!   refused, because Word would discard it the next time the field updates.
//!
//! At the edge of a hyperlink, a tracked insertion or a simple field the
//! place moves out of that wrapper, so new content does not become part of
//! someone's link or pending revision by accident.

use crate::anchor::{Anchor, Loaded};
use crate::edit::{dominant_run, split_after, split_before};
use crate::model::{ItemKind, Mark, ParaModel, Projection, StoryModel, View};
use crate::names::W;
use crate::{invalid, unsupported, DocxEngine};
use lumeo_core::xmltree::{NodeId, XmlDoc};
use lumeo_core::Result;
use serde_json::Value;

/// A place between siblings.
#[derive(Debug, Clone, Copy)]
pub(super) enum Cursor {
    After(NodeId),
    Before(NodeId),
    /// As the last child of this element.
    Append(NodeId),
}

impl Cursor {
    /// Insert `n` at the cursor; later insertions follow it.
    pub fn put(&mut self, doc: &mut XmlDoc, n: NodeId) {
        match *self {
            Cursor::After(a) => {
                doc.insert_after(a, n);
                *self = Cursor::After(n);
            }
            Cursor::Before(b) => doc.insert_before(b, n),
            Cursor::Append(p) => doc.append(p, n),
        }
    }

    /// An element at the cursor, to resolve prefixes against.
    pub fn context(&self) -> NodeId {
        match *self {
            Cursor::After(n) | Cursor::Before(n) | Cursor::Append(n) => n,
        }
    }
}

fn is_inline_wrapper(doc: &XmlDoc, n: NodeId) -> bool {
    doc.ns(n) == W
        && matches!(
            doc.local(n),
            "hyperlink" | "ins" | "moveTo" | "del" | "moveFrom" | "smartTag" | "fldSimple"
        )
}

fn hoist_after(doc: &XmlDoc, mut n: NodeId) -> NodeId {
    while let Some(p) = doc.parent(n) {
        if is_inline_wrapper(doc, p) && doc.elements(p).next_back() == Some(n) {
            n = p;
        } else {
            break;
        }
    }
    n
}

fn hoist_before(doc: &XmlDoc, mut n: NodeId) -> NodeId {
    while let Some(p) = doc.parent(n) {
        if is_inline_wrapper(doc, p) && doc.elements(p).next() == Some(n) {
            n = p;
        } else {
            break;
        }
    }
    n
}

/// The item that holds the character ending at byte `at` (> 0) of the
/// projected text, and the offset in that item's text where it ends.
fn char_before(proj: &Projection, at: usize) -> (usize, usize) {
    let c = proj.text[..at].chars().next_back().expect("at > 0");
    let pc = proj
        .item_at(at - c.len_utf8())
        .expect("the offset lies in the text");
    (pc.item, pc.from + c.len_utf8())
}

/// The place right after the character that ends at byte `at` (> 0).
pub(super) fn marker_after(
    doc: &mut XmlDoc,
    pm: &ParaModel,
    proj: &Projection,
    at: usize,
) -> Cursor {
    let (item, off) = char_before(proj, at);
    let node = pm.items[item].node;
    let run = doc.parent(node).expect("items are attached");
    split_after(doc, run, node, off);
    Cursor::After(hoist_after(doc, run))
}

/// The place right before the character that starts at byte `at` (< len).
pub(super) fn marker_before(
    doc: &mut XmlDoc,
    pm: &ParaModel,
    proj: &Projection,
    at: usize,
) -> Cursor {
    let pc = proj.item_at(at).expect("the offset lies in the text");
    let node = pm.items[pc.item].node;
    let run = doc.parent(node).expect("items are attached");
    split_before(doc, run, node, pc.from);
    Cursor::Before(hoist_before(doc, run))
}

fn inside_result(model: &StoryModel, field: u32, what: &str) -> lumeo_core::Refusal {
    let f = &model.fields[field as usize];
    unsupported(format!(
        "that place is inside the stored result of the {} field ({}), which Word rewrites when the field updates, so {what} put there would be lost. Anchor on text outside the field, or on the end of the field's result to put it right behind the field",
        f.kind(),
        f.instr.trim()
    ))
}

/// Walk out of the complex fields whose result ends right after item `i`:
/// returns the item of the last field end passed, if any.
fn leave_results_forward(
    doc: &XmlDoc,
    model: &StoryModel,
    pm: &ParaModel,
    mut i: usize,
    mut mid: bool,
    what: &str,
) -> Result<Option<usize>> {
    let mut hop = None;
    while let Some(f) = pm.items[i].ctx.field {
        if mid {
            return Err(inside_result(model, f, what));
        }
        let simple = model.fields[f as usize].simple;
        let mut closed = None;
        for (j, x) in pm.items.iter().enumerate().skip(i + 1) {
            if let Some(s) = simple {
                if !doc.is_ancestor_or_self(s, x.node) {
                    break;
                }
            }
            match x.kind {
                ItemKind::Mark(Mark::FieldEnd) => {
                    closed = Some(j);
                    break;
                }
                ItemKind::Mark(Mark::FieldBegin) => return Err(inside_result(model, f, what)),
                _ if x.visible(View::Current) && x.ctx.field == Some(f) => {
                    return Err(inside_result(model, f, what))
                }
                _ => {}
            }
        }
        match (closed, simple) {
            (_, Some(_)) => break,
            (Some(j), None) => {
                i = j;
                hop = Some(j);
                mid = false;
            }
            (None, None) => return Err(inside_result(model, f, what)),
        }
    }
    Ok(hop)
}

/// Walk out of the complex fields whose result starts right before item
/// `i`: returns the item of the outermost field begin passed, if any.
fn leave_results_backward(
    model: &StoryModel,
    pm: &ParaModel,
    mut i: usize,
    mut mid: bool,
    what: &str,
) -> Result<Option<usize>> {
    let mut hop = None;
    while let Some(f) = pm.items[i].ctx.field {
        if mid {
            return Err(inside_result(model, f, what));
        }
        let field = &model.fields[f as usize];
        if field.simple.is_some() {
            // the start of a simple field's result is the start of the field
            if pm.items[..i]
                .iter()
                .any(|x| x.visible(View::Current) && x.ctx.field == Some(f))
            {
                return Err(inside_result(model, f, what));
            }
            break;
        }
        let mut separated = false;
        let mut begin = None;
        for j in (0..i).rev() {
            let x = &pm.items[j];
            if separated {
                if Some(x.node) == field.begin {
                    begin = Some(j);
                    break;
                }
                continue;
            }
            match x.kind {
                ItemKind::Mark(Mark::FieldSeparate) if x.ctx.field == Some(f) => separated = true,
                ItemKind::Mark(Mark::FieldEnd) => return Err(inside_result(model, f, what)),
                _ if x.visible(View::Current) && x.ctx.field == Some(f) => {
                    return Err(inside_result(model, f, what))
                }
                _ => {}
            }
        }
        let Some(b) = begin else {
            return Err(inside_result(model, f, what));
        };
        i = b;
        hop = Some(b);
        mid = false;
    }
    Ok(hop)
}

/// A place named by an op's `after` or `before`.
pub(super) struct Spot {
    pub loaded: Loaded,
    pub para: usize,
    /// Byte offset in the paragraph's current text; `None`: the end
    /// (`after`) or the start (`before`) of the paragraph.
    pub at: Option<usize>,
    pub after: bool,
    /// The op field the place came from (`after` or `before`).
    pub field: &'static str,
}

impl Spot {
    /// Read `after` / `before` of an op: exactly one of them, an anchor
    /// with text (the place right after or before those words) or the
    /// address of a paragraph (its end or start).
    pub fn parse(engine: &DocxEngine, op: &Value, what: &str) -> Result<Spot> {
        let has = |k: &str| op.get(k).is_some_and(|v| !v.is_null());
        let (field, after) = match (has("after"), has("before")) {
            (true, false) => ("after", true),
            (false, true) => ("before", false),
            _ => {
                return Err(invalid(format!(
                    "give exactly one of \"after\" or \"before\": where {what} goes, as an anchor ({{\"text\": \"words it follows\"}}) or the address of a paragraph (\"p12\": its end or start)"
                ))
                .at("after"))
            }
        };
        let anchor = Anchor::parse(&op[field], field)?;
        if anchor.text.is_none() {
            let (loaded, para) = engine.resolve_paragraph(&anchor, op, field)?;
            return Ok(Spot {
                loaded,
                para,
                at: None,
                after,
                field,
            });
        }
        let (mut search, hit) = engine.resolve_text(&anchor, op, field)?;
        let loaded = search.stories.swap_remove(hit.story);
        let text = loaded.model.paras[hit.para].text(View::Current);
        let at = if after {
            // white space that ends the paragraph stays in front
            if text[hit.end..].chars().all(char::is_whitespace) {
                text.len()
            } else {
                hit.end
            }
        } else {
            hit.start
        };
        Ok(Spot {
            loaded,
            para: hit.para,
            at: Some(at),
            after,
            field,
        })
    }

    pub fn address(&self) -> String {
        self.loaded.address(self.para)
    }

    /// The place for new content and the run whose formatting it takes.
    /// `doc` is the story's tree, `what` names the content in refusals.
    pub fn cursor(&self, doc: &mut XmlDoc, what: &str) -> Result<(Cursor, Option<NodeId>)> {
        let model = &self.loaded.model;
        let pm = &model.paras[self.para];
        let proj = pm.project(View::Current);
        let like = dominant_run(pm);
        let Some(at) = self.at.filter(|_| !proj.text.is_empty()) else {
            return Ok(if self.after {
                (Cursor::Append(pm.node), like)
            } else {
                match doc
                    .children(pm.node)
                    .get(super::parts::after_ppr(doc, pm.node))
                {
                    Some(&first) => (Cursor::Before(first), like),
                    None => (Cursor::Append(pm.node), like),
                }
            });
        };
        if at > 0 && (self.after || at == proj.text.len()) {
            let (item, off) = char_before(&proj, at);
            let it = &pm.items[item];
            let mid = off < it.text.len();
            let hop = leave_results_forward(doc, model, pm, item, mid, what)?;
            let like = doc.parent(it.node);
            let cursor = match hop {
                Some(j) => {
                    let end = pm.items[j].node;
                    let run = doc.parent(end).expect("items are attached");
                    split_after(doc, run, end, 1);
                    Cursor::After(hoist_after(doc, run))
                }
                None => marker_after(doc, pm, &proj, at),
            };
            return Ok((cursor, outside_link(doc, cursor, like)));
        }
        let pc = proj.item_at(at).expect("the offset lies in the text");
        let it = &pm.items[pc.item];
        let hop = leave_results_backward(model, pm, pc.item, pc.from > 0, what)?;
        let like = doc.parent(it.node);
        let cursor = match hop {
            Some(j) => {
                let begin = pm.items[j].node;
                let run = doc.parent(begin).expect("items are attached");
                split_before(doc, run, begin, 0);
                Cursor::Before(hoist_before(doc, run))
            }
            None => marker_before(doc, pm, &proj, at),
        };
        Ok((cursor, outside_link(doc, cursor, like)))
    }
}

/// New content that ends up outside a hyperlink does not take the look of
/// the link's text.
fn outside_link(doc: &XmlDoc, cursor: Cursor, like: Option<NodeId>) -> Option<NodeId> {
    let Some(link) = like.and_then(|l| doc.ancestor(l, W, "hyperlink")) else {
        return like;
    };
    if cursor.context() != link && doc.is_ancestor_or_self(link, cursor.context()) {
        like
    } else {
        None
    }
}
