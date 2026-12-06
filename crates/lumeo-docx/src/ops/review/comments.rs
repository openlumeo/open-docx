//! Comments: add, reply, resolve and reopen, edit, delete.
//!
//! A comment lives in up to five parts, and every op here keeps them in
//! step:
//! - `comments.xml`: the text (`w:comment`), author, initials, date;
//! - the story: `w:commentRangeStart` / `w:commentRangeEnd` around the
//!   commented text and a run with `w:commentReference`. A reply has its own
//!   three marks, around the same text as the comment it answers;
//! - `commentsExtended.xml`: one `w15:commentEx` per comment, keyed by the
//!   `w14:paraId` of the comment's last paragraph, with `w15:paraIdParent`
//!   (the thread) and `w15:done` (resolved). It is created when a reply or
//!   a resolved state has to be recorded; a document that has it gets a
//!   record for every new comment;
//! - `commentsIds.xml` and `commentsExtensible.xml` (when the document has
//!   them): a durable id per comment;
//! - `people.xml` (when the document has it): the authors.
//!
//! A new comment is written like the comments the document already has
//! (their paragraph and reference formatting); in a document without
//! comments the built-in comment styles are used, and added when missing.

use super::parts::{
    after_ppr, child, child_val, drop_empty_run, el, ensure_ns, flag, hex_id, mark_run,
    required_text, text_field, who, Who, CT_BASE, REL_BASE, URI_W, URI_W14, URI_W15, XML_HEAD,
};
use super::place::{marker_after, marker_before, Cursor};
use crate::anchor::{clip, Anchor};
use crate::edit::{dominant_run, new_run, replace_range};
use crate::model::{StoryModel, View};
use crate::names::{W, W14, W15, W16CEX, W16CID};
use crate::normalize::{fold, same_folded};
use crate::ops::OpCtx;
use crate::read::review::{comment_set, CommentFacts, CommentSet};
use crate::story::{live_descendants, StoryKind};
use crate::{invalid, refuse, unsupported, DocxEngine};
use lumeo_core::xmltree::{NodeId, XmlDoc};
use lumeo_core::{FixOption, RefusalKind, Result};
use serde_json::{json, Value};
use std::collections::BTreeSet;

const REL_EXTENDED: &str =
    "http://schemas.microsoft.com/office/2011/relationships/commentsExtended";
const URI_MC: &str = super::parts::URI_MC;

const STYLE_TEXT: &str = r#"<w:style w:type="paragraph" w:styleId="CommentText"><w:name w:val="annotation text"/><w:basedOn w:val="{base}"/><w:uiPriority w:val="99"/><w:unhideWhenUsed/><w:pPr><w:spacing w:line="240" w:lineRule="auto"/></w:pPr><w:rPr><w:sz w:val="20"/><w:szCs w:val="20"/></w:rPr></w:style>"#;
const STYLE_REFERENCE: &str = r#"<w:style w:type="character" w:styleId="CommentReference"><w:name w:val="annotation reference"/><w:uiPriority w:val="99"/><w:semiHidden/><w:unhideWhenUsed/><w:rPr><w:sz w:val="16"/><w:szCs w:val="16"/></w:rPr></w:style>"#;

// ---------------------------------------------------------------- naming a comment

fn list_option() -> FixOption {
    FixOption::call(
        "List the comments",
        json!({"tool": "read", "target": "comments"}),
    )
}

fn id_value(id: &str) -> Value {
    id.parse::<i64>().map_or_else(|_| json!(id), |n| json!(n))
}

fn describe(c: &CommentFacts) -> String {
    format!("comment {} by {}: {}", c.id, c.author, clip(&c.text, 60))
}

