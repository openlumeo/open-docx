//! Accepting and rejecting revision elements in one part's tree.
//!
//! What each decision does, as Word does it:
//!
//! | revision                         | accept                          | reject                         |
//! |----------------------------------|---------------------------------|--------------------------------|
//! | `w:ins`, `w:moveTo` (content)    | wrapper goes, content stays     | content goes                   |
//! | `w:del`, `w:moveFrom` (content)  | content goes                    | wrapper goes, text is live again |
//! | inserted paragraph mark          | mark is plain                   | paragraph joins the next one   |
//! | deleted paragraph mark           | paragraph joins the next one    | mark is plain                  |
//! | inserted / deleted table row     | row stays / row goes            | row goes / row stays           |
//! | inserted / deleted cell          | cell stays / cell goes          | cell goes / cell stays         |
//! | `w:cellMerge`                    | the new vertical merge          | the old vertical merge         |
//! | `w:rPrChange`, `w:pPrChange`, `w:sectPrChange`, `w:tblPrChange`, `w:tblPrExChange`, `w:trPrChange`, `w:tcPrChange`, `w:tblGridChange` | record goes | the old properties are put back |
//! | `w:numPr/w:ins`                  | numbering stays                 | numbering goes                 |
//! | `w:numberingChange`              | record goes                     | refused by the caller          |
//!
//! A paragraph that joins the next one gives it its content and disappears;
//! the next paragraph keeps its own properties, because they belong to the
//! paragraph mark that survives.
//!
//! Content that goes takes with it what was anchored in it: the caller
//! removes the comments and notes whose references were there
//! ([`Outcome::comments`], [`Outcome::footnotes`], [`Outcome::endnotes`]).
//! Range markers with only one end in the removed content (a bookmark, a
//! comment range) are moved out, so the pair stays balanced.

use crate::model::{cells, rows, table_grid};
use crate::names::W;
use crate::read::revisions::Shape;
use crate::track::is_revision;
use lumeo_core::xmltree::{NodeId, XmlDoc};
use std::collections::{BTreeSet, HashSet};

/// After rows went: a vertically merged cell that continues nothing (the row
/// that started its merge is gone) starts the merge itself, or is a plain
/// cell when nothing below continues it either, as when a row is deleted.
fn repair_merges(doc: &mut XmlDoc, tbl: NodeId) {
    let grid = table_grid(doc, tbl);
    let has = |r: usize, col: usize, span: usize, f: &dyn Fn(Option<bool>) -> bool| {
        grid.get(r).is_some_and(|row| {
            row.cells
                .iter()
                .any(|c| c.col == col && c.span == span && f(c.vmerge))
        })
    };
    for (r, row) in grid.iter().enumerate() {
        for c in &row.cells {
            if c.vmerge != Some(false) || (r > 0 && has(r - 1, c.col, c.span, &|v| v.is_some())) {
                continue;
            }
            let Some(vm) = doc.path(c.node, W, &["tcPr", "vMerge"]) else {
                continue;
            };
            if has(r + 1, c.col, c.span, &|v| v == Some(false)) {
                doc.set_attr(vm, W, "val", "w", "restart");
            } else {
                doc.detach(vm);
            }
        }
    }
}

/// One revision element to resolve.
#[derive(Debug, Clone)]
pub(super) struct Pick {
    pub node: NodeId,
    pub shape: Shape,
}

/// A revision nobody selected that left with the content it was in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Lost {
    pub id: String,
    pub kind: String,
    pub author: String,
}

/// What resolving did besides the decisions themselves.
#[derive(Debug, Default)]
pub(super) struct Outcome {
    /// Ids of comments, footnotes and endnotes whose reference was removed.
    pub comments: BTreeSet<String>,
    pub footnotes: BTreeSet<String>,
    pub endnotes: BTreeSet<String>,
    pub lost: Vec<Lost>,
    /// Names of bookmarks that lay wholly inside removed content.
    pub bookmarks: Vec<String>,
    /// Drawings, pictures and embedded objects removed.
    pub objects: usize,
    /// Section breaks that went with a removed paragraph mark.
    pub sections: usize,
    /// Paragraphs that joined the next one or were removed.
    pub joined: usize,
    /// Paragraph marks that could not be removed (nothing to join).
    pub kept_marks: usize,
    pub rows: usize,
    pub cells: usize,
}

fn attached(doc: &XmlDoc, n: NodeId) -> bool {
    doc.is_ancestor_or_self(doc.document(), n)
}

