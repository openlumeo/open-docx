//! Review surfaces: the `comments`, `notes`, `fields` and `bookmarks`
//! listings, the facts the review ops share with them ([`comment_set`],
//! [`bookmark_facts`], [`field_id`]), and the checks on comment anchors and
//! threads, note references and field boundaries.

use super::{CheckSpec, ReadCtx, ReadTarget};
use crate::anchor::{clip, Loaded};
use crate::model::{story_paragraphs, Field, ItemKind, Mark, StoryModel, View};
use crate::names::{W, W14, W15, W16CEX, W16CID};
use crate::story::StoryKind;
use crate::DocxEngine;
use lumeo_core::xmltree::{NodeId, XmlDoc};
use lumeo_core::Result;
use serde_json::{json, Map, Value};
use std::collections::{BTreeMap, BTreeSet};

pub(super) const TARGETS: &[ReadTarget] = &[
    ReadTarget {
        name: "comments",
        about:
            "comments with author, text, the text they are anchored to, replies and resolved state",
        list: comments,
        summary: Some(comments_summary),
    },
    ReadTarget {
        name: "notes",
        about: "footnotes and endnotes with the place that refers to them",
        list: notes,
        summary: Some(notes_summary),
    },
    ReadTarget {
        name: "fields",
        about: "fields with id, instruction, stored result and whether they are marked to update",
        list: fields,
        summary: Some(fields_summary),
    },
    ReadTarget {
        name: "bookmarks",
        about: "bookmarks with the text they cover and how many fields and links point at them",
        list: bookmarks,
        summary: Some(bookmarks_summary),
    },
];

pub(super) const CHECKS: &[CheckSpec] = &[
    CheckSpec {
        name: "docx.comments",
        ok: "every comment has its reference and every comment range its end and its comment",
        failed: "comment anchors are broken",
        run: comment_ranges,
    },
    CheckSpec {
        name: "docx.comment_threads",
        ok: "reply links, resolved states and comment ids point at comments that exist",
        failed: "comment thread records are stale",
        run: comment_threads,
    },
    CheckSpec {
        name: "docx.notes",
        ok: "every footnote and endnote reference has its note, and every note a reference",
        failed: "notes and their references do not match",
        run: note_refs,
    },
    CheckSpec {
        name: "docx.fields",
        ok: "field begin, separator and end marks are balanced",
        failed: "field marks are unbalanced",
        run: field_marks,
    },
];

// ---------------------------------------------------------------- comment facts

/// One comment as the comments part and its thread records describe it.
#[derive(Debug, Clone)]
pub(crate) struct CommentFacts {
    pub id: String,
    /// The `w:comment` element in the comments part.
    pub node: NodeId,
    pub author: String,
    pub initials: Option<String>,
    pub date: Option<String>,
    /// The comment's paragraphs with their `w14:paraId`.
    pub paras: Vec<(NodeId, Option<String>)>,
    /// Paragraph texts joined by line breaks.
    pub text: String,
    /// Id of the comment this one answers.
    pub parent: Option<String>,
    /// The comment's own thread record says done.
    pub done: bool,
    /// It has a record in the commentsExtended part.
    pub has_record: bool,
}

impl CommentFacts {
    /// The `w14:paraId` thread records use for this comment: that of its
    /// last paragraph.
    pub fn key(&self) -> Option<&str> {
        self.paras.last().and_then(|p| p.1.as_deref())
    }
}

/// Every comment of the document with the parts that describe them.
#[derive(Debug, Clone, Default)]
pub(crate) struct CommentSet {
    pub part: Option<String>,
    pub extended: Option<String>,
    pub ids: Option<String>,
    pub extensible: Option<String>,
    pub people: Option<String>,
    pub list: Vec<CommentFacts>,
}

impl CommentSet {
    pub fn get(&self, id: &str) -> Option<&CommentFacts> {
        self.list.iter().find(|c| c.id == id)
    }