/// The comment an op names in `field`: its id (`3`, `"3"`, `"comment:3"`),
/// or `{"text": words in the comment, "author"?: name}`. One comment must
/// match.
fn pick<'a>(set: &'a CommentSet, op: &Value, field: &str) -> Result<&'a CommentFacts> {
    let none = |why: String| {
        let mut r = refuse(RefusalKind::TargetNotFound, why)
            .at(field.to_string())
            .with_option(list_option());
        for c in set.list.iter().take(8) {
            let mut fixed = op.clone();
            fixed[field] = id_value(&c.id);
            r = r.with_option(FixOption::ops(describe(c), vec![fixed]));
        }
        r
    };
    let by_id = |id: &str| {
        set.get(id).ok_or_else(|| {
            none(format!(
                "there is no comment with id {id}; the document has {} comment(s)",
                set.list.len()
            ))
        })
    };
    let (text, author): (Option<String>, Option<String>) = match &op[field] {
        Value::Number(n) => return by_id(&n.to_string()),
        Value::String(s) => {
            let t = s.trim();
            let t = t.strip_prefix("comment:").unwrap_or(t);
            if !t.is_empty() && t.trim_start_matches('-').bytes().all(|b| b.is_ascii_digit()) {
                return by_id(t);
            }
            (Some(s.clone()), None)
        }
        Value::Object(m) => {
            if let Some(k) = m
                .keys()
                .find(|k| !matches!(k.as_str(), "id" | "text" | "author"))
            {
                return Err(invalid(format!(
                    "unknown field '{k}' in \"{field}\"; it takes id, or text and author"
                ))
                .at(format!("{field}.{k}")));
            }
            if let Some(id) = m.get("id").filter(|v| !v.is_null()) {
                let id = match id {
                    Value::Number(n) => n.to_string(),
                    Value::String(s) => s.trim().to_string(),
                    other => {
                        return Err(invalid(format!(
                            "{field}.id must be a comment id, got {other}"
                        ))
                        .at(format!("{field}.id")))
                    }
                };
                return by_id(&id);
            }
            let s = |k: &str| m.get(k).and_then(Value::as_str).map(str::to_string);
            (s("text"), s("author"))
        }
        other => {
            return Err(invalid(format!(
                "\"{field}\" names a comment by its id (see read comments) or as {{\"text\": \"words in the comment\", \"author\": \"Name\"}}; got {other}"
            ))
            .at(field.to_string()))
        }
    };
    if text.is_none() && author.is_none() {
        return Err(invalid(format!(
            "\"{field}\" names nothing: give the comment's id, or {{\"text\": \"words in the comment\"}}"
        ))
        .at(field.to_string()));
    }
    let needle = text.as_deref().map(|t| fold(t).text);
    let hits: Vec<&CommentFacts> = set
        .list
        .iter()
        .filter(|c| {
            needle
                .as_ref()
                .is_none_or(|n| fold(&c.text).text.contains(n.as_str()))
                && author.as_ref().is_none_or(|a| same_folded(a, &c.author))
        })
        .collect();
    match hits.as_slice() {
        [one] => Ok(one),
        [] => Err(none(format!(
            "no comment{}{}; the document has {} comment(s)",
            text.as_ref()
                .map(|t| format!(" contains '{}'", clip(t, 60)))
                .unwrap_or_default(),
            author
                .as_ref()
                .map(|a| format!(" by {a}"))
                .unwrap_or_default(),
            set.list.len()
        ))),
        many => {
            let mut r = refuse(
                RefusalKind::AmbiguousTarget,
                format!(
                    "{} comments match; name the one you mean by its id",
                    many.len()
                ),
            )
            .at(field.to_string());
            for c in many.iter().take(10) {
                let mut fixed = op.clone();
                fixed[field] = id_value(&c.id);
                r = r.with_option(FixOption::ops(describe(c), vec![fixed]));
            }
            Err(r)
        }
    }
}

// ---------------------------------------------------------------- ids

impl DocxEngine {
    /// `n` unused `w14:paraId` values.
    fn fresh_para_ids(&self, n: usize) -> Result<Vec<String>> {
        let mut taken: BTreeSet<u32> = BTreeSet::new();
        for part in self.story_part_names()? {
            let doc = self.doc(&part)?;
            for node in doc.descendants(doc.document()) {
                if let Some(v) = doc
                    .attr(node, W14, "paraId")
                    .and_then(|v| u32::from_str_radix(&v, 16).ok())
                {
                    taken.insert(v);
                }
            }
        }
        let mut out = vec![];
        for _ in 0..n {
            let max = taken.iter().next_back().copied().unwrap_or(0);
            let id = hex_id(max, &|v| taken.contains(&v));
            taken.insert(u32::from_str_radix(&id, 16).expect("hex"));
            out.push(id);
        }
        Ok(out)
    }

    /// An unused durable comment id.
    fn fresh_durable_id(&self, set: &CommentSet) -> Result<String> {
        let mut taken: BTreeSet<u32> = BTreeSet::new();
        for (part, ns) in [(&set.ids, W16CID), (&set.extensible, W16CEX)] {
            let Some(part) = part else { continue };
            let doc = self.doc(part)?;
            for n in doc.elements(doc.root()) {
                if let Some(v) = doc
                    .attr(n, ns, "durableId")
                    .and_then(|v| u32::from_str_radix(&v, 16).ok())
                {
                    taken.insert(v);
                }
            }
        }
        let max = taken.iter().next_back().copied().unwrap_or(0);
        Ok(hex_id(max, &|v| taken.contains(&v)))
    }

    /// Parts whose stories can anchor a comment.
    fn anchor_parts(&self, set: &CommentSet) -> Result<Vec<String>> {
        Ok(self
            .story_part_names()?
            .into_iter()
            .filter(|p| Some(p) != set.part.as_ref())
            .collect())
    }

    /// A comment id above every id in the comments part and every id a
    /// marker in the document uses.
    fn fresh_comment_id(&self, set: &CommentSet) -> Result<String> {
        let mut max: i64 = -1;
        for c in &set.list {
            if let Ok(v) = c.id.parse::<i64>() {
                max = max.max(v);
            }
        }
        let parts = self.anchor_parts(set)?;
        let in_doc = self.max_id(&parts, &|doc, n| {
            (doc.ns(n) == W
                && matches!(
                    doc.local(n),
                    "commentRangeStart" | "commentRangeEnd" | "commentReference"
                ))
            .then(|| doc.attr(n, W, "id")?.parse::<i64>().ok())
            .flatten()
        })?;
        Ok((max.max(in_doc.unwrap_or(-1)) + 1).to_string())
    }
}

// ---------------------------------------------------------------- the comment parts

fn is_id(doc: &XmlDoc, n: NodeId, ns: u8, attr: &str, value: &str) -> bool {
    doc.attr(n, ns, attr)
        .is_some_and(|v| v.eq_ignore_ascii_case(value))
}

fn row(doc: &XmlDoc, ns: u8, attr: &str, value: &str) -> Option<NodeId> {
    doc.elements(doc.root())
        .find(|&n| is_id(doc, n, ns, attr, value))
}