fn content_goes(shape: Shape, accept: bool) -> bool {
    matches!(
        (shape, accept),
        (Shape::InsContent, false)
            | (Shape::DelContent, true)
            | (Shape::InsRow, false)
            | (Shape::DelRow, true)
            | (Shape::InsCell, false)
            | (Shape::DelCell, true)
    )
}

/// Range markers: a pair must keep both ends or lose both.
fn is_range_marker(doc: &XmlDoc, n: NodeId) -> bool {
    doc.ns(n) == W
        && matches!(
            doc.local(n),
            "bookmarkStart"
                | "bookmarkEnd"
                | "commentRangeStart"
                | "commentRangeEnd"
                | "permStart"
                | "permEnd"
                | "moveFromRangeStart"
                | "moveFromRangeEnd"
                | "moveToRangeStart"
                | "moveToRangeEnd"
                | "customXmlInsRangeStart"
                | "customXmlInsRangeEnd"
                | "customXmlDelRangeStart"
                | "customXmlDelRangeEnd"
                | "customXmlMoveFromRangeStart"
                | "customXmlMoveFromRangeEnd"
                | "customXmlMoveToRangeStart"
                | "customXmlMoveToRangeEnd"
        )
}

fn lost_of(doc: &XmlDoc, n: NodeId) -> Lost {
    Lost {
        id: doc.attr(n, W, "id").unwrap_or_default(),
        kind: crate::read::revisions::revision_kind(doc, n),
        author: doc.attr(n, W, "author").unwrap_or_default(),
    }
}

/// Remove `target` with everything in it, noting what depended on it.
fn remove_subtree(doc: &mut XmlDoc, target: NodeId, selected: &HashSet<NodeId>, out: &mut Outcome) {
    let inside = doc.descendants(target);
    let mut hoist: Vec<NodeId> = vec![];
    for &n in &inside {
        if doc.ns(n) != W {
            continue;
        }
        let id = doc.attr(n, W, "id").unwrap_or_default();
        match doc.local(n) {
            "commentReference" => {
                out.comments.insert(id);
            }
            "footnoteReference" => {
                out.footnotes.insert(id);
            }
            "endnoteReference" => {
                out.endnotes.insert(id);
            }
            "drawing" | "pict" | "object" => out.objects += 1,
            "bookmarkStart" | "bookmarkEnd" => {
                let start = doc.local(n) == "bookmarkStart";
                let other = if start {
                    "bookmarkEnd"
                } else {
                    "bookmarkStart"
                };
                let paired = inside
                    .iter()
                    .any(|&m| doc.is(m, W, other) && doc.attr(m, W, "id").as_deref() == Some(&id));
                if !paired {
                    hoist.push(n);
                } else if start {
                    out.bookmarks
                        .push(doc.attr(n, W, "name").unwrap_or_default());
                }
            }
            _ if is_range_marker(doc, n) => {
                if !selected.contains(&n) {
                    hoist.push(n);
                }
            }
            _ if is_revision(doc, n) && !selected.contains(&n) => {
                let lost = lost_of(doc, n);
                if !out.lost.contains(&lost) {
                    out.lost.push(lost);
                }
            }
            _ => {}
        }
    }
    for h in hoist {
        doc.detach(h);
        doc.insert_before(target, h);
    }
    let parent = doc.parent(target);
    doc.detach(target);
    prune_emptied(doc, parent, selected, out);
}

/// After a removal: wrappers, rows and tables left with nothing in them go too.
fn prune_emptied(
    doc: &mut XmlDoc,
    mut cur: Option<NodeId>,
    selected: &HashSet<NodeId>,
    out: &mut Outcome,
) {
    while let Some(p) = cur {
        if doc.ns(p) != W {
            break;
        }
        let next = doc.parent(p);
        match doc.local(p) {
            "ins" | "del" | "moveFrom" | "moveTo" | "hyperlink" | "smartTag"
                if doc.elements(p).next().is_none() =>
            {
                if is_revision(doc, p) && !selected.contains(&p) {
                    let lost = lost_of(doc, p);
                    if !out.lost.contains(&lost) {
                        out.lost.push(lost);
                    }
                }
                doc.detach(p);
            }
            "tr" if cells(doc, p).is_empty() => {
                doc.detach(p);
                out.rows += 1;
            }
            "tbl" if rows(doc, p).is_empty() => {
                doc.detach(p);
                // a cell must end with a paragraph
                if let Some(holder) = next.filter(|&h| doc.is(h, W, "tc")) {
                    let last = doc.elements(holder).next_back();
                    if !last.is_some_and(|l| doc.is(l, W, "p")) {
                        let para = doc.new_element(holder, W, "p", "w");
                        doc.append(holder, para);
                    }
                }
                break;
            }
            _ => break,
        }
        cur = next;
    }
}