    /// The comment that starts the thread `id` belongs to.
    pub fn root_of(&self, id: &str) -> Option<&CommentFacts> {
        let mut cur = self.get(id)?;
        for _ in 0..self.list.len() {
            match cur.parent.as_deref().and_then(|p| self.get(p)) {
                Some(p) => cur = p,
                None => break,
            }
        }
        Some(cur)
    }

    /// The comments that answer `root` (directly or through another reply),
    /// in the order of the comments part.
    pub fn replies(&self, root: &str) -> Vec<&CommentFacts> {
        self.list
            .iter()
            .filter(|c| c.id != root && self.root_of(&c.id).is_some_and(|r| r.id == root))
            .collect()
    }

    /// A thread is resolved when its first comment is marked done.
    pub fn resolved(&self, id: &str) -> bool {
        self.root_of(id).is_some_and(|r| r.done)
    }
}

pub(crate) fn comment_set(engine: &DocxEngine) -> Result<CommentSet> {
    let mut set = CommentSet {
        part: engine.main_related("comments"),
        extended: engine.main_related("commentsExtended"),
        ids: engine.main_related("commentsIds"),
        extensible: engine.main_related("commentsExtensible"),
        people: engine.main_related("people"),
        list: vec![],
    };
    let Some(part) = &set.part else {
        return Ok(set);
    };
    let doc = engine.doc(part)?;
    for node in doc.elements(doc.root()) {
        if !doc.is(node, W, "comment") {
            continue;
        }
        let Some(id) = doc.attr(node, W, "id") else {
            continue;
        };
        let model = StoryModel::build(&doc, node);
        let text: Vec<String> = model.paras.iter().map(|p| p.text(View::Current)).collect();
        set.list.push(CommentFacts {
            id,
            node,
            author: doc.attr(node, W, "author").unwrap_or_default(),
            initials: doc.attr(node, W, "initials"),
            date: doc.attr(node, W, "date"),
            paras: story_paragraphs(&doc, node)
                .into_iter()
                .map(|p| (p, doc.attr(p, W14, "paraId")))
                .collect(),
            text: text.join("\n"),
            parent: None,
            done: false,
            has_record: false,
        });
    }
    let Some(ext) = &set.extended else {
        return Ok(set);
    };
    // records are keyed by the paraId of a comment's last paragraph; any
    // paragraph of the comment is accepted when reading
    let mut owner: BTreeMap<String, usize> = BTreeMap::new();
    for (i, c) in set.list.iter().enumerate() {
        for (_, pid) in &c.paras {
            if let Some(pid) = pid {
                owner.entry(pid.to_uppercase()).or_insert(i);
            }
        }
    }
    let doc = engine.doc(ext)?;
    for n in doc.elements(doc.root()) {
        let Some(&i) = doc
            .attr(n, W15, "paraId")
            .and_then(|p| owner.get(&p.to_uppercase()))
        else {
            continue;
        };
        let parent = doc
            .attr(n, W15, "paraIdParent")
            .and_then(|p| owner.get(&p.to_uppercase()).copied())
            .filter(|&p| p != i)
            .map(|p| set.list[p].id.clone());
        let c = &mut set.list[i];
        c.has_record = true;
        c.done = matches!(doc.attr(n, W15, "done").as_deref(), Some("1" | "true"));
        c.parent = parent;
    }
    Ok(set)
}

// ---------------------------------------------------------------- bookmark facts

#[derive(Debug, Clone)]
pub(crate) struct BookmarkFacts {
    pub name: String,
    /// Index of the story in the list that was searched.
    pub story: usize,
    /// Paragraph the bookmark starts in (`None`: between paragraphs).
    pub para: Option<usize>,
    /// The text it covers (current view; paragraphs joined by line breaks).
    pub text: String,
}

