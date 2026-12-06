//! Pending revisions: the inventory `read revisions` lists and the review
//! ops select from, and the revision-id check.
//!
//! One entry per revision element. What an entry says:
//!
//! | field     | meaning                                                          |
//! |-----------|------------------------------------------------------------------|
//! | `id`      | `w:id` (not always unique in files written by other tools)        |
//! | `kind`    | `ins`, `del`, `moveFrom`, `moveTo`, `paragraph_mark_ins`, `row_del`, `rPrChange`, `pPrChange`... |
//! | `author`, `date` | as recorded                                                |
//! | `at`      | the paragraph (or story) that holds it                            |
//! | `text`    | inserted or deleted text (first 100 characters)                   |
//! | `was`, `now` | property changes: the formatting before and after              |
//! | `move`    | the name that ties a move's source to its destination             |
//! | `inside`  | id of the pending revision this one is nested in                  |
//! | `depends` | what leaves the document with the revision's content, and on which decision |

use super::{CheckSpec, ReadCtx, ReadTarget};
use crate::anchor::{clip, Loaded};
use crate::names::{M, W};
use crate::track::is_revision;
use lumeo_core::xmltree::{NodeId, XmlDoc};
use lumeo_core::Result;
use serde_json::{json, Map, Value};
use std::collections::{BTreeMap, HashMap};

pub(super) const TARGETS: &[ReadTarget] = &[ReadTarget {
    name: "revisions",
    about: "pending tracked changes: id, kind, author, date, place, text, what depends on each",
    list: revisions,
    summary: Some(summary),
}];

pub(super) const CHECKS: &[CheckSpec] = &[CheckSpec {
    name: "docx.revision_ids",
    ok: "revision ids are unique",
    failed: "revision ids are used more than once (Word opens such files; the ids this engine writes are unique)",
    run: revision_ids,
}];

/// Where a revision element sits, which decides what accepting or rejecting
/// it does to the document.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Shape {
    /// `w:ins` / `w:moveTo` around inline content.
    InsContent,
    /// `w:del` / `w:moveFrom` around inline content.
    DelContent,
    /// Inserted (or moved-in) paragraph mark: `w:pPr/w:rPr/w:ins`.
    InsMark,
    /// Deleted (or moved-away) paragraph mark.
    DelMark,
    /// `w:trPr/w:ins`, `w:trPr/w:del`: a whole table row.
    InsRow,
    DelRow,
    /// `w:tcPr/w:cellIns`, `w:cellDel`, `w:cellMerge`.
    InsCell,
    DelCell,
    CellMerge,
    /// `w:numPr/w:ins`: numbering was added to the paragraph.
    NumIns,
    /// A property change holding the old properties (`w:rPrChange`...).
    Props,
    /// `w:numberingChange`: only the old number's text is recorded.
    NumberingChange,
    /// `w:moveFromRangeStart` / `w:moveToRangeStart`.
    MoveRange,
    /// `w:customXml{Ins,MoveTo}RangeStart`: an inserted content-control wrapper.
    InsWrapperRange,
    /// `w:customXml{Del,MoveFrom}RangeStart`.
    DelWrapperRange,
    /// Somewhere the engine does not resolve (inside an equation, say).
    Unknown,
}

impl Shape {
    /// The group a `kind` filter can name: insertion, deletion or formatting
    /// (`move` is decided by the element's name, see [`Rev::groups`]).
    fn group(self) -> &'static str {
        match self {
            Shape::InsContent
            | Shape::InsMark
            | Shape::InsRow
            | Shape::InsCell
            | Shape::NumIns
            | Shape::InsWrapperRange => "insertion",
            Shape::DelContent
            | Shape::DelMark
            | Shape::DelRow
            | Shape::DelCell
            | Shape::DelWrapperRange => "deletion",
            Shape::Props | Shape::CellMerge | Shape::NumberingChange => "formatting",
            Shape::MoveRange => "move",
            Shape::Unknown => "other",
        }
    }
}