/// A deleted run is live text again: `w:delText` -> `w:t`.
fn undelete(doc: &mut XmlDoc, root: NodeId) {
    let other_deletion =
        |d: &XmlDoc, n: NodeId| d.ns(n) == W && matches!(d.local(n), "del" | "moveFrom");
    for n in doc.descendants_filtered(root, &other_deletion) {
        if doc.is(n, W, "delText") {
            doc.rename_local(n, "t");
        } else if doc.is(n, W, "delInstrText") {
            doc.rename_local(n, "instrText");
        }
    }
}

/// Remove a property container the resolution left empty (`w:rPr`, and the
/// `w:pPr` around a paragraph mark's `w:rPr`; `w:trPr`, `w:tcPr`, `w:tblPrEx`).
fn prune_props(doc: &mut XmlDoc, holder: NodeId) {
    let mut cur = Some(holder);
    while let Some(h) = cur {
        if doc.ns(h) != W
            || !matches!(doc.local(h), "rPr" | "pPr" | "trPr" | "tcPr" | "tblPrEx")
            || doc.elements(h).next().is_some()
            || doc.try_el(h).is_some_and(|e| !e.attrs.is_empty())
        {
            break;
        }
        cur = doc.parent(h);
        doc.detach(h);
    }
}

/// Children of the holder that are not part of the old properties a change
/// record stores, and so stay when the old properties are put back.
fn stays_on_reject(change: &str, local: &str) -> bool {
    match change {
        "rPrChange" => matches!(local, "ins" | "del" | "moveFrom" | "moveTo"),
        "pPrChange" => matches!(local, "rPr" | "sectPr"),
        "sectPrChange" => matches!(local, "headerReference" | "footerReference"),
        "trPrChange" => matches!(local, "ins" | "del"),
        "tcPrChange" => matches!(local, "cellIns" | "cellDel" | "cellMerge"),
        _ => false,
    }
}

/// Put the old properties of a change record back into its holder.
fn restore_props(doc: &mut XmlDoc, change: NodeId) {
    let Some(holder) = doc.parent(change) else {
        return;
    };
    let kind = doc.local(change).to_string();
    let old = doc.elements(change).next();
    let mut kept: Vec<NodeId> = vec![];
    for k in doc.children(holder).to_vec() {
        let stays = doc.ns(k) == W && k != change && stays_on_reject(&kind, doc.local(k));
        doc.detach(k);
        if stays {
            kept.push(k);
        }
    }
    let old_kids: Vec<NodeId> = old.map(|o| doc.children(o).to_vec()).unwrap_or_default();
    // revision marks and header references come before the properties;
    // w:rPr, w:sectPr and row or cell marks come after them
    let first = matches!(kind.as_str(), "rPrChange" | "sectPrChange");
    if first {
        for k in &kept {
            doc.append(holder, *k);
        }
    }
    for k in old_kids {
        doc.detach(k);
        doc.append(holder, k);
    }
    if !first {
        for k in &kept {
            doc.append(holder, *k);
        }
    }
    prune_props(doc, holder);
}

fn set_vmerge(doc: &mut XmlDoc, tcpr: NodeId, want: Option<&str>) {
    if let Some(old) = doc.child(tcpr, W, "vMerge") {
        doc.detach(old);
    }
    let val = match want {
        Some("rest") => Some("restart"),
        Some("cont") => None,
        _ => return,
    };
    let v = doc.new_element(tcpr, W, "vMerge", "w");
    if let Some(val) = val {
        doc.set_attr(v, W, "val", "w", val);
    }
    // w:vMerge follows w:tcW, w:gridSpan and w:hMerge
    let after = doc
        .elements(tcpr)
        .rfind(|&c| matches!(doc.local(c), "cnfStyle" | "tcW" | "gridSpan" | "hMerge"));
    match after {
        Some(a) => doc.insert_after(a, v),
        None => doc.insert(tcpr, 0, v),
    }
}

fn is_block(doc: &XmlDoc, n: NodeId) -> bool {
    doc.ns(n) == W && matches!(doc.local(n), "p" | "tbl" | "sdt" | "customXml")
}