/// Every bookmark of the given stories, in document order.
pub(crate) fn bookmark_facts(stories: &[Loaded]) -> Vec<BookmarkFacts> {
    let mut out: Vec<BookmarkFacts> = vec![];
    for (si, l) in stories.iter().enumerate() {
        let doc = &*l.doc;
        let first = out.len();
        // (index in `out`, id) of the bookmarks that are open
        let mut open: Vec<(usize, String)> = vec![];
        for (pi, pm) in l.model.paras.iter().enumerate() {
            // a bookmark that runs on into this paragraph
            for &(i, _) in &open {
                out[i].text.push('\n');
            }
            for it in &pm.items {
                match it.kind {
                    ItemKind::Mark(Mark::BookmarkStart) => {
                        let id = doc.attr(it.node, W, "id").unwrap_or_default();
                        open.push((out.len(), id));
                        out.push(BookmarkFacts {
                            name: doc.attr(it.node, W, "name").unwrap_or_default(),
                            story: si,
                            para: Some(pi),
                            text: String::new(),
                        });
                    }
                    ItemKind::Mark(Mark::BookmarkEnd) => {
                        let id = doc.attr(it.node, W, "id").unwrap_or_default();
                        open.retain(|o| o.1 != id);
                    }
                    _ if it.visible(View::Current) => {
                        for &(i, _) in &open {
                            out[i].text.push_str(&it.text);
                        }
                    }
                    _ => {}
                }
            }
        }
        for b in &mut out[first..] {
            let trimmed = b.text.trim_end_matches('\n').len();
            b.text.truncate(trimmed);
        }
        // bookmarks that start between paragraphs
        for n in crate::story::live_descendants(doc, l.story.root) {
            if doc.is(n, W, "bookmarkStart") && doc.ancestor(n, W, "p").is_none() {
                out.push(BookmarkFacts {
                    name: doc.attr(n, W, "name").unwrap_or_default(),
                    story: si,
                    para: None,
                    text: String::new(),
                });
            }
        }
    }
    out
}

// ---------------------------------------------------------------- field facts

/// `f3` for the third field of the body, `footer1/f1` elsewhere.
pub(crate) fn field_id(l: &Loaded, index: usize) -> String {
    if l.story.kind == StoryKind::Body {
        format!("f{}", index + 1)
    } else {
        format!("{}/f{}", l.story.name, index + 1)
    }
}

/// The bookmark a REF, PAGEREF or NOTEREF field points at.
pub(crate) fn field_target(f: &Field) -> Option<String> {
    if !matches!(f.kind().as_str(), "REF" | "PAGEREF" | "NOTEREF") {
        return None;
    }
    f.instr
        .split_whitespace()
        .nth(1)
        .filter(|t| !t.starts_with('\\'))
        .map(|t| t.trim_matches('"').to_string())
}

/// True when the field is marked to be updated the next time Word opens
/// the document (`w:dirty`).
pub(crate) fn field_dirty(doc: &XmlDoc, f: &Field) -> bool {
    let on = |n: Option<NodeId>| {
        n.and_then(|n| doc.attr(n, W, "dirty"))
            .is_some_and(|v| matches!(v.as_str(), "1" | "true" | "on"))
    };
    on(f.begin) || on(f.simple)
}

// ---------------------------------------------------------------- listings

/// For each comment id: where its range starts and the text it covers.
fn anchors(ctx: &ReadCtx) -> BTreeMap<String, (String, String)> {
    let mut out: BTreeMap<String, (String, String)> = BTreeMap::new();
    for l in &ctx.stories {
        if l.story.kind == StoryKind::Comment {
            continue;
        }
        let mut open: Vec<String> = vec![];
        for (pi, pm) in l.model.paras.iter().enumerate() {
            for it in &pm.items {
                let id = || l.doc.attr(it.node, W, "id").unwrap_or_default();
                match it.kind {
                    ItemKind::Mark(Mark::CommentStart) => {
                        out.entry(id())
                            .or_insert_with(|| (l.address(pi), String::new()));
                        open.push(id());
                    }
                    ItemKind::Mark(Mark::CommentEnd) => open.retain(|o| o != &id()),
                    ItemKind::Mark(Mark::CommentRef) => {
                        out.entry(id())
                            .or_insert_with(|| (l.address(pi), String::new()));
                    }
                    _ if it.visible(View::Current) => {
                        for o in &open {
                            if let Some(a) = out.get_mut(o) {
                                a.1.push_str(&it.text);
                            }
                        }
                    }
                    _ => {}
                }
            }
        }
    }
    out
}