/// The kind groups a filter can name besides the exact kinds.
pub(crate) const GROUPS: &[&str] = &["insertion", "deletion", "move", "formatting"];

/// One pending revision element.
#[derive(Debug, Clone)]
pub(crate) struct Rev {
    /// Index into [`ReadCtx::stories`].
    pub story: usize,
    pub node: NodeId,
    pub id: String,
    pub shape: Shape,
    /// `ins`, `paragraph_mark_del`, `row_ins`, `rPrChange`...
    pub kind: String,
    pub author: String,
    pub date: Option<String>,
    /// Index of the paragraph that holds it, when one does.
    pub para: Option<usize>,
    /// Paragraphs it covers when it is not inside one (a row, a table).
    pub covers: Vec<usize>,
    pub at: String,
    /// Name of the move this element belongs to.
    pub move_name: Option<String>,
}

impl Rev {
    pub fn is_move(&self) -> bool {
        self.kind.contains("move") || self.kind.contains("Move")
    }
    /// A range marker is part of its move, never a revision of its own.
    pub fn is_marker(&self) -> bool {
        self.shape == Shape::MoveRange
    }
    pub fn in_group(&self, group: &str) -> bool {
        if self.is_move() {
            return group == "move";
        }
        self.shape.group() == group
    }
}

fn parent_is(doc: &XmlDoc, node: NodeId, local: &str) -> bool {
    doc.parent(node).is_some_and(|p| doc.is(p, W, local))
}

/// Shape and kind name of a revision element.
pub(crate) fn classify(doc: &XmlDoc, node: NodeId) -> (Shape, String) {
    let local = doc.local(node).to_string();
    let parent = doc.parent(node);
    let parent_local = parent.map_or("", |p| doc.local(p)).to_string();
    let parent_w = parent.is_some_and(|p| doc.ns(p) == W);
    let on_mark =
        parent_w && parent_local == "rPr" && parent.is_some_and(|p| parent_is(doc, p, "pPr"));
    let content = matches!(local.as_str(), "ins" | "del" | "moveFrom" | "moveTo");
    let ins_like = matches!(local.as_str(), "ins" | "moveTo");
    if content {
        if on_mark {
            let shape = if ins_like {
                Shape::InsMark
            } else {
                Shape::DelMark
            };
            return (shape, format!("paragraph_mark_{local}"));
        }
        if parent_w && parent_local == "trPr" {
            let shape = if ins_like {
                Shape::InsRow
            } else {
                Shape::DelRow
            };
            return (shape, format!("row_{local}"));
        }
        if parent_w && parent_local == "numPr" && local == "ins" {
            return (Shape::NumIns, "numbering_ins".into());
        }
        let holds_content = parent_w
            && !matches!(
                parent_local.as_str(),
                "rPr" | "pPr" | "tcPr" | "tblPr" | "sectPr" | "numPr" | "trPr"
            );
        if holds_content && doc.ancestor(node, M, "oMath").is_none() {
            let shape = if ins_like {
                Shape::InsContent
            } else {
                Shape::DelContent
            };
            return (shape, local);
        }
        let place = if parent_w {
            parent_local
        } else {
            "equation".to_string()
        };
        return (Shape::Unknown, format!("{local} in {place}"));
    }
    match local.as_str() {
        "rPrChange" if on_mark => (Shape::Props, "paragraph_mark_rPrChange".into()),
        "rPrChange" | "pPrChange" | "sectPrChange" | "tblPrChange" | "tblPrExChange"
        | "trPrChange" | "tcPrChange" | "tblGridChange" => {
            let holder = local.trim_end_matches("Change");
            if parent_w && parent_local == holder {
                (Shape::Props, local)
            } else {
                (Shape::Unknown, format!("{local} in {parent_local}"))
            }
        }
        "cellIns" => (Shape::InsCell, local),
        "cellDel" => (Shape::DelCell, local),
        "cellMerge" => (Shape::CellMerge, local),
        "numberingChange" => (Shape::NumberingChange, local),
        "moveFromRangeStart" | "moveToRangeStart" => (Shape::MoveRange, local),
        "customXmlInsRangeStart" | "customXmlMoveToRangeStart" => (Shape::InsWrapperRange, local),
        "customXmlDelRangeStart" | "customXmlMoveFromRangeStart" => (Shape::DelWrapperRange, local),
        _ => (Shape::Unknown, local),
    }
}