impl DocxEngine {
    /// The comments part, created when the document has none.
    fn ensure_comments_part(&mut self, ctx: &mut OpCtx, set: &mut CommentSet) -> Result<String> {
        if let Some(p) = &set.part {
            return Ok(p.clone());
        }
        let xml = format!(
            "{XML_HEAD}\n<w:comments xmlns:w=\"{URI_W}\" xmlns:mc=\"{URI_MC}\" xmlns:w14=\"{URI_W14}\" mc:Ignorable=\"w14\"></w:comments>"
        );
        let part = self.new_main_part(
            ctx,
            "comments",
            &format!("{REL_BASE}/comments"),
            &format!("{CT_BASE}.comments+xml"),
            xml,
        )?;
        set.part = Some(part.clone());
        Ok(part)
    }

    /// The part that holds threads and resolved states, created when the
    /// document has none.
    fn ensure_extended_part(&mut self, ctx: &mut OpCtx, set: &mut CommentSet) -> Result<String> {
        if let Some(p) = &set.extended {
            return Ok(p.clone());
        }
        let xml = format!("{XML_HEAD}\n<w15:commentsEx xmlns:w15=\"{URI_W15}\"></w15:commentsEx>");
        let part = self.new_main_part(
            ctx,
            "commentsExtended",
            REL_EXTENDED,
            &format!("{CT_BASE}.commentsExtended+xml"),
            xml,
        )?;
        set.extended = Some(part.clone());
        Ok(part)
    }

    /// Give a paragraph of the comments part a `w14:paraId`.
    fn set_para_id(&mut self, part: &str, p: NodeId, id: &str) -> Result<()> {
        let doc = self.doc_mut(part)?;
        let prefix = ensure_ns(doc, W14, "w14", URI_W14, true);
        doc.set_attr_q(p, &format!("{prefix}:paraId"), W14, id);
        Ok(())
    }

    /// The key of a comment's thread record (the `w14:paraId` of its last
    /// paragraph), with the record itself: both are created when missing.
    fn ensure_record(&mut self, ctx: &mut OpCtx, set: &mut CommentSet, id: &str) -> Result<String> {
        let c = set.get(id).expect("the comment was picked from this set");
        let (last, key, has_record) = (
            c.paras.last().map(|p| p.0),
            c.key().map(str::to_string),
            c.has_record,
        );
        let Some(last) = last else {
            return Err(unsupported(format!(
                "comment {id} has no paragraph, so it cannot carry a thread record"
            )));
        };
        let key = match key {
            Some(k) => k,
            None => {
                let k = self.fresh_para_ids(1)?.remove(0);
                let part = set.part.clone().expect("the comment is in the part");
                self.set_para_id(&part, last, &k)?;
                k
            }
        };
        let ext = self.ensure_extended_part(ctx, set)?;
        let doc = self.doc_mut(&ext)?;
        if !has_record || row(doc, W15, "paraId", &key).is_none() {
            let root = doc.root();
            let n = doc.new_element(root, W15, "commentEx", "w15");
            doc.set_attr(n, W15, "paraId", "w15", &key);
            doc.set_attr(n, W15, "done", "w15", "0");
            doc.append(root, n);
        }
        Ok(key)
    }

    /// Write a new comment into the comment parts (not its anchor).
    fn write_comment(
        &mut self,
        ctx: &mut OpCtx,
        set: &mut CommentSet,
        id: &str,
        who: &Who,
        text: &str,
        parent_key: Option<&str>,
    ) -> Result<()> {
        let part = self.ensure_comments_part(ctx, set)?;
        // a new comment is written like the comments the document has;
        // without any, the built-in comment styles carry the formatting
        let pattern = set.list.first().map(|c| c.node);
        let (mut text_style, mut ref_style) = (None, None);
        if pattern.is_none() {
            text_style = self.ensure_style(
                ctx,
                "annotation text",
                "paragraph",
                "CommentText",
                STYLE_TEXT,
            )?;
            ref_style = self.ensure_style(
                ctx,
                "annotation reference",
                "character",
                "CommentReference",
                STYLE_REFERENCE,
            )?;
        }
        let lines: Vec<&str> = text.split('\n').collect();
        // thread records (and the paragraph ids they hang on) are written
        // when there is a thread to record or the document keeps such
        // records already; a plain comment in a document without them
        // stays a plain comment
        let recorded = parent_key.is_some() || set.extended.is_some() || set.ids.is_some();
        let para_ids = if recorded {
            self.fresh_para_ids(lines.len())?
        } else {
            vec![]
        };
        let doc = self.doc_mut(&part)?;
        let root = doc.root();
        let w14 = if recorded {
            ensure_ns(doc, W14, "w14", URI_W14, true)
        } else {
            String::new()
        };
        // (paragraph properties, the run of the comment mark, a text run)
        let like = pattern.and_then(|n| {
            let model = StoryModel::build(doc, n);
            let first = model.paras.first()?;
            let mark = doc
                .descendants(first.node)
                .into_iter()
                .find(|&x| doc.is(x, W, "annotationRef"))
                .and_then(|x| doc.parent(x));
            Some((doc.child(first.node, W, "pPr"), mark, dominant_run(first)))
        });
        let c = el(doc, root, "comment");
        doc.set_attr(c, W, "id", "w", id);
        doc.set_attr(c, W, "author", "w", &who.author);
        if let Some(d) = &who.date {
            doc.set_attr(c, W, "date", "w", d);
        }
        if !who.initials.is_empty() {
            doc.set_attr(c, W, "initials", "w", &who.initials);
        }
        for (i, line) in lines.iter().enumerate() {
            let p = child(doc, c, "p");
            if let Some(id) = para_ids.get(i) {
                doc.set_attr_q(p, &format!("{w14}:paraId"), W14, id);
            }
            let (mark_like, text_like) = match like {
                Some((ppr, mark, text)) => {
                    if let Some(ppr) = ppr {
                        let copy = doc.deep_clone(ppr);
                        doc.append(p, copy);
                    }
                    (mark, text)
                }
                None => {
                    if let Some(style) = &text_style {
                        let ppr = child(doc, p, "pPr");
                        child_val(doc, ppr, "pStyle", style);
                    }
                    (None, None)
                }
            };
            if i == 0 {
                let (run, _) = mark_run(doc, p, mark_like, ref_style.as_deref(), "annotationRef");
                doc.append(p, run);
            }
            let run = new_run(doc, p, text_like, line);
            doc.append(p, run);
        }
        doc.append(root, c);
        if let Some(key) = para_ids.last() {
            self.write_records(ctx, set, key, who, parent_key)?;
        }
        if let Some(people) = set.people.clone() {
            let doc = self.doc_mut(&people)?;
            let root = doc.root();
            if row(doc, W15, "author", &who.author).is_none() {
                let person = doc.new_element(root, W15, "person", "w15");
                doc.set_attr(person, W15, "author", "w15", &who.author);
                let presence = doc.new_element(person, W15, "presenceInfo", "w15");
                doc.set_attr(presence, W15, "providerId", "w15", "None");
                doc.set_attr(presence, W15, "userId", "w15", &who.author);
                doc.append(person, presence);
                doc.append(root, person);
                ctx.side_effect(people, "person", None, Some(json!(who.author)));
            }
        }
        Ok(())
    }