fn comments(ctx: &ReadCtx) -> Result<Vec<Value>> {
    let anchors = anchors(ctx);
    let set = comment_set(ctx.engine)?;
    let mut out = vec![];
    for c in &set.list {
        let mut m = Map::new();
        m.insert("id".into(), json!(c.id));
        m.insert("author".into(), json!(c.author));
        if let Some(i) = &c.initials {
            m.insert("initials".into(), json!(i));
        }
        if let Some(d) = &c.date {
            m.insert("date".into(), json!(d));
        }
        m.insert("text".into(), json!(clip(&c.text, 300)));
        match (&c.parent, anchors.get(&c.id)) {
            (Some(p), _) => {
                m.insert("reply_to".into(), json!(p));
            }
            (None, Some((at, covered))) => {
                m.insert("at".into(), json!(at));
                m.insert("anchor".into(), json!(clip(covered, 100)));
            }
            (None, None) => {
                m.insert("at".into(), Value::Null);
            }
        }
        if c.parent.is_none() {
            let replies: Vec<&str> = set.replies(&c.id).iter().map(|r| r.id.as_str()).collect();
            if !replies.is_empty() {
                m.insert("replies".into(), json!(replies));
            }
        }
        // a reply is resolved with its thread
        if set.resolved(&c.id) || c.done {
            m.insert("resolved".into(), json!(true));
        }
        out.push(Value::Object(m));
    }
    Ok(out)
}

fn comments_summary(items: &[Value]) -> Value {
    let threads = items.iter().filter(|i| i.get("reply_to").is_none()).count();
    let resolved = items
        .iter()
        .filter(|i| i.get("reply_to").is_none() && i["resolved"] == true)
        .count();
    let authors: BTreeSet<&str> = items.iter().filter_map(|i| i["author"].as_str()).collect();
    json!({
        "count": items.len(),
        "threads": threads,
        "resolved_threads": resolved,
        "authors": authors,
        "items": items.iter().map(|i| {
            let mut v = json!({"id": i["id"], "author": i["author"], "text": clip(i["text"].as_str().unwrap_or_default(), 60)});
            for k in ["at", "reply_to", "resolved"] {
                if let Some(x) = i.get(k).filter(|x| !x.is_null()) {
                    v[k] = x.clone();
                }
            }
            v
        }).collect::<Vec<_>>(),
    })
}

fn notes(ctx: &ReadCtx) -> Result<Vec<Value>> {
    let mut refs: BTreeMap<String, String> = BTreeMap::new();
    for l in &ctx.stories {
        for (pi, pm) in l.model.paras.iter().enumerate() {
            for it in &pm.items {
                let kind = match it.kind {
                    ItemKind::Mark(Mark::FootnoteRef) => "footnote",
                    ItemKind::Mark(Mark::EndnoteRef) => "endnote",
                    _ => continue,
                };
                let id = l.doc.attr(it.node, W, "id").unwrap_or_default();
                refs.entry(format!("{kind}:{id}"))
                    .or_insert_with(|| l.address(pi));
            }
        }
    }
    Ok(ctx
        .stories
        .iter()
        .filter(|l| matches!(l.story.kind, StoryKind::Footnote | StoryKind::Endnote))
        .map(|l| {
            let text: Vec<String> = l
                .model
                .paras
                .iter()
                .map(|p| p.text(View::Current))
                .collect();
            json!({
                "story": l.story.name,
                "kind": l.story.kind.as_str(),
                "text": clip(text.join("\n").trim(), 200),
                "referenced_at": refs.get(&l.story.name),
            })
        })
        .collect())
}

