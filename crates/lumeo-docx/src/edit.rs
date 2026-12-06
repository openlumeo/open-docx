//! Run-level editing shared by every op that changes text.
//!
//! [`replace_range`] is the one primitive: replace a byte range of a
//! paragraph's current text with new text, untracked or as a tracked
//! deletion plus insertion. It
//! - narrows the edit to the characters that really differ (common prefix
//!   and suffix stay in the runs they are in, so their formatting, and any
//!   bookmark or proofing boundary between them, is untouched);
//! - gives the new text the formatting of the first replaced character;
//! - splits runs at the edit boundaries, copying `w:rPr`, never merging;
//! - refuses when the edit would cross something it cannot keep intact (a
//!   field boundary, a note reference, a drawing, the edge of a pending
//!   insertion).

use crate::model::{
    preserves_space, split_space, Item, ItemKind, Mark, ParaModel, Piece, StoryModel, View,
};
use crate::names::{NS_XML, W};
use crate::track::{author_of, mark_run_deleted, new_revision, Track};
use crate::unsupported;
use lumeo_core::xmltree::{NodeId, XmlDoc};
use lumeo_core::Result;

/// Hands out revision ids for one op. Take it from the engine with
/// [`IdAlloc::start`] and give it back with [`IdAlloc::finish`].
#[derive(Debug, Clone, Copy)]
pub struct IdAlloc {
    next: u64,
}

impl IdAlloc {
    pub fn start(engine: &mut crate::DocxEngine) -> Result<IdAlloc> {
        let next = engine.next_revision_id()?;
        engine.next_revision_id = Some(next);
        Ok(IdAlloc { next })
    }
    pub fn take(&mut self) -> u64 {
        self.next += 1;
        self.next - 1
    }
    pub fn finish(self, engine: &mut crate::DocxEngine) {
        engine.next_revision_id = Some(self.next);
    }
}

fn is_text_node(doc: &XmlDoc, n: NodeId) -> bool {
    doc.ns(n) == W && matches!(doc.local(n), "t" | "delText")
}

fn needs_preserve(text: &str) -> bool {
    let edge = |c: Option<char>| c.is_some_and(char::is_whitespace);
    edge(text.chars().next()) || edge(text.chars().last()) || text.contains("  ")
}

/// Keep leading/trailing spaces of a new `w:t` alive.
pub fn ensure_space_preserve(doc: &mut XmlDoc, t: NodeId) {
    if needs_preserve(&doc.own_text(t)) && !preserves_space(doc, t) {
        doc.set_attr_q(t, "xml:space", NS_XML, "preserve");
    }
}

/// Write the text of an existing `w:t` (removing the element when the text
/// is empty). `lead` and `trail` are the white space that stood around the
/// text without counting ([`split_space`]): it is written back as it was,
/// unless the new text needs `xml:space="preserve"`, which would make it count.
fn store_text(doc: &mut XmlDoc, node: NodeId, lead: &str, text: &str, trail: &str) {
    if text.is_empty() {
        doc.detach(node);
    } else if preserves_space(doc, node) {
        doc.set_text(node, text);
    } else if needs_preserve(text) {
        doc.set_text(node, text);
        doc.set_attr_q(node, "xml:space", NS_XML, "preserve");
    } else {
        doc.set_text(node, &format!("{lead}{text}{trail}"));
    }
}

fn clone_rpr(doc: &mut XmlDoc, from_run: NodeId) -> Option<NodeId> {
    let rpr = doc.child(from_run, W, "rPr")?;
    let copy = doc.deep_clone(rpr);
    // a formatting-change record belongs to the run it was recorded on
    let stale: Vec<NodeId> = doc
        .elements(copy)
        .filter(|&c| doc.is(c, W, "rPrChange"))
        .collect();
    for s in stale {
        doc.detach(s);
    }
    Some(copy)
}

/// Append `text` to a run as `w:t` (or `w:delText`), with TAB and LF written
/// as `w:tab` and `w:br`. With `before`, the content goes before that child.
pub fn append_text(doc: &mut XmlDoc, run: NodeId, text: &str, before: Option<NodeId>) {
    let put = |doc: &mut XmlDoc, n: NodeId| match before {
        Some(b) => doc.insert_before(b, n),
        None => doc.append(run, n),
    };
    let mut rest = text;
    while !rest.is_empty() {
        let stop = rest.find(['\t', '\n']).unwrap_or(rest.len());
        if stop > 0 {
            let t = doc.new_element(run, W, "t", "w");
            doc.set_text(t, &rest[..stop]);
            ensure_space_preserve(doc, t);
            put(doc, t);
        }
        if stop < rest.len() {
            let local = if rest.as_bytes()[stop] == b'\t' {
                "tab"
            } else {
                "br"
            };
            let n = doc.new_element(run, W, local, "w");
            put(doc, n);
            rest = &rest[stop + 1..];
        } else {
            rest = "";
        }
    }
}