    /// The records of a new comment: its thread record and, in a document
    /// that keeps them, its durable id.
    fn write_records(
        &mut self,
        ctx: &mut OpCtx,
        set: &mut CommentSet,
        key: &str,
        who: &Who,
        parent_key: Option<&str>,
    ) -> Result<()> {
        let ext = self.ensure_extended_part(ctx, set)?;
        let doc = self.doc_mut(&ext)?;
        let root = doc.root();
        let n = doc.new_element(root, W15, "commentEx", "w15");
        doc.set_attr(n, W15, "paraId", "w15", key);
        if let Some(parent) = parent_key {
            doc.set_attr(n, W15, "paraIdParent", "w15", parent);
        }
        doc.set_attr(n, W15, "done", "w15", "0");
        doc.append(root, n);
        if let Some(ids) = set.ids.clone() {
            let durable = self.fresh_durable_id(set)?;
            let doc = self.doc_mut(&ids)?;
            let root = doc.root();
            let n = doc.new_element(root, W16CID, "commentId", "w16cid");
            doc.set_attr(n, W16CID, "paraId", "w16cid", key);
            doc.set_attr(n, W16CID, "durableId", "w16cid", &durable);
            doc.append(root, n);
            if let Some(extensible) = set.extensible.clone() {
                let doc = self.doc_mut(&extensible)?;
                let root = doc.root();
                let n = doc.new_element(root, W16CEX, "commentExtensible", "w16cex");
                doc.set_attr(n, W16CEX, "durableId", "w16cex", &durable);
                if let Some(d) = &who.date {
                    doc.set_attr(n, W16CEX, "dateUtc", "w16cex", d);
                }
                doc.append(root, n);
            }
        }
        Ok(())
    }

    /// Point the thread records of a comment at a new key after its last
    /// paragraph changed.
    fn rekey(&mut self, set: &CommentSet, old: &str, new: &str) -> Result<()> {
        if old.eq_ignore_ascii_case(new) {
            return Ok(());
        }
        if let Some(ext) = &set.extended {
            let doc = self.doc_mut(ext)?;
            for n in doc.elements(doc.root()).collect::<Vec<_>>() {
                for attr in ["paraId", "paraIdParent"] {
                    if is_id(doc, n, W15, attr, old) {
                        doc.set_attr(n, W15, attr, "w15", new);
                    }
                }
            }
        }
        if let Some(ids) = &set.ids {
            let doc = self.doc_mut(ids)?;
            for n in doc.elements(doc.root()).collect::<Vec<_>>() {
                if is_id(doc, n, W16CID, "paraId", old) {
                    doc.set_attr(n, W16CID, "paraId", "w16cid", new);
                }
            }
        }
        Ok(())
    }
}

/// The reference run of a comment: `w:r` with `w:commentReference`.
fn reference_run(
    doc: &mut XmlDoc,
    context: NodeId,
    like: Option<NodeId>,
    style: Option<&str>,
    id: &str,
) -> NodeId {
    let (run, mark) = mark_run(doc, context, like, style, "commentReference");
    doc.set_attr(mark, W, "id", "w", id);
    run
}

fn marker(doc: &mut XmlDoc, context: NodeId, local: &str, id: &str) -> NodeId {
    let n = el(doc, context, local);
    doc.set_attr(n, W, "id", "w", id);
    n
}

fn new_text(op: &Value, key: &str) -> Result<String> {
    Ok(required_text(op, key)?.replace("\r\n", "\n"))
}

// ---------------------------------------------------------------- add_comment