fn notes_summary(items: &[Value]) -> Value {
    let count = |kind: &str| {
        items
            .iter()
            .filter(|i| i["story"].as_str().is_some_and(|s| s.starts_with(kind)))
            .count()
    };
    json!({"footnotes": count("footnote"), "endnotes": count("endnote")})
}

fn fields(ctx: &ReadCtx) -> Result<Vec<Value>> {
    let known: BTreeSet<String> = bookmark_facts(&ctx.stories)
        .into_iter()
        .map(|b| b.name.to_lowercase())
        .collect();
    let mut out = vec![];
    for l in &ctx.stories {
        for (i, f) in l.model.fields.iter().enumerate() {
            let mut v = json!({
                "id": field_id(l, i),
                "at": l.address(f.para),
                "kind": f.kind(),
                "instr": clip(f.instr.trim(), 120),
                "result": clip(&f.result, 80),
            });
            if field_dirty(&l.doc, f) {
                v["dirty"] = json!(true);
            }
            if let Some(t) = field_target(f).filter(|t| !known.contains(&t.to_lowercase())) {
                v["broken"] = json!(format!("no bookmark named {t}"));
            }
            out.push(v);
        }
    }
    Ok(out)
}

fn fields_summary(items: &[Value]) -> Value {
    let mut kinds: BTreeMap<String, usize> = BTreeMap::new();
    for i in items {
        *kinds
            .entry(i["kind"].as_str().unwrap_or_default().to_string())
            .or_default() += 1;
    }
    let mut v = json!({"count": items.len(), "kinds": kinds});
    let broken = items.iter().filter(|i| i.get("broken").is_some()).count();
    if broken > 0 {
        v["broken_targets"] = json!(broken);
    }
    v
}

fn bookmarks(ctx: &ReadCtx) -> Result<Vec<Value>> {
    // who points at each bookmark
    let mut users: BTreeMap<String, usize> = BTreeMap::new();
    for l in &ctx.stories {
        for f in &l.model.fields {
            if let Some(t) = field_target(f) {
                *users.entry(t.to_lowercase()).or_default() += 1;
            }
        }
        for n in ctx.owned(l) {
            if l.doc.is(n, W, "hyperlink") {
                if let Some(a) = l.doc.attr(n, W, "anchor") {
                    *users.entry(a.to_lowercase()).or_default() += 1;
                }
            }
        }
    }
    Ok(bookmark_facts(&ctx.stories)
        .into_iter()
        .map(|b| {
            let l = &ctx.stories[b.story];
            let mut v = json!({
                "name": b.name,
                "at": b.para.map_or_else(|| l.story.name.clone(), |p| l.address(p)),
                "text": clip(&b.text, 100),
            });
            if let Some(n) = users.get(&b.name.to_lowercase()) {
                v["referenced_by"] = json!(n);
            }
            if b.name.starts_with('_') {
                v["hidden"] = json!(true);
            }
            v
        })
        .collect())
}

fn bookmarks_summary(items: &[Value]) -> Value {
    let names: Vec<&str> = items
        .iter()
        .filter(|i| i.get("hidden").is_none())
        .filter_map(|i| i["name"].as_str())
        .collect();
    json!({"count": items.len(), "items": names})
}

// ---------------------------------------------------------------- checks