/// What a revision element records: `ins`, `del`, `moveFrom`, `moveTo`,
/// `paragraph_mark_ins`, `paragraph_mark_del`, `rPrChange`...
pub(crate) fn revision_kind(doc: &XmlDoc, node: NodeId) -> String {
    classify(doc, node).1
}

/// Text inside a revision element (inserted or deleted text). A row reads
/// cell by cell: `Filing fee | $100`.
pub(crate) fn text_of(doc: &XmlDoc, node: NodeId) -> String {
    if doc.is(node, W, "tr") {
        return crate::model::cells(doc, node)
            .into_iter()
            .map(|c| text_of(doc, c))
            .collect::<Vec<_>>()
            .join(" | ");
    }
    doc.descendants(node)
        .into_iter()
        .filter(|&n| doc.is(n, W, "t") || doc.is(n, W, "delText"))
        .map(|n| crate::model::effective_text(doc, n))
        .collect()
}

/// The element whose content goes when the revision's content is removed:
/// the wrapper itself, the row or the cell.
pub(crate) fn content_root(doc: &XmlDoc, rev: &Rev) -> Option<NodeId> {
    match rev.shape {
        Shape::InsContent | Shape::DelContent => Some(rev.node),
        Shape::InsRow | Shape::DelRow => doc.ancestor(rev.node, W, "tr"),
        Shape::InsCell | Shape::DelCell => doc.ancestor(rev.node, W, "tc"),
        _ => None,
    }
}