pub(super) fn add_comment(engine: &mut DocxEngine, op: &Value, ctx: &mut OpCtx) -> Result<()> {
    let who = who(op)?;
    let text = new_text(op, "text")?;
    let anchor = Anchor::parse(&op["target"], "target")?;
    // the commented range: (paragraph, offset) of its start and its end;
    // `None` is the edge of the paragraph
    let (loaded, start, end, covered) = if anchor.text.is_some() {
        let (mut search, hit) = engine.resolve_text(&anchor, op, "target")?;
        let loaded = search.stories.swap_remove(hit.story);
        let covered =
            loaded.model.paras[hit.para].text(View::Current)[hit.start..hit.end].to_string();
        (
            loaded,
            (hit.para, Some(hit.start)),
            (hit.para, Some(hit.end)),
            covered,
        )
    } else {
        let mut search = engine.search(&anchor, View::Current, "target")?;
        let with_scope: Vec<usize> = (0..search.stories.len())
            .filter(|&i| !search.scope[i].is_empty())
            .collect();
        let [si] = with_scope.as_slice() else {
            return Err(invalid(
                "\"target\" must name the text to comment on ({\"text\": \"...\"}) or paragraphs of one story (\"p12\", \"p3-p5\")",
            )
            .at("target"));
        };
        let scope = search.scope[*si].clone();
        let loaded = search.stories.swap_remove(*si);
        let (first, last) = (scope[0], *scope.last().expect("non-empty"));
        if scope.len() != last - first + 1 {
            return Err(invalid(
                "\"target\" names paragraphs that are not next to each other; a comment covers one stretch of the document",
            )
            .at("target"));
        }
        let covered: Vec<String> = scope
            .iter()
            .map(|&p| loaded.model.paras[p].text(View::Current))
            .collect();
        (loaded, (first, None), (last, None), covered.join("\n"))
    };
    if matches!(
        loaded.story.kind,
        StoryKind::Header | StoryKind::Footer | StoryKind::Comment
    ) {
        return Err(unsupported(format!(
            "Word does not allow comments in a {}; comment on text of the body instead",
            loaded.story.kind.as_str()
        ))
        .at("target"));
    }
    let mut set = comment_set(engine)?;
    let id = engine.fresh_comment_id(&set)?;
    engine.write_comment(ctx, &mut set, &id, &who, &text, None)?;
    let ref_style = engine.style_id("annotation reference", "character")?;

    let doc = engine.doc_mut(&loaded.story.part)?;
    let place = |doc: &mut XmlDoc, (para, at): (usize, Option<usize>), after: bool| -> Cursor {
        let pm = &loaded.model.paras[para];
        let proj = pm.project(View::Current);
        match at {
            Some(at) if after && at > 0 => marker_after(doc, pm, &proj, at),
            Some(at) if !after && at < proj.text.len() => marker_before(doc, pm, &proj, at),
            _ if after => Cursor::Append(pm.node),
            _ => match doc.children(pm.node).get(after_ppr(doc, pm.node)) {
                Some(&first) => Cursor::Before(first),
                None => Cursor::Append(pm.node),
            },
        }
    };
    // the end first: splitting there leaves the offsets before it valid
    let mut end_at = place(doc, end, true);
    let mut start_at = place(doc, start, false);
    let s = marker(doc, start_at.context(), "commentRangeStart", &id);
    start_at.put(doc, s);
    let e = marker(doc, end_at.context(), "commentRangeEnd", &id);
    end_at.put(doc, e);
    // written like the reference marks the story already has
    let like = live_descendants(doc, doc.document())
        .into_iter()
        .find(|&n| doc.is(n, W, "commentReference"))
        .and_then(|n| doc.parent(n))
        .filter(|&r| doc.is(r, W, "r"));
    let run = reference_run(doc, e, like, ref_style.as_deref(), &id);
    // the reference never sits inside a link or someone's pending revision
    let mut outer = e;
    while let Some(p) = doc.parent(outer) {
        if doc.ns(p) == W
            && matches!(
                doc.local(p),
                "hyperlink" | "ins" | "del" | "moveTo" | "moveFrom" | "smartTag" | "fldSimple"
            )
        {
            outer = p;
        } else {
            break;
        }
    }
    doc.insert_after(outer, run);
    ctx.requested(
        loaded.address(start.0),
        "comment",
        None,
        Some(json!({
            "id": id_value(&id),
            "author": who.author,
            "text": text,
            "anchor": clip(&covered, 100),
        })),
    );
    Ok(())
}

// ---------------------------------------------------------------- reply_comment

/// The marks of one comment in a tree: range starts, range ends, references.
fn marks_of(doc: &XmlDoc, id: &str) -> [Vec<NodeId>; 3] {
    let mut out: [Vec<NodeId>; 3] = Default::default();
    for n in live_descendants(doc, doc.document()) {
        if doc.ns(n) != W || doc.attr(n, W, "id").as_deref() != Some(id) {
            continue;
        }
        match doc.local(n) {
            "commentRangeStart" => out[0].push(n),
            "commentRangeEnd" => out[1].push(n),
            "commentReference" => out[2].push(n),
            _ => {}
        }
    }
    out
}

/// The last of the siblings that follow `from` without a gap and satisfy
/// `same` (`from` itself when none does).
fn last_of_run(doc: &XmlDoc, from: NodeId, same: &dyn Fn(&XmlDoc, NodeId) -> bool) -> NodeId {
    let Some(parent) = doc.parent(from) else {
        return from;
    };
    let mut last = from;
    let mut seen = false;
    for k in doc.elements(parent) {
        if seen {
            if same(doc, k) {
                last = k;
            } else {
                break;
            }
        } else if k == from {
            seen = true;
        }
    }
    last
}