/// A new detached run with a copy of `like`'s formatting and this text.
pub fn new_run(doc: &mut XmlDoc, context: NodeId, like: Option<NodeId>, text: &str) -> NodeId {
    let run = match like {
        Some(l) => doc.shallow_clone(l),
        None => doc.new_element(context, W, "r", "w"),
    };
    if let Some(rpr) = like.and_then(|l| clone_rpr(doc, l)) {
        doc.append(run, rpr);
    }
    append_text(doc, run, text, None);
    run
}

/// Split `run` so that everything after byte `offset` of its child `node`
/// moves to a new run right after it (same attributes, copied `w:rPr`).
/// Returns the new run, or `None` when nothing follows the split point.
pub fn split_after(doc: &mut XmlDoc, run: NodeId, node: NodeId, offset: usize) -> Option<NodeId> {
    let idx = doc.children(run).iter().position(|&c| c == node)?;
    let mut tail: Vec<NodeId> = vec![];
    let mut first_moved = idx + 1;
    if is_text_node(doc, node) {
        let (lead, text, trail) = split_space(doc, node);
        if offset == 0 {
            first_moved = idx;
        } else if offset < text.len() {
            let right = doc.shallow_clone(node);
            store_text(doc, right, "", &text[offset..], &trail);
            store_text(doc, node, &lead, &text[..offset], "");
            tail.push(right);
        }
    } else if offset == 0 {
        first_moved = idx;
    }
    let moved: Vec<NodeId> = doc.children(run)[first_moved..].to_vec();
    if tail.is_empty() && !moved.iter().any(|&m| doc.is_element(m)) {
        return None;
    }
    let new = doc.shallow_clone(run);
    if let Some(rpr) = clone_rpr(doc, run) {
        doc.append(new, rpr);
    }
    for m in tail.into_iter().chain(moved) {
        doc.detach(m);
        doc.append(new, m);
    }
    doc.insert_after(run, new);
    Some(new)
}

/// Split `run` so that everything before byte `offset` of its child `node`
/// moves to a new run right before it. Returns the new run, or `None` when
/// nothing precedes the split point.
pub fn split_before(doc: &mut XmlDoc, run: NodeId, node: NodeId, offset: usize) -> Option<NodeId> {
    let idx = doc.children(run).iter().position(|&c| c == node)?;
    let mut head: Vec<NodeId> = doc.children(run)[..idx]
        .iter()
        .copied()
        .filter(|&c| !doc.is(c, W, "rPr"))
        .collect();
    if is_text_node(doc, node) {
        let (lead, text, trail) = split_space(doc, node);
        if offset >= text.len() {
            head.push(node);
        } else if offset > 0 {
            let left = doc.shallow_clone(node);
            store_text(doc, left, &lead, &text[..offset], "");
            store_text(doc, node, "", &text[offset..], &trail);
            head.push(left);
        }
    } else if offset > 0 {
        head.push(node);
    }
    if !head.iter().any(|&m| doc.is_element(m)) {
        return None;
    }
    let new = doc.shallow_clone(run);
    if let Some(rpr) = clone_rpr(doc, run) {
        doc.append(new, rpr);
    }
    for m in head {
        doc.detach(m);
        doc.append(new, m);
    }
    doc.insert_before(run, new);
    Some(new)
}

/// Remove a run that holds nothing but formatting, and any link or
/// insertion wrapper that is left with nothing in it.
fn drop_if_empty(doc: &mut XmlDoc, run: NodeId) {
    if doc.elements(run).any(|c| !doc.is(c, W, "rPr")) {
        return;
    }
    let mut parent = doc.parent(run);
    doc.detach(run);
    while let Some(p) = parent {
        let wrapper = doc.ns(p) == W
            && matches!(
                doc.local(p),
                "hyperlink" | "ins" | "moveTo" | "smartTag" | "del"
            );
        if !wrapper || doc.elements(p).next().is_some() {
            break;
        }
        parent = doc.parent(p);
        doc.detach(p);
    }
}

fn is_word(c: Option<char>) -> bool {
    c.is_some_and(|c| c.is_alphanumeric() || c == '_')
}