fn comment_ranges(ctx: &ReadCtx) -> Vec<String> {
    let known: BTreeSet<String> = ctx
        .stories
        .iter()
        .filter(|l| l.story.kind == StoryKind::Comment)
        .map(|l| l.story.name.trim_start_matches("comment:").to_string())
        .collect();
    let mut out = vec![];
    let mut ids: BTreeMap<String, usize> = BTreeMap::new();
    for l in ctx
        .stories
        .iter()
        .filter(|l| l.story.kind == StoryKind::Comment)
    {
        *ids.entry(l.story.name.clone()).or_default() += 1;
    }
    for (name, n) in ids {
        if n > 1 {
            out.push(format!("{n} comments share the id of {name}"));
        }
    }
    let mut referenced: BTreeSet<String> = BTreeSet::new();
    for l in ctx
        .stories
        .iter()
        .filter(|l| l.story.kind != StoryKind::Comment)
    {
        // id -> (starts, ends, references)
        let mut seen: BTreeMap<String, [usize; 3]> = BTreeMap::new();
        for pm in &l.model.paras {
            for it in &pm.items {
                let slot = match it.kind {
                    ItemKind::Mark(Mark::CommentStart) => 0,
                    ItemKind::Mark(Mark::CommentEnd) => 1,
                    ItemKind::Mark(Mark::CommentRef) => 2,
                    _ => continue,
                };
                seen.entry(l.doc.attr(it.node, W, "id").unwrap_or_default())
                    .or_default()[slot] += 1;
            }
        }
        for (id, [s, e, r]) in seen {
            let name = &l.story.name;
            if s != e {
                out.push(format!(
                    "{name}: comment {id} has {s} range start(s) and {e} range end(s)"
                ));
            }
            if s > 0 && r == 0 {
                out.push(format!(
                    "{name}: comment {id} has a range but no reference mark"
                ));
            }
            if !known.contains(&id) {
                out.push(format!(
                    "{name}: comment {id} is referenced but is not in the comments part"
                ));
            }
            if r > 0 {
                referenced.insert(id);
            }
        }
    }
    for id in known.difference(&referenced) {
        out.push(format!(
            "comment {id} is in the comments part but nothing in the document refers to it"
        ));
    }
    out
}

fn comment_threads(ctx: &ReadCtx) -> Vec<String> {
    let Ok(set) = comment_set(ctx.engine) else {
        return vec![];
    };
    let mut out = vec![];
    let para_ids: BTreeSet<String> = set
        .list
        .iter()
        .flat_map(|c| c.paras.iter().filter_map(|p| p.1.clone()))
        .map(|p| p.to_uppercase())
        .collect();
    // records are keyed by the paraId of a comment's LAST paragraph
    let last_ids: BTreeSet<String> = set
        .list
        .iter()
        .filter_map(|c| c.key())
        .map(|p| p.to_uppercase())
        .collect();
    let mut rows: BTreeMap<String, usize> = BTreeMap::new();
    if let Some(doc) = set.extended.as_ref().and_then(|p| ctx.engine.doc(p).ok()) {
        for n in doc.elements(doc.root()) {
            let Some(pid) = doc.attr(n, W15, "paraId").map(|p| p.to_uppercase()) else {
                continue;
            };
            if !para_ids.contains(&pid) {
                out.push(format!(
                    "thread record {pid} belongs to no comment (commentsExtended)"
                ));
            } else if !last_ids.contains(&pid) {
                out.push(format!(
                    "thread record {pid} is keyed to a paragraph that is not the last of its comment (commentsExtended)"
                ));
            }
            *rows.entry(pid.clone()).or_default() += 1;
            if let Some(parent) = doc.attr(n, W15, "paraIdParent").map(|p| p.to_uppercase()) {
                if !para_ids.contains(&parent) {
                    out.push(format!(
                        "thread record {pid} answers {parent}, which is no comment (commentsExtended)"
                    ));
                } else if !last_ids.contains(&parent) {
                    out.push(format!(
                        "thread record {pid} answers {parent}, a paragraph that is not the last of its comment (commentsExtended)"
                    ));
                }
            }
        }
    }
    for (pid, n) in rows {
        if n > 1 {
            out.push(format!("{n} thread records share {pid} (commentsExtended)"));
        }
    }
    let mut durable: BTreeMap<String, usize> = BTreeMap::new();
    if let Some(doc) = set.ids.as_ref().and_then(|p| ctx.engine.doc(p).ok()) {
        for n in doc.elements(doc.root()) {
            if let Some(pid) = doc.attr(n, W16CID, "paraId").map(|p| p.to_uppercase()) {
                if !para_ids.contains(&pid) {
                    out.push(format!(
                        "comment id record {pid} belongs to no comment (commentsIds)"
                    ));
                } else if !last_ids.contains(&pid) {
                    out.push(format!(
                        "comment id record {pid} is keyed to a paragraph that is not the last of its comment (commentsIds)"
                    ));
                }
            }
            if let Some(d) = doc.attr(n, W16CID, "durableId") {
                *durable.entry(d.to_uppercase()).or_default() += 1;
            }
        }
        if let Some(ext) = set.extensible.as_ref().and_then(|p| ctx.engine.doc(p).ok()) {
            for n in ext.elements(ext.root()) {
                if let Some(d) = ext.attr(n, W16CEX, "durableId").map(|d| d.to_uppercase()) {
                    if !durable.contains_key(&d) {
                        out.push(format!(
                            "durable id {d} belongs to no comment (commentsExtensible)"
                        ));
                    }
                }
            }
        }
    }
    for (d, n) in durable {
        if n > 1 {
            out.push(format!(
                "{n} comments share the durable id {d} (commentsIds)"
            ));
        }
    }
    let mut seen: BTreeMap<String, usize> = BTreeMap::new();
    for c in &set.list {
        for (_, pid) in &c.paras {
            if let Some(pid) = pid {
                *seen.entry(pid.to_uppercase()).or_default() += 1;
            }
        }
    }
    for (pid, n) in seen {
        if n > 1 {
            out.push(format!(
                "{n} comment paragraphs share the paragraph id {pid}"
            ));
        }
    }
    out
}