pub(super) fn reply_comment(engine: &mut DocxEngine, op: &Value, ctx: &mut OpCtx) -> Result<()> {
    let who = who(op)?;
    let text = new_text(op, "text")?;
    let mut set = comment_set(engine)?;
    let picked = pick(&set, op, "comment")?.id.clone();
    // Word keeps threads flat: an answer to a reply joins the same thread
    let root = set
        .root_of(&picked)
        .expect("picked from the set")
        .id
        .clone();
    let mut thread: BTreeSet<String> = set.replies(&root).iter().map(|c| c.id.clone()).collect();
    thread.insert(root.clone());
    let parent_key = engine.ensure_record(ctx, &mut set, &root)?;
    let id = engine.fresh_comment_id(&set)?;
    engine.write_comment(ctx, &mut set, &id, &who, &text, Some(&parent_key))?;
    let ref_style = engine.style_id("annotation reference", "character")?;

    // the reply covers the text its thread covers: its marks go next to
    // the marks of the thread's first comment
    let mut anchored = false;
    for part in engine.anchor_parts(&set)? {
        let [starts, ends, refs] = marks_of(&*engine.doc(&part)?, &root);
        if starts.is_empty() && ends.is_empty() && refs.is_empty() {
            continue;
        }
        let doc = engine.doc_mut(&part)?;
        let in_thread =
            |doc: &XmlDoc, n: NodeId| doc.attr(n, W, "id").is_some_and(|i| thread.contains(&i));
        if let (Some(&s), Some(&e)) = (starts.first(), ends.first()) {
            let last = last_of_run(doc, s, &|d, n| {
                d.is(n, W, "commentRangeStart") && in_thread(d, n)
            });
            let m = marker(doc, last, "commentRangeStart", &id);
            doc.insert_after(last, m);
            let last = last_of_run(doc, e, &|d, n| {
                d.is(n, W, "commentRangeEnd") && in_thread(d, n)
            });
            let m = marker(doc, last, "commentRangeEnd", &id);
            doc.insert_after(last, m);
        }
        if let Some(&r) = refs.first() {
            let holder = doc.parent(r).filter(|&p| doc.is(p, W, "r"));
            let from = holder.unwrap_or(r);
            let last = last_of_run(doc, from, &|d, n| {
                d.is(n, W, "r")
                    && d.elements(n)
                        .any(|c| d.is(c, W, "commentReference") && in_thread(d, c))
            });
            let run = reference_run(doc, last, holder, ref_style.as_deref(), &id);
            doc.insert_after(last, run);
            anchored = true;
        }
    }
    if !anchored {
        ctx.warn(format!(
            "comment {root} has no reference mark in the document, so the reply could not be anchored next to it; it is stored in the thread only"
        ));
    }
    ctx.requested(
        format!("comment:{id}"),
        "comment_reply",
        None,
        Some(json!({
            "id": id_value(&id),
            "reply_to": id_value(&root),
            "author": who.author,
            "text": text,
        })),
    );
    Ok(())
}

// ---------------------------------------------------------------- resolve_comment

pub(super) fn resolve_comment(engine: &mut DocxEngine, op: &Value, ctx: &mut OpCtx) -> Result<()> {
    let resolved = flag(op, "resolved")?.unwrap_or(true);
    let mut set = comment_set(engine)?;
    let picked = pick(&set, op, "comment")?.id.clone();
    let root = set.root_of(&picked).expect("picked from the set");
    let (root_id, was) = (root.id.clone(), root.done);
    if was == resolved {
        return Err(invalid(format!(
            "the thread of comment {root_id} is already {}",
            if resolved { "resolved" } else { "open" }
        ))
        .at("resolved"));
    }
    let key = engine.ensure_record(ctx, &mut set, &root_id)?;
    let ext = set.extended.clone().expect("ensure_record made it");
    let doc = engine.doc_mut(&ext)?;
    let n = row(doc, W15, "paraId", &key).expect("ensure_record made it");
    doc.set_attr(n, W15, "done", "w15", if resolved { "1" } else { "0" });
    ctx.requested(
        format!("comment:{root_id}"),
        "comment_resolved",
        Some(json!(was)),
        Some(json!(resolved)),
    );
    if picked != root_id {
        ctx.warn(format!(
            "comment {picked} is a reply: a thread is resolved as a whole, so the state was set on its first comment, {root_id}"
        ));
    }
    Ok(())
}

// ---------------------------------------------------------------- edit_comment

/// Append paragraphs to a comment, formatted like its last paragraph.
/// Returns the new last paragraph.
fn append_paragraphs(doc: &mut XmlDoc, comment: NodeId, lines: &[&str]) -> Option<NodeId> {
    let model = StoryModel::build(doc, comment);
    let last = model.paras.last()?;
    let like = dominant_run(last);
    let ppr = doc.child(last.node, W, "pPr");
    let mut after = last.node;
    for line in lines {
        let p = el(doc, comment, "p");
        if let Some(ppr) = ppr {
            let copy = doc.deep_clone(ppr);
            doc.append(p, copy);
        }
        let run = new_run(doc, p, like, line);
        doc.append(p, run);
        doc.insert_after(after, p);
        after = p;
    }
    Some(after)
}