/// Narrow a replacement to what differs: returns `(prefix, suffix)`, the
/// byte lengths of the common head and tail of `old` and `new`. With
/// `whole_words` the changed middle is widened to whole words, the way a
/// reviewer expects to see a tracked change.
pub fn common_affixes(old: &str, new: &str, whole_words: bool) -> (usize, usize) {
    let mut p = 0;
    for ((i, a), b) in old.char_indices().zip(new.chars()) {
        if a != b {
            break;
        }
        p = i + a.len_utf8();
    }
    let mut s = 0;
    let (ro, rn) = (&old[p..], &new[p..]);
    for ((i, a), b) in ro.char_indices().rev().zip(rn.chars().rev()) {
        if a != b {
            break;
        }
        s = ro.len() - i;
    }
    if whole_words {
        while p > 0 {
            let before = old[..p].chars().next_back();
            if is_word(before)
                && (is_word(old[p..].chars().next()) || is_word(new[p..].chars().next()))
            {
                p -= before.map_or(1, char::len_utf8);
            } else {
                break;
            }
        }
        while s > 0 {
            let first = old[old.len() - s..].chars().next();
            let (ob, nb) = (
                old[..old.len() - s].chars().next_back(),
                new[..new.len() - s].chars().next_back(),
            );
            if is_word(first) && (is_word(ob) || is_word(nb)) {
                s -= first.map_or(1, char::len_utf8);
            } else {
                break;
            }
        }
    }
    (p, s)
}

/// `where` of the refusal for a tracked edit inside the same author's
/// pending insertion, so a caller can offer the untracked edit.
pub const SAME_AUTHOR: &str = "same-author insertion";

/// What [`replace_range`] did.
#[derive(Debug, Clone, Default)]
pub struct Replaced {
    /// Text removed (the part of the old text that differed).
    pub removed: String,
    /// Text written in its place.
    pub inserted: String,
    /// Revision ids written (tracked edits).
    pub revision_ids: Vec<u64>,
    /// Things the caller should pass on as receipt warnings.
    pub notes: Vec<String>,
    /// Set when an untracked edit changed text inside a pending insertion:
    /// the warning (also in `notes`, there followed by how to send the op
    /// tracked), for callers whose op has no `track` field.
    pub in_insertion: Option<String>,
}

/// The warning for an untracked edit of `old` into `new` inside the pending
/// insertion `ins`: the change becomes part of that author's revision.
/// `removed` and `inserted` are the characters that really change.
fn in_insertion_warning(
    doc: &XmlDoc,
    ins: NodeId,
    (old, new): (&str, &str),
    (removed, inserted): (&str, &str),
) -> String {
    let id = doc.attr(ins, W, "id").unwrap_or_default();
    let author = author_of(doc, ins);
    let author = if author.is_empty() {
        "an unnamed author".to_string()
    } else {
        author
    };
    let what = if doc.is(ins, W, "moveTo") {
        "pending move"
    } else {
        "pending insertion"
    };
    let clip = |t: &str| crate::anchor::clip(t, 60);
    if inserted.is_empty() {
        format!(
            "'{}' -> '{}' removes '{}' from {what} {id} by {author}, untracked (as Word does with Track Changes off): nothing records the removal",
            clip(old),
            clip(new),
            clip(removed)
        )
    } else {
        format!(
            "'{}' -> '{}' changes text inside {what} {id} by {author}, untracked (as Word does with Track Changes off): the new text counts as {author}'s and is accepted or rejected with that revision",
            clip(old),
            clip(new)
        )
    }
}

fn boundary_refusal(what: &str) -> lumeo_core::Refusal {
    unsupported(format!(
        "the text to replace {what}; replace the parts on each side separately, or narrow the text so it stays on one side"
    ))
}