fn note_refs(ctx: &ReadCtx) -> Vec<String> {
    let mut ids: BTreeMap<&str, BTreeSet<String>> = BTreeMap::new();
    // notes that hold text (separators are never referenced)
    let mut normal: BTreeMap<&str, BTreeSet<String>> = BTreeMap::new();
    let mut out = vec![];
    for (kind, rel) in [("footnote", "footnotes"), ("endnote", "endnotes")] {
        let set = ids.entry(kind).or_default();
        let texts = normal.entry(kind).or_default();
        if let Some(doc) = ctx
            .engine
            .main_related(rel)
            .and_then(|p| ctx.engine.doc(&p).ok())
        {
            for n in doc.elements(doc.root()) {
                if let Some(id) = doc.attr(n, W, "id") {
                    if !set.insert(id.clone()) {
                        out.push(format!("several {kind}s share the id {id}"));
                    }
                    if !matches!(doc.attr(n, W, "type").as_deref(), Some(t) if t != "normal") {
                        texts.insert(id);
                    }
                }
            }
        }
    }
    let mut used: BTreeMap<&str, BTreeSet<String>> = BTreeMap::new();
    for l in &ctx.stories {
        for pm in &l.model.paras {
            for it in &pm.items {
                let kind = match it.kind {
                    ItemKind::Mark(Mark::FootnoteRef) => "footnote",
                    ItemKind::Mark(Mark::EndnoteRef) => "endnote",
                    _ => continue,
                };
                let id = l.doc.attr(it.node, W, "id").unwrap_or_default();
                // named by story and id, not by paragraph: a line must read
                // the same after paragraphs before it were added or removed,
                // or a problem the document came with would look new
                let line = format!("{}: {kind} reference {id} has no {kind}", l.story.name);
                if !ids[kind].contains(&id) && !out.contains(&line) {
                    out.push(line);
                }
                used.entry(kind).or_default().insert(id);
            }
        }
    }
    for (kind, set) in normal {
        let used = used.get(kind);
        for id in set {
            if !used.is_some_and(|u| u.contains(&id)) {
                out.push(format!(
                    "{kind}:{id} is in the {kind}s part but nothing in the document refers to it"
                ));
            }
        }
    }
    out
}

fn field_marks(ctx: &ReadCtx) -> Vec<String> {
    ctx.stories
        .iter()
        .flat_map(|l| {
            l.model
                .field_errors
                .iter()
                .map(move |e| format!("{}/{e}", l.story.name))
        })
        .collect()
}