/// Every pending revision element of every story, in document order.
pub(crate) fn inventory(ctx: &ReadCtx) -> Vec<Rev> {
    let mut out = vec![];
    for (si, l) in ctx.stories.iter().enumerate() {
        let doc = &*l.doc;
        let owned = ctx.owned(l);
        let pos: HashMap<NodeId, usize> = owned.iter().enumerate().map(|(i, &n)| (n, i)).collect();
        // move ranges: (name, is_from, start position, end position)
        let mut ranges: Vec<(String, bool, usize, usize)> = vec![];
        for (i, &n) in owned.iter().enumerate() {
            let from = doc.is(n, W, "moveFromRangeStart");
            if !(from || doc.is(n, W, "moveToRangeStart")) {
                continue;
            }
            let id = doc.attr(n, W, "id");
            let end_name = if from {
                "moveFromRangeEnd"
            } else {
                "moveToRangeEnd"
            };
            let end = owned[i + 1..]
                .iter()
                .position(|&e| doc.is(e, W, end_name) && doc.attr(e, W, "id") == id)
                .map_or(owned.len(), |k| i + 1 + k);
            ranges.push((doc.attr(n, W, "name").unwrap_or_default(), from, i, end));
        }
        for (i, &n) in owned.iter().enumerate() {
            if !is_revision(doc, n) {
                continue;
            }
            let (shape, kind) = classify(doc, n);
            let para = para_of(l, n);
            let mut covers = vec![];
            let mut held_by = "";
            if para.is_none() {
                let holder = match shape {
                    Shape::InsRow | Shape::DelRow => doc.ancestor(n, W, "tr"),
                    Shape::InsCell | Shape::DelCell | Shape::CellMerge => doc.ancestor(n, W, "tc"),
                    // the nearest table, row or cell it is a property of
                    _ => doc
                        .ancestors(n)
                        .into_iter()
                        .find(|&a| doc.ns(a) == W && matches!(doc.local(a), "tc" | "tr" | "tbl")),
                };
                if let Some(h) = holder {
                    held_by = match doc.local(h) {
                        "tr" => " (table row)",
                        "tc" => " (table cell)",
                        _ => " (table)",
                    };
                    covers = doc
                        .descendants(h)
                        .into_iter()
                        .filter_map(|d| l.model.index_of(d))
                        .collect();
                }
            }
            let local = doc.local(n);
            let move_name = match local {
                "moveFromRangeStart" | "moveToRangeStart" => doc.attr(n, W, "name"),
                "moveFrom" | "moveTo" => {
                    let from = local == "moveFrom";
                    // a paragraph mark sits at the end of its paragraph
                    let at = match shape {
                        Shape::InsMark | Shape::DelMark => para
                            .map(|p| l.model.paras[p].node)
                            .map(|p| {
                                let start = pos.get(&p).copied().unwrap_or(i);
                                owned[start + 1..]
                                    .iter()
                                    .position(|&d| !doc.is_ancestor_or_self(p, d))
                                    .map_or(owned.len() - 1, |k| start + k)
                            })
                            .unwrap_or(i),
                        _ => i,
                    };
                    ranges
                        .iter()
                        .rev()
                        .find(|r| r.1 == from && r.2 <= at && at < r.3)
                        .map(|r| r.0.clone())
                }
                _ => None,
            };
            let at = match (para, covers.first()) {
                (Some(p), _) => l.address(p),
                (None, Some(&p)) => format!("{}{held_by}", l.address(p)),
                (None, None) => l.story.name.clone(),
            };
            out.push(Rev {
                story: si,
                node: n,
                id: doc.attr(n, W, "id").unwrap_or_default(),
                shape,
                kind,
                author: doc.attr(n, W, "author").unwrap_or_default(),
                date: doc.attr(n, W, "date"),
                para,
                covers,
                at,
                move_name: move_name.filter(|m| !m.is_empty()),
            });
        }
    }
    out
}

fn para_of(l: &Loaded, node: NodeId) -> Option<usize> {
    let mut cur = Some(node);
    while let Some(n) = cur {
        if let Some(i) = l.model.index_of(n) {
            return Some(i);
        }
        cur = l.doc.parent(n);
    }
    None
}

/// `b, sz=28, jc=center`: the properties directly in a property element,
/// without the change record itself.
fn props_summary(doc: &XmlDoc, props: NodeId) -> String {
    let parts: Vec<String> = doc
        .elements(props)
        .filter(|&c| !is_revision(doc, c))
        .map(|c| {
            let name = doc.local(c).to_string();
            match doc.attr(c, W, "val").or_else(|| doc.attr(c, W, "w")) {
                Some(v) => format!("{name}={v}"),
                None => name,
            }
        })
        .collect();
    if parts.is_empty() {
        "none".to_string()
    } else {
        clip(&parts.join(", "), 120)
    }
}

/// What leaves the document together with the content under `root`.
pub(crate) fn dependents(doc: &XmlDoc, root: NodeId, own: NodeId) -> Map<String, Value> {
    let mut comments: Vec<String> = vec![];
    let mut footnotes: Vec<String> = vec![];
    let mut endnotes: Vec<String> = vec![];
    let mut nested: Vec<String> = vec![];
    let mut objects = 0usize;
    for n in doc.descendants(root) {
        if doc.ns(n) != W {
            continue;
        }
        let id = || doc.attr(n, W, "id").unwrap_or_default();
        match doc.local(n) {
            "commentReference" => comments.push(id()),
            "footnoteReference" => footnotes.push(id()),
            "endnoteReference" => endnotes.push(id()),
            "drawing" | "pict" | "object" => objects += 1,
            _ if n != own && is_revision(doc, n) && !doc.local(n).ends_with("RangeStart") => {
                let i = id();
                if !nested.contains(&i) && Some(i.as_str()) != doc.attr(own, W, "id").as_deref() {
                    nested.push(i);
                }
            }
            _ => {}
        }
    }
    let mut m = Map::new();
    for (key, list) in [
        ("comments", comments),
        ("footnotes", footnotes),
        ("endnotes", endnotes),
        ("revisions", nested),
    ] {
        if !list.is_empty() {
            m.insert(key.into(), json!(list));
        }
    }
    if objects > 0 {
        m.insert("objects".into(), json!(objects));
    }
    m
}