/// The refusal for an edit whose changed characters lie partly inside the
/// stored result of a field and partly outside it: it names the field and
/// says which words are on which side, so the caller can edit each side
/// with the op that fits it.
fn field_boundary_refusal(
    model: &StoryModel,
    pm: &ParaModel,
    pieces: &[Piece],
) -> lumeo_core::Refusal {
    let Some(f) = pieces.iter().find_map(|pc| pm.items[pc.item].ctx.field) else {
        return boundary_refusal("crosses the boundary of a field");
    };
    let field = &model.fields[f as usize];
    let side = |inside: bool| -> String {
        pieces
            .iter()
            .filter(|pc| (pm.items[pc.item].ctx.field == Some(f)) == inside)
            .map(|pc| &pm.items[pc.item].text[pc.from..pc.to])
            .collect()
    };
    let shown = |t: &str| -> String {
        if t.chars().count() > 60 {
            format!("{}...", t.chars().take(60).collect::<String>())
        } else {
            t.to_string()
        }
    };
    unsupported(format!(
        "the text to change lies partly inside the stored result of a {} field ({}; it now shows '{}'): '{}' is ordinary text and '{}' is the field's result. A field's result is kept apart from the text around it, because Word recomputes it. Change the ordinary text with a replace_text whose target stays outside the field; change the stored result with set_field_result (or leave it to Word)",
        field.kind(),
        field.instr.trim(),
        shown(&field.result),
        shown(&side(false)),
        shown(&side(true)),
    ))
    .with_option(lumeo_core::FixOption::call(
        "List the fields with their ids and stored results",
        serde_json::json!({"tool": "read", "target": "fields"}),
    ))
}

/// Replace bytes `start..end` of the current text of paragraph `para` with
/// `new`. `model` must have been built from `doc` as it is now.
pub fn replace_range(
    doc: &mut XmlDoc,
    model: &StoryModel,
    para: usize,
    start: usize,
    end: usize,
    new: &str,
    track: Option<(&Track, &mut IdAlloc)>,
) -> Result<Replaced> {
    let pm: &ParaModel = &model.paras[para];
    let proj = pm.project(View::Current);
    let old = &proj.text[start..end];
    let (p, s) = common_affixes(old, new, track.is_some());
    let (cs, ce) = (start + p, end - s);
    let insert = &new[p..new.len() - s];
    let mut out = Replaced {
        removed: proj.text[cs..ce].to_string(),
        inserted: insert.to_string(),
        ..Replaced::default()
    };
    if cs == ce && insert.is_empty() {
        return Ok(out);
    }
    let pieces: Vec<Piece> = proj.pieces(cs, ce);
    // where new text goes when nothing is removed: after the character
    // before the insertion point, else before the character after it
    let anchor: Option<(usize, usize)> = match pieces.first() {
        Some(first) => Some((first.item, first.from)),
        None => {
            let prev = proj.text[..cs].chars().next_back().filter(|_| cs > start);
            match prev {
                Some(c) => proj
                    .item_at(cs - c.len_utf8())
                    .map(|pc| (pc.item, pc.from + c.len_utf8())),
                None => proj.item_at(cs).map(|pc| (pc.item, pc.from)),
            }
        }
    };
    let Some((anchor_item, anchor_off)) = anchor else {
        return Err(unsupported("there is no text at this position to edit"));
    };
    let involved: Vec<&Item> = pieces
        .iter()
        .map(|pc| &pm.items[pc.item])
        .chain(std::iter::once(&pm.items[anchor_item]))
        .collect();
    let ctx0 = involved[0].ctx;
    if involved.iter().any(|it| it.ctx.field != ctx0.field) {
        return Err(field_boundary_refusal(model, pm, &pieces));
    }
    if involved.iter().any(|it| it.ctx.ins != ctx0.ins) {
        return Err(boundary_refusal(
            "starts and ends on different sides of a pending tracked insertion",
        ));
    }
    if let (Some(first), Some(last)) = (pieces.first(), pieces.last()) {
        for it in &pm.items[first.item..=last.item] {
            if let ItemKind::Mark(m) = it.kind {
                if !m.survives_replacement() && !it.is_deleted() {
                    return Err(boundary_refusal(&format!("spans {}", m.describe())));
                }
            }
        }
    }
    if let Some(f) = ctx0.field {
        let field = &model.fields[f as usize];
        if !field.result_is_user_text() {
            out.notes.push(format!(
                "the edited text is the stored result of a {} field; Word recomputes it when fields are updated",
                field.kind()
            ));
        }
    }

    match track {
        None => {
            if let Some(ins) = ctx0.ins {
                let w = in_insertion_warning(doc, ins, (old, new), (&out.removed, insert));
                out.notes.push(format!(
                    "{w}. To record it as your own revision, add \"track\": {{\"author\": \"<your name>\"}}"
                ));
                out.in_insertion = Some(w);
            }
            replace_untracked(doc, pm, &pieces, (anchor_item, anchor_off), insert)
        }
        Some((track, ids)) => {
            if let Some(ins) = ctx0.ins {
                if author_of(doc, ins) == track.author && !track.separate {
                    return Err(unsupported(format!(
                        "the text is inside a pending insertion by {} (the same author as this tracked edit); Word edits its own pending insertion in place instead of recording a second revision. Send the op without \"track\" to edit the inserted text in place, or, if the correction must be a revision of its own that can be accepted or rejected separately, add \"separate_revision\": true to \"track\"",
                        track.author
                    ))
                    .at(SAME_AUTHOR));
                }
            }
            replace_tracked(
                doc,
                pm,
                &pieces,
                (anchor_item, anchor_off),
                insert,
                track,
                ids,
                &mut out,
            );
        }
    }
    Ok(out)
}