pub(super) fn edit_comment(engine: &mut DocxEngine, op: &Value, ctx: &mut OpCtx) -> Result<()> {
    let set = comment_set(engine)?;
    let c = pick(&set, op, "comment")?.clone();
    let part = set.part.clone().expect("the comment is in the part");
    let (replace, append) = (text_field(op, "text")?, text_field(op, "append")?);
    let old_key = c.key().map(str::to_string);
    let last = match (replace, append) {
        (None, Some(more)) if !more.trim().is_empty() => {
            let more = more.replace("\r\n", "\n");
            let lines: Vec<&str> = more.split('\n').collect();
            let doc = engine.doc_mut(&part)?;
            append_paragraphs(doc, c.node, &lines)
        }
        (Some(text), None) if !text.trim().is_empty() => {
            let text = text.replace("\r\n", "\n");
            if text == c.text {
                return Err(invalid(format!("comment {} already reads that", c.id)).at("text"));
            }
            let lines: Vec<&str> = text.split('\n').collect();
            let doc = engine.doc_mut(&part)?;
            let model = StoryModel::build(doc, c.node);
            let Some(first) = model.paras.first() else {
                return Err(unsupported(format!(
                    "comment {} has no paragraph to edit",
                    c.id
                )));
            };
            let (first_node, old) = (first.node, first.text(View::Current));
            if old.is_empty() {
                let run = new_run(doc, first_node, dominant_run(first), lines[0]);
                doc.append(first_node, run);
            } else {
                let done = replace_range(doc, &model, 0, 0, old.len(), lines[0], None).map_err(
                    |mut r| {
                        r.why = format!("comment {}: {}", c.id, r.why);
                        r.at("text")
                    },
                )?;
                if let Some(w) = done.in_insertion {
                    ctx.warn(format!("comment {}: {w}", c.id));
                }
            }
            for (p, _) in c.paras.iter().skip(1) {
                doc.detach(*p);
            }
            match append_paragraphs(doc, c.node, &lines[1..]) {
                Some(p) => Some(p),
                None => Some(first_node),
            }
        }
        _ => {
            return Err(invalid(
                "edit_comment needs exactly one of \"text\" (the comment's new text) or \"append\" (a paragraph to add after its last one)",
            )
            .at("text"))
        }
    };
    // thread records follow the comment's last paragraph
    if let (Some(old), Some(last)) = (old_key, last) {
        let doc = engine.doc(&part)?;
        let now = doc.attr(last, W14, "paraId");
        drop(doc);
        let new = match now {
            Some(k) => k,
            None => {
                let k = engine.fresh_para_ids(1)?.remove(0);
                engine.set_para_id(&part, last, &k)?;
                k
            }
        };
        engine.rekey(&set, &old, &new)?;
    }
    let after = comment_set(engine)?
        .get(&c.id)
        .map(|c| c.text.clone())
        .unwrap_or_default();
    ctx.requested(
        format!("comment:{}", c.id),
        "comment_text",
        Some(json!(c.text)),
        Some(json!(after)),
    );
    Ok(())
}

// ---------------------------------------------------------------- delete_comment

pub(super) fn delete_comment(engine: &mut DocxEngine, op: &Value, ctx: &mut OpCtx) -> Result<()> {
    let whole = flag(op, "thread")?;
    let set = comment_set(engine)?;
    let picked = pick(&set, op, "comment")?.clone();
    let root = set
        .root_of(&picked.id)
        .expect("picked from the set")
        .clone();
    let is_reply = root.id != picked.id;
    if whole == Some(false) && !is_reply && !set.replies(&root.id).is_empty() {
        return Err(unsupported(format!(
            "comment {} starts a thread with {} repl(ies), and a thread cannot stay without its first comment. Delete the thread as a whole, or delete single replies",
            root.id,
            set.replies(&root.id).len()
        ))
        .at("thread")
        .with_option(FixOption::ops(
            "Delete the whole thread",
            vec![{
                let mut o = op.clone();
                o["thread"] = json!(true);
                o
            }],
        )));
    }
    let doomed: Vec<CommentFacts> = if is_reply && whole != Some(true) {
        vec![picked.clone()]
    } else {
        std::iter::once(root.clone())
            .chain(set.replies(&root.id).into_iter().cloned())
            .collect()
    };
    let ids: BTreeSet<String> = doomed.iter().map(|c| c.id.clone()).collect();

    // the marks in the document
    for part in engine.anchor_parts(&set)? {
        let found: Vec<NodeId> = {
            let doc = engine.doc(&part)?;
            live_descendants(&doc, doc.document())
                .into_iter()
                .filter(|&n| {
                    doc.ns(n) == W
                        && matches!(
                            doc.local(n),
                            "commentRangeStart" | "commentRangeEnd" | "commentReference"
                        )
                        && doc.attr(n, W, "id").is_some_and(|i| ids.contains(&i))
                })
                .collect()
        };
        if found.is_empty() {
            continue;
        }
        let doc = engine.doc_mut(&part)?;
        for n in found {
            let holder = doc.parent(n).filter(|&p| doc.is(p, W, "r"));
            doc.detach(n);
            if let Some(run) = holder {
                drop_empty_run(doc, run);
            }
        }
    }
    // the comments and their records
    let para_ids: BTreeSet<String> = doomed
        .iter()
        .flat_map(|c| c.paras.iter().filter_map(|p| p.1.clone()))
        .map(|p| p.to_uppercase())
        .collect();
    let has = |doc: &XmlDoc, n: NodeId, ns: u8, attr: &str| {
        doc.attr(n, ns, attr)
            .is_some_and(|v| para_ids.contains(&v.to_uppercase()))
    };
    let part = set.part.clone().expect("the comments are in the part");
    let doc = engine.doc_mut(&part)?;
    for c in &doomed {
        doc.detach(c.node);
    }
    if let Some(ext) = &set.extended {
        let doc = engine.doc_mut(ext)?;
        for n in doc.elements(doc.root()).collect::<Vec<_>>() {
            if has(doc, n, W15, "paraId") {
                doc.detach(n);
            } else if has(doc, n, W15, "paraIdParent") {
                doc.remove_attr(n, W15, "paraIdParent");
            }
        }
    }
    let mut durable: BTreeSet<String> = BTreeSet::new();
    if let Some(ids_part) = &set.ids {
        let doc = engine.doc_mut(ids_part)?;
        for n in doc.elements(doc.root()).collect::<Vec<_>>() {
            if has(doc, n, W16CID, "paraId") {
                if let Some(d) = doc.attr(n, W16CID, "durableId") {
                    durable.insert(d.to_uppercase());
                }
                doc.detach(n);
            }
        }
    }
    if let Some(extensible) = &set.extensible {
        let doc = engine.doc_mut(extensible)?;
        for n in doc.elements(doc.root()).collect::<Vec<_>>() {
            if doc
                .attr(n, W16CEX, "durableId")
                .is_some_and(|d| durable.contains(&d.to_uppercase()))
            {
                doc.detach(n);
            }
        }
    }
    for c in &doomed {
        ctx.requested(
            format!("comment:{}", c.id),
            if c.id == root.id {
                "comment"
            } else {
                "comment_reply"
            },
            Some(json!({"id": id_value(&c.id), "author": c.author, "text": clip(&c.text, 200)})),
            None,
        );
    }
    Ok(())
}