fn revisions(ctx: &ReadCtx) -> Result<Vec<Value>> {
    let mut out = vec![];
    for rev in inventory(ctx) {
        if rev.is_marker() {
            continue;
        }
        let l = &ctx.stories[rev.story];
        let doc = &*l.doc;
        let n = rev.node;
        let mut m = Map::new();
        m.insert("id".into(), json!(rev.id));
        m.insert("kind".into(), json!(rev.kind));
        m.insert("author".into(), json!(rev.author));
        if let Some(d) = &rev.date {
            m.insert("date".into(), json!(d));
        }
        m.insert("at".into(), json!(rev.at));
        let root = content_root(doc, &rev);
        let text = root.map(|r| text_of(doc, r)).unwrap_or_default();
        if !text.is_empty() {
            m.insert("text".into(), json!(clip(&text, 100)));
        }
        if rev.shape == Shape::Props {
            if let (Some(old), Some(holder)) = (doc.elements(n).next(), doc.parent(n)) {
                m.insert("was".into(), json!(props_summary(doc, old)));
                m.insert("now".into(), json!(props_summary(doc, holder)));
            }
        }
        if let Some(name) = &rev.move_name {
            m.insert("move".into(), json!(name));
        }
        // the pending revision this one is nested in
        let outer = doc.ancestors(n).into_iter().find(|&a| {
            is_revision(doc, a)
                && matches!(classify(doc, a).0, Shape::InsContent | Shape::DelContent)
        });
        if let Some(o) = outer {
            m.insert(
                "inside".into(),
                json!(doc.attr(o, W, "id").unwrap_or_default()),
            );
        }
        if let Some(r) = root {
            let mut deps = dependents(doc, r, n);
            if !deps.is_empty() {
                let when = match rev.shape {
                    Shape::InsContent | Shape::InsRow | Shape::InsCell => "rejected",
                    _ => "accepted",
                };
                deps.insert("removed_when".into(), json!(when));
                m.insert("depends".into(), Value::Object(deps));
            }
        }
        out.push(Value::Object(m));
    }
    Ok(out)
}

fn summary(items: &[Value]) -> Value {
    let mut by_author: BTreeMap<String, BTreeMap<String, usize>> = BTreeMap::new();
    for i in items {
        *by_author
            .entry(i["author"].as_str().unwrap_or_default().to_string())
            .or_default()
            .entry(i["kind"].as_str().unwrap_or_default().to_string())
            .or_default() += 1;
    }
    json!({"count": items.len(), "by_author": by_author})
}

/// One line per id that several revision elements share. The line names
/// only the id, so it reads the same before and after an edit that moves
/// the paragraphs around it (verify compares lines to tell old from new).
fn revision_ids(ctx: &ReadCtx) -> Vec<String> {
    let mut seen: BTreeMap<String, usize> = BTreeMap::new();
    for l in &ctx.stories {
        let doc = &*l.doc;
        for n in ctx.owned(l) {
            if is_revision(doc, n) {
                if let Some(id) = doc.attr(n, W, "id") {
                    *seen.entry(id).or_default() += 1;
                }
            }
        }
    }
    seen.into_iter()
        .filter(|(_, uses)| *uses > 1)
        .map(|(id, _)| format!("revision id {id}"))
        .collect()
}