fn replace_untracked(
    doc: &mut XmlDoc,
    pm: &ParaModel,
    pieces: &[Piece],
    anchor: (usize, usize),
    insert: &str,
) {
    let has_special = insert.contains(['\t', '\n']);
    // pure insertion
    if pieces.is_empty() {
        let it = &pm.items[anchor.0];
        let run = it.run.expect("text items are in a run");
        if it.kind == ItemKind::Text && !has_special {
            let (lead, t, trail) = split_space(doc, it.node);
            let merged = format!("{}{insert}{}", &t[..anchor.1], &t[anchor.1..]);
            store_text(doc, it.node, &lead, &merged, &trail);
        } else if it.kind == ItemKind::Text {
            // split the text node around the insertion point
            let (lead, t, trail) = split_space(doc, it.node);
            let right = doc.shallow_clone(it.node);
            doc.insert_after(it.node, right);
            append_text(doc, run, insert, Some(right));
            store_text(doc, right, "", &t[anchor.1..], &trail);
            store_text(doc, it.node, &lead, &t[..anchor.1], "");
        } else if anchor.1 == 0 {
            append_text(doc, run, insert, Some(it.node));
        } else {
            let next = doc
                .index_in_parent(it.node)
                .and_then(|i| doc.children(run).get(i + 1).copied());
            append_text(doc, run, insert, next);
        }
        return;
    }
    for (n, pc) in pieces.iter().enumerate().rev() {
        let it = &pm.items[pc.item];
        let run = it.run.expect("text items are in a run");
        let ins = if n == 0 { insert } else { "" };
        if it.kind == ItemKind::Text {
            let (lead, t, trail) = split_space(doc, it.node);
            if ins.contains(['\t', '\n']) {
                let right = doc.shallow_clone(it.node);
                doc.insert_after(it.node, right);
                append_text(doc, run, ins, Some(right));
                store_text(doc, right, "", &t[pc.to..], &trail);
                store_text(doc, it.node, &lead, &t[..pc.from], "");
            } else {
                let merged = format!("{}{ins}{}", &t[..pc.from], &t[pc.to..]);
                store_text(doc, it.node, &lead, &merged, &trail);
            }
        } else {
            append_text(doc, run, ins, Some(it.node));
            doc.detach(it.node);
        }
        drop_if_empty(doc, run);
    }
}

/// Siblings that may sit between two runs of one tracked deletion: only
/// proofing marks. A bookmark or comment boundary between two deleted runs
/// stays outside the `w:del` wrappers, so accepting the deletion cannot take
/// it away.
fn is_neutral(doc: &XmlDoc, n: NodeId) -> bool {
    !doc.is_element(n) || doc.is(n, W, "proofErr")
}

/// Group runs into stretches of siblings that one wrapper can hold.
pub(crate) fn sibling_groups(doc: &XmlDoc, runs: &[NodeId]) -> Vec<(NodeId, NodeId)> {
    let mut groups: Vec<(NodeId, NodeId)> = vec![];
    for &r in runs {
        if let Some(last) = groups.last_mut() {
            if last.1 == r {
                continue;
            }
            if doc.parent(last.1) == doc.parent(r) {
                let parent = doc.parent(r).expect("runs are attached");
                let kids = doc.children(parent);
                let a = kids.iter().position(|&k| k == last.1).expect("attached");
                let b = kids.iter().position(|&k| k == r).expect("attached");
                if a < b && kids[a + 1..b].iter().all(|&k| is_neutral(doc, k)) {
                    last.1 = r;
                    continue;
                }
            }
        }
        groups.push((r, r));
    }
    groups
}