// ---------------------------------------------------------------- keys after other ops

/// The paragraph ids of every comment, taken before an op that may add or
/// remove paragraphs of a comment story (see [`sync_thread_keys`]). Empty
/// when the document keeps no thread or id records.
pub(crate) fn comment_paragraph_ids(engine: &DocxEngine) -> Result<Vec<(String, Vec<String>)>> {
    let set = comment_set(engine)?;
    if set.extended.is_none() && set.ids.is_none() {
        return Ok(vec![]);
    }
    Ok(set
        .list
        .iter()
        .map(|c| {
            let ids = c.paras.iter().filter_map(|p| p.1.clone()).collect();
            (c.id.clone(), ids)
        })
        .collect())
}

impl DocxEngine {
    /// A thread or comment-id record uses `key` (as its own key or as the
    /// key of the comment it answers).
    fn record_uses(&self, set: &CommentSet, key: &str) -> Result<bool> {
        if let Some(ext) = &set.extended {
            let doc = self.doc(ext)?;
            if doc.elements(doc.root()).any(|n| {
                is_id(&doc, n, W15, "paraId", key) || is_id(&doc, n, W15, "paraIdParent", key)
            }) {
                return Ok(true);
            }
        }
        if let Some(ids) = &set.ids {
            let doc = self.doc(ids)?;
            if doc
                .elements(doc.root())
                .any(|n| is_id(&doc, n, W16CID, "paraId", key))
            {
                return Ok(true);
            }
        }
        Ok(false)
    }
}

/// Thread records (`commentsExtended`, `commentsIds`) are keyed by the
/// `w14:paraId` of a comment's last paragraph. An op that is not a comment
/// op but adds or removes paragraphs of a comment story (insert_paragraph,
/// delete_paragraph, insert_blocks, ...) changes which paragraph is last:
/// point the records at it again, giving it a paragraph id when it has none.
pub(crate) fn sync_thread_keys(
    engine: &mut DocxEngine,
    before: &[(String, Vec<String>)],
    ctx: &mut OpCtx,
) -> Result<()> {
    if before.is_empty() {
        return Ok(());
    }
    let set = comment_set(engine)?;
    let Some(part) = set.part.clone() else {
        return Ok(());
    };
    for c in &set.list {
        let Some((last, last_key)) = c.paras.last().cloned() else {
            continue;
        };
        let mut olds: Vec<String> = c.paras[..c.paras.len() - 1]
            .iter()
            .filter_map(|p| p.1.clone())
            .collect();
        if let Some((_, ids)) = before.iter().find(|(id, _)| *id == c.id) {
            olds.extend(ids.iter().cloned());
        }
        olds.retain(|o| {
            last_key
                .as_deref()
                .is_none_or(|k| !o.eq_ignore_ascii_case(k))
        });
        olds.sort();
        olds.dedup();
        let mut stale = vec![];
        for o in olds {
            if engine.record_uses(&set, &o)? {
                stale.push(o);
            }
        }
        if stale.is_empty() {
            continue;
        }
        let new = match last_key {
            Some(k) => k,
            None => {
                let k = engine.fresh_para_ids(1)?.remove(0);
                engine.set_para_id(&part, last, &k)?;
                k
            }
        };
        for old in &stale {
            engine.rekey(&set, old, &new)?;
        }
        ctx.side_effect(
            format!("comment:{}", c.id),
            "thread_records",
            Some(json!(stale.join(","))),
            Some(json!(new)),
        );
    }
    Ok(())
}