/// Move `content` (children of `p`, in order) into `next` at child index
/// `at`. A chain of joins carries what is left of every joined paragraph
/// (its bookmarks, say) on to the next one, so this must not cost more than
/// the two child lists: one stretch of siblings moves in a temporary
/// wrapper, which is then dissolved.
fn move_content(doc: &mut XmlDoc, p: NodeId, content: &[NodeId], next: NodeId, at: usize) {
    let (Some(&first), Some(&last)) = (content.first(), content.last()) else {
        return;
    };
    let kids = doc.children(p);
    let a = kids.iter().position(|&k| k == first);
    let b = kids.iter().position(|&k| k == last);
    let in_one_stretch =
        matches!((a, b), (Some(a), Some(b)) if b >= a && b - a + 1 == content.len());
    if !in_one_stretch {
        for (k, &c) in content.iter().enumerate() {
            doc.detach(c);
            doc.insert(next, at + k, c);
        }
        return;
    }
    let holder = doc.new_element_q("w:x", W);
    doc.wrap(first, last, holder);
    doc.detach(holder);
    doc.insert(next, at, holder);
    doc.unwrap(holder);
}

/// The paragraph mark of `p` goes: its content joins the next paragraph.
fn drop_paragraph_mark(doc: &mut XmlDoc, p: NodeId, selected: &HashSet<NodeId>, out: &mut Outcome) {
    let Some(parent) = doc.parent(p) else {
        return;
    };
    let siblings: Vec<NodeId> = doc.elements(parent).collect();
    let at = siblings.iter().position(|&s| s == p).unwrap_or(0);
    let following = siblings[at + 1..]
        .iter()
        .copied()
        .find(|&s| is_block(doc, s));
    let before = siblings[..at]
        .iter()
        .rev()
        .copied()
        .find(|&s| is_block(doc, s));
    let has_section = doc.path(p, W, &["pPr", "sectPr"]).is_some();
    let content: Vec<NodeId> = doc
        .children(p)
        .iter()
        .copied()
        .filter(|&c| !doc.is(c, W, "pPr"))
        .collect();
    // range markers and proofing marks are not content: a paragraph left
    // with nothing else is empty
    let has_content = content
        .iter()
        .any(|&c| doc.is_element(c) && !is_range_marker(doc, c) && !doc.is(c, W, "proofErr"));
    // revisions of other reviewers recorded on the mark go with it
    let mut lost: Vec<Lost> = vec![];
    if let Some(ppr) = doc.child(p, W, "pPr") {
        for n in doc.descendants(ppr) {
            if is_revision(doc, n) && !selected.contains(&n) {
                lost.push(lost_of(doc, n));
            }
        }
    }
    match following.filter(|&f| doc.is(f, W, "p")) {
        Some(next) => {
            let at = doc
                .child(next, W, "pPr")
                .and_then(|x| doc.index_in_parent(x))
                .map_or(0, |i| i + 1);
            move_content(doc, p, &content, next, at);
            doc.detach(p);
        }
        // nothing to join: an empty paragraph can still go, unless its
        // container would then end without a paragraph
        None if !has_content
            && (following.is_some() || before.is_some_and(|b| doc.is(b, W, "p"))) =>
        {
            // a bookmark that lay wholly in the paragraph goes with it; a
            // marker whose other end is elsewhere stays where the paragraph was
            for &c in &content {
                if !is_range_marker(doc, c) {
                    continue;
                }
                let local = doc.local(c).to_string();
                let id = doc.attr(c, W, "id");
                let pair = match local.as_str() {
                    "bookmarkStart" => Some("bookmarkEnd"),
                    "bookmarkEnd" => Some("bookmarkStart"),
                    _ => None,
                };
                let paired = pair.is_some_and(|other| {
                    content
                        .iter()
                        .any(|&m| doc.is(m, W, other) && doc.attr(m, W, "id") == id)
                });
                if paired {
                    if local == "bookmarkStart" {
                        out.bookmarks
                            .push(doc.attr(c, W, "name").unwrap_or_default());
                    }
                } else {
                    doc.detach(c);
                    doc.insert_before(p, c);
                }
            }
            doc.detach(p);
        }
        None => {
            out.kept_marks += 1;
            return;
        }
    }
    out.joined += 1;
    if has_section {
        out.sections += 1;
    }
    for l in lost {
        if !out.lost.contains(&l) {
            out.lost.push(l);
        }
    }
}