/// Wrap runs in `w:del` elements (one per stretch of siblings) and turn their
/// text into deleted text. Returns the wrappers.
pub(crate) fn wrap_deleted(
    doc: &mut XmlDoc,
    runs: &[NodeId],
    track: &Track,
    ids: &mut IdAlloc,
    used: &mut Vec<u64>,
) -> Vec<NodeId> {
    let mut wrappers = vec![];
    for (first, last) in sibling_groups(doc, runs) {
        let id = ids.take();
        used.push(id);
        let del = new_revision(doc, first, "del", id, track);
        doc.wrap(first, last, del);
        wrappers.push(del);
    }
    for &r in runs {
        mark_run_deleted(doc, r);
    }
    wrappers
}

#[allow(clippy::too_many_arguments)]
fn replace_tracked(
    doc: &mut XmlDoc,
    pm: &ParaModel,
    pieces: &[Piece],
    anchor: (usize, usize),
    insert: &str,
    track: &Track,
    ids: &mut IdAlloc,
    out: &mut Replaced,
) {
    if pieces.is_empty() {
        // insertion only: split the anchor run and put the w:ins in the gap
        let it = &pm.items[anchor.0];
        let run = it.run.expect("text items are in a run");
        let ins_run = new_run(doc, run, Some(run), insert);
        let id = ids.take();
        out.revision_ids.push(id);
        let ins = new_revision(doc, run, "ins", id, track);
        doc.append(ins, ins_run);
        if anchor.1 == 0 {
            split_before(doc, run, it.node, 0);
            doc.insert_before(run, ins);
        } else {
            split_after(doc, run, it.node, anchor.1);
            doc.insert_after(run, ins);
        }
        return;
    }
    let (first, last) = (pieces[0], pieces[pieces.len() - 1]);
    let (fi, li) = (&pm.items[first.item], &pm.items[last.item]);
    // the last node keeps its left part, the first node its right part, so
    // every piece's node ends up wholly inside the changed stretch
    split_after(
        doc,
        doc.parent(li.node).expect("attached"),
        li.node,
        last.to,
    );
    split_before(
        doc,
        doc.parent(fi.node).expect("attached"),
        fi.node,
        first.from,
    );
    let mut runs: Vec<NodeId> = vec![];
    for pc in pieces {
        let run = doc.parent(pm.items[pc.item].node).expect("attached");
        if runs.last() != Some(&run) {
            runs.push(run);
        }
    }
    let first_run = runs[0];
    let wrappers = wrap_deleted(doc, &runs, track, ids, &mut out.revision_ids);
    if !insert.is_empty() {
        // the new text reads like the first character it replaces
        let ins_run = new_run(doc, first_run, Some(first_run), insert);
        let id = ids.take();
        out.revision_ids.push(id);
        let ins = new_revision(doc, wrappers[0], "ins", id, track);
        doc.append(ins, ins_run);
        doc.insert_after(wrappers[0], ins);
    }
}

/// Run formatting that covers the most characters of a paragraph's current
/// text: the run to copy so new text reads like the paragraph's body text
/// rather than like a bold label at its start.
pub fn dominant_run(pm: &ParaModel) -> Option<NodeId> {
    let mut weights: Vec<(NodeId, usize)> = vec![];
    for it in &pm.items {
        if !it.visible(View::Current) || it.kind != ItemKind::Text {
            continue;
        }
        let Some(run) = it.run else { continue };
        match weights.iter_mut().find(|w| w.0 == run) {
            Some(w) => w.1 += it.text.chars().count(),
            None => weights.push((run, it.text.chars().count())),
        }
    }
    // the first of the longest; ties go to the earliest run
    let best = weights.iter().map(|w| w.1).max()?;
    weights.into_iter().find(|w| w.1 == best).map(|w| w.0)
}

/// True when a mark of this kind sits among `items`.
pub fn has_mark(items: &[Item], mark: Mark) -> bool {
    items.iter().any(|i| i.kind == ItemKind::Mark(mark))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn affixes_narrow_to_the_difference() {
        let (p, s) = common_affixes("advance payment terms", "advance settlement terms", false);
        assert_eq!((p, s), (8, 10));
        let (p, s) = common_affixes("advance payment terms", "advance settlement terms", true);
        assert_eq!((p, s), (8, 6));
        assert_eq!(
            common_affixes("Customer Portal", "Client Portal", true),
            (0, 7)
        );
        assert_eq!(
            common_affixes("Customer Portal", "Client Portal", false),
            (1, 7)
        );
        assert_eq!(common_affixes("abc", "abc", false), (3, 0));
        assert_eq!(common_affixes("aaa", "aa", false), (2, 0));
        assert_eq!(common_affixes("30", "45", true), (0, 0));
        assert_eq!(common_affixes("x 30 days", "x 45 days", true), (2, 5));
    }
}