/// Resolve the picked revision elements of one part. Picks must be in
/// document order. Nothing is refused here: the caller has already turned
/// away what cannot be resolved.
pub(super) fn resolve(doc: &mut XmlDoc, picks: &[Pick], accept: bool, out: &mut Outcome) {
    let selected: HashSet<NodeId> = picks.iter().map(|p| p.node).collect();
    // the ends of the range markers that go, found before anything moves
    let mut range_ends: Vec<NodeId> = vec![];
    let ranged: Vec<&Pick> = picks
        .iter()
        .filter(|p| {
            matches!(
                p.shape,
                Shape::MoveRange | Shape::InsWrapperRange | Shape::DelWrapperRange
            )
        })
        .collect();
    if !ranged.is_empty() {
        let all = doc.descendants(doc.document());
        for p in &ranged {
            let end = doc.local(p.node).replace("Start", "End");
            let id = doc.attr(p.node, W, "id");
            if let Some(&e) = all
                .iter()
                .find(|&&n| doc.is(n, W, &end) && doc.attr(n, W, "id") == id)
            {
                range_ends.push(e);
            }
        }
    }
    // paragraphs whose mark goes, found while the marks are still in place
    let mut marks: Vec<(NodeId, Option<NodeId>, bool)> = vec![];
    for p in picks {
        if matches!(p.shape, Shape::InsMark | Shape::DelMark) {
            let para = doc
                .parent(p.node)
                .and_then(|rpr| doc.parent(rpr))
                .and_then(|ppr| doc.parent(ppr))
                .filter(|&x| doc.is(x, W, "p"));
            marks.push((p.node, para, (p.shape == Shape::InsMark) != accept));
        }
    }

    // 1. content that goes, with what depended on it
    let mut row_tables: Vec<NodeId> = vec![];
    for p in picks {
        if !content_goes(p.shape, accept) || !attached(doc, p.node) {
            continue;
        }
        let target = match p.shape {
            Shape::InsRow | Shape::DelRow => doc.ancestor(p.node, W, "tr"),
            Shape::InsCell | Shape::DelCell => doc.ancestor(p.node, W, "tc"),
            _ => Some(p.node),
        };
        let Some(target) = target else { continue };
        match p.shape {
            Shape::InsRow | Shape::DelRow => {
                out.rows += 1;
                row_tables.extend(doc.ancestor(target, W, "tbl"));
            }
            Shape::InsCell | Shape::DelCell => out.cells += 1,
            _ => {}
        }
        remove_subtree(doc, target, &selected, out);
    }
    for tbl in row_tables {
        if attached(doc, tbl) {
            repair_merges(doc, tbl);
        }
    }

    // 2. wrappers that go while their content stays
    for p in picks {
        let unwrap = matches!(
            (p.shape, accept),
            (Shape::InsContent, true) | (Shape::DelContent, false)
        );
        if !unwrap || !attached(doc, p.node) {
            continue;
        }
        if !accept {
            undelete(doc, p.node);
        }
        doc.unwrap(p.node);
    }

    // 3. property changes and marks that become plain
    for p in picks {
        if !attached(doc, p.node) {
            continue;
        }
        let holder = doc.parent(p.node);
        match (p.shape, accept) {
            (Shape::Props, true)
            | (Shape::NumberingChange, _)
            | (Shape::InsRow, true)
            | (Shape::DelRow, false)
            | (Shape::InsCell, true)
            | (Shape::DelCell, false)
            | (Shape::NumIns, true) => {
                doc.detach(p.node);
                if let Some(h) = holder {
                    prune_props(doc, h);
                }
            }
            (Shape::Props, false) => restore_props(doc, p.node),
            (Shape::NumIns, false) => {
                // the numbering itself was the insertion
                if let Some(numpr) = holder {
                    let ppr = doc.parent(numpr);
                    doc.detach(numpr);
                    if let Some(ppr) = ppr {
                        prune_props(doc, ppr);
                    }
                }
            }
            (Shape::CellMerge, _) => {
                let want = doc.attr(p.node, W, if accept { "vMerge" } else { "vMergeOrig" });
                doc.detach(p.node);
                if let Some(tcpr) = holder {
                    set_vmerge(doc, tcpr, want.as_deref());
                    prune_props(doc, tcpr);
                }
            }
            _ => {}
        }
    }

    // 4. paragraph marks, in document order so a chain of joins carries on
    for (mark, para, goes) in marks {
        if !attached(doc, mark) {
            continue;
        }
        let holder = doc.parent(mark);
        doc.detach(mark);
        if let Some(h) = holder {
            prune_props(doc, h);
        }
        if goes {
            if let Some(para) = para {
                drop_paragraph_mark(doc, para, &selected, out);
            }
        }
    }

    // 5. range markers of the moves and wrappers that were resolved
    for p in ranged {
        doc.detach(p.node);
    }
    for e in range_ends {
        doc.detach(e);
    }
}
