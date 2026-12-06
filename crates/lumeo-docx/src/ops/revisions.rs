//! Review decisions: `accept_revisions` and `reject_revisions`, for every
//! pending revision or for those a filter selects (author, kind, ids, place).
//!
//! - `revisions/resolve.rs`: what a decision does to each kind of revision;
//! - `revisions/deps.rs`: the comments and notes that leave with removed content;
//! - `revisions/compare.rs`: a redline of two documents (`DocxEngine::redline`);
//! - `read/revisions.rs`: the inventory both the listing and the ops use.
//!
//! A decision either resolves everything it selected or is refused: a
//! selected revision the engine cannot resolve is named in the refusal by id
//! and kind, and nothing is changed.

mod compare;
mod deps;
mod diff;
mod resolve;

use super::{EditKind, OpCtx, OpSpec};
use crate::anchor::{clip, parse_address, Anchor};
use crate::model::View;
use crate::read::revisions::{content_root, inventory, text_of, Rev, Shape, GROUPS};
use crate::read::ReadCtx;
use crate::{invalid, refuse, unsupported, DocxEngine};
use lumeo_core::xmltree::NodeId;
use lumeo_core::{FixOption, RefusalKind, Result};
use resolve::{Outcome, Pick};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};

pub(super) const OPS: &[OpSpec] = &[
    OpSpec {
        name: "accept_revisions",
        required: &[],
        optional: &["all", "author", "kind", "ids", "in"],
        kind: EditKind::Review,
        run: accept_revisions,
        example: r#"{"op":"accept_revisions","author":"Rowan Hale"}"#,
        note: "Accepts pending tracked changes: \"all\": true, or a filter whose parts must all hold: author (a name or a list), kind (insertion | deletion | move | formatting, or an exact kind from read revisions such as paragraph_mark_del; one or a list), ids (from read revisions), in (an address such as p12, p3-p9, t2 or header1, a heading's text for its section, or an anchor {\"text\": ...}). Revisions not selected stay pending and untouched. Accepting an insertion keeps its text; accepting a deletion removes the text for good, and with it the comments and notes anchored in it (each reported as a side effect). A deleted paragraph mark joins the paragraph to the next one. Both ends of a move are decided together. Under a tracked-changes restriction it needs acknowledge_protection.",
    },
    OpSpec {
        name: "reject_revisions",
        required: &[],
        optional: &["all", "author", "kind", "ids", "in"],
        kind: EditKind::Review,
        run: reject_revisions,
        example: r#"{"op":"reject_revisions","ids":["40"]}"#,
        note: "Rejects pending tracked changes, selected as in accept_revisions. Rejecting an insertion removes its text, and with it the comments and notes anchored in it and any other reviewer's change made inside it (each reported as a side effect); rejecting a deletion makes the text live again; rejecting a formatting change puts the old properties back. An inserted paragraph mark joins the paragraph to the next one. Refused, naming the ids: revisions that cannot be undone from what the file records (w:numberingChange keeps only the old number's text).",
    },
    OpSpec {
        name: "compare",
        required: &["original"],
        optional: &["track"],
        kind: EditKind::Content,
        run: compare::compare,
        example: r#"{"op":"compare","original":"handbook-v1.docx","track":{"author":"Rowan Hale","date":"2031-03-02T09:00:00Z"}}"#,
        note: "Makes a redline. Apply it to the REVISED document; \"original\" is the path of the earlier version (read, never changed), and \"track\" (needed here) names the author of the marks. The output is the revised document with every difference in the body recorded as a pending tracked change: accepting all gives the revised text, rejecting all gives the original text. Paragraphs are matched by their text and compared word by word; removed words come in with the original's formatting; whole paragraphs and table rows are marked inserted or deleted; formatting-only differences become formatting changes. Refused: either document has pending revisions (accept or reject them first); deleted content that holds a footnote, picture or equation. Headers, footers, notes and comments are not compared (a warning names the parts that differ).",
    },
];

fn accept_revisions(engine: &mut DocxEngine, op: &Value, ctx: &mut OpCtx) -> Result<()> {
    decide(engine, op, ctx, true)
}

fn reject_revisions(engine: &mut DocxEngine, op: &Value, ctx: &mut OpCtx) -> Result<()> {
    decide(engine, op, ctx, false)
}

// ---------------------------------------------------------------- the filter

#[derive(Debug, Default)]
struct Filter {
    all: bool,
    authors: Vec<String>,
    kinds: Vec<String>,
    ids: Vec<String>,
    place: Option<Value>,
}

/// A field that is one string (or number) or a list of them.
fn strings(op: &Value, key: &str) -> Result<Vec<String>> {
    let one = |v: &Value| -> Option<String> {
        match v {
            Value::String(s) if !s.trim().is_empty() => Some(s.trim().to_string()),
            Value::Number(n) => Some(n.to_string()),
            _ => None,
        }
    };
    let bad = || {
        invalid(format!(
            "\"{key}\" must be a string or a list of strings, got {}",
            op[key]
        ))
        .at(key.to_string())
    };
    match op.get(key) {
        None | Some(Value::Null) => Ok(vec![]),
        Some(Value::Array(items)) if !items.is_empty() => {
            items.iter().map(|v| one(v).ok_or_else(bad)).collect()
        }
        Some(v) => one(v).map(|s| vec![s]).ok_or_else(bad),
    }
}

const EXACT_KINDS: &[&str] = &[
    "ins",
    "del",
    "moveFrom",
    "moveTo",
    "paragraph_mark_ins",
    "paragraph_mark_del",
    "paragraph_mark_moveFrom",
    "paragraph_mark_moveTo",
    "paragraph_mark_rPrChange",
    "row_ins",
    "row_del",
    "cellIns",
    "cellDel",
    "cellMerge",
    "numbering_ins",
    "numberingChange",
    "rPrChange",
    "pPrChange",
    "sectPrChange",
    "tblPrChange",
    "tblPrExChange",
    "trPrChange",
    "tcPrChange",
    "tblGridChange",
];

fn fold(s: &str) -> String {
    s.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

impl Filter {
    fn parse(op: &Value) -> Result<Filter> {
        let all = match op.get("all") {
            None | Some(Value::Null) | Some(Value::Bool(false)) => false,
            Some(Value::Bool(true)) => true,
            Some(other) => {
                return Err(
                    invalid(format!("\"all\" must be true or false, got {other}")).at("all"),
                )
            }
        };
        let f = Filter {
            all,
            authors: strings(op, "author")?,
            kinds: strings(op, "kind")?,
            ids: strings(op, "ids")?,
            place: op.get("in").filter(|v| !v.is_null()).cloned(),
        };
        let name = op["op"].as_str().unwrap_or("accept_revisions");
        let filtered =
            !(f.authors.is_empty() && f.kinds.is_empty() && f.ids.is_empty() && f.place.is_none());
        if all && filtered {
            return Err(invalid(
                "\"all\": true takes every pending revision; drop it to use the filter (author, kind, ids, in), or drop the filter",
            )
            .at("all"));
        }
        if !all && !filtered {
            return Err(invalid(
                "say which revisions: \"all\": true, or a filter (author, kind, ids, in). read revisions lists them with their ids",
            )
            .at("all")
            .with_option(FixOption::ops(
                "Every pending revision",
                vec![json!({"op": name, "all": true})],
            ))
            .with_option(FixOption::call(
                "List the pending revisions",
                json!({"tool": "read", "target": "revisions"}),
            )));
        }
        for k in &f.kinds {
            if !(GROUPS.contains(&k.as_str()) || EXACT_KINDS.contains(&k.as_str())) {
                return Err(invalid(format!(
                    "\"{k}\" is not a revision kind. Use insertion, deletion, move or formatting, or an exact kind as read revisions shows it: {}",
                    EXACT_KINDS.join(", ")
                ))
                .at("kind"));
            }
        }
        Ok(f)
    }

    fn describe(&self) -> String {
        if self.all {
            return "all".to_string();
        }
        let mut parts = vec![];
        if !self.authors.is_empty() {
            parts.push(format!("author {}", self.authors.join(" or ")));
        }
        if !self.kinds.is_empty() {
            parts.push(format!("kind {}", self.kinds.join(" or ")));
        }
        if !self.ids.is_empty() {
            parts.push(format!("ids {}", self.ids.join(", ")));
        }
        if let Some(p) = &self.place {
            parts.push(format!("in {p}"));
        }
        parts.join(", ")
    }
}

/// The paragraphs a place names, per story, and the stories it names whole.
struct Place {
    paras: BTreeSet<(String, usize)>,
    whole: BTreeSet<String>,
}

fn resolve_place(engine: &DocxEngine, v: &Value, op: &Value) -> Result<Place> {
    let anchor = match v {
        Value::String(s) if parse_address(s).is_none() => Anchor::parse(&json!({ "in": s }), "in")?,
        other => Anchor::parse(other, "in")?,
    };
    let mut paras = BTreeSet::new();
    let mut whole = BTreeSet::new();
    let current = engine.search(&anchor, View::Current, "in")?;
    if anchor.text.is_some() {
        // deleted text is only in the original view
        let original = engine.search(&anchor, View::Original, "in")?;
        for s in [&current, &original] {
            for h in &s.hits {
                paras.insert((s.stories[h.story].story.name.clone(), h.para));
            }
        }
        if paras.is_empty() {
            return Err(engine.not_found_refusal(&anchor, op, "in"));
        }
    } else {
        for (l, set) in current.stories.iter().zip(&current.scope) {
            for &p in set {
                paras.insert((l.story.name.clone(), p));
            }
            if anchor.paragraph.is_none() && anchor.within.is_empty() {
                whole.insert(l.story.name.clone());
            }
        }
    }
    Ok(Place { paras, whole })
}

fn list_option() -> FixOption {
    FixOption::call(
        "List the pending revisions",
        json!({"tool": "read", "target": "revisions"}),
    )
}

/// Indices into `revs` of the revisions the filter selects.
fn select(
    engine: &DocxEngine,
    ctx: &ReadCtx,
    revs: &[Rev],
    f: &Filter,
    op: &Value,
) -> Result<Vec<usize>> {
    if revs.is_empty() {
        return Err(refuse(
            RefusalKind::TargetNotFound,
            "the document has no pending revisions: there is nothing to accept or reject",
        )
        .at("revisions"));
    }
    // authors
    let mut by_author: BTreeMap<String, usize> = BTreeMap::new();
    for r in revs.iter().filter(|r| !r.is_marker()) {
        *by_author.entry(r.author.clone()).or_default() += 1;
    }
    let authors: Vec<String> = f.authors.iter().map(|a| fold(a)).collect();
    if let Some(missing) = f
        .authors
        .iter()
        .find(|a| !by_author.keys().any(|k| fold(k) == fold(a)))
    {
        let have: Vec<String> = by_author
            .iter()
            .map(|(a, n)| format!("{a} ({n})"))
            .collect();
        let mut r = refuse(
            RefusalKind::TargetNotFound,
            format!(
                "no pending revision is by '{missing}'. Authors with pending revisions: {}",
                have.join(", ")
            ),
        )
        .at("author");
        for a in by_author.keys().take(6) {
            let mut fixed = op.clone();
            fixed["author"] = json!(a);
            r = r.with_option(FixOption::ops(format!("The revisions by {a}"), vec![fixed]));
        }
        return Err(r.with_option(list_option()));
    }
    // ids
    let missing: Vec<&String> = f
        .ids
        .iter()
        .filter(|i| !revs.iter().any(|r| &r.id == *i))
        .collect();
    if !missing.is_empty() {
        return Err(refuse(
            RefusalKind::TargetNotFound,
            format!(
                "no pending revision has id {}. read revisions lists the ids ({} pending)",
                missing
                    .iter()
                    .map(|s| s.as_str())
                    .collect::<Vec<_>>()
                    .join(", "),
                revs.iter().filter(|r| !r.is_marker()).count()
            ),
        )
        .at("ids")
        .with_option(list_option()));
    }
    let place = match &f.place {
        Some(v) => Some(resolve_place(engine, v, op)?),
        None => None,
    };
    let mut picked: Vec<usize> = vec![];
    for (i, r) in revs.iter().enumerate() {
        let story = &ctx.stories[r.story].story.name;
        let ok = f.all
            || ((authors.is_empty() || authors.contains(&fold(&r.author)))
                && (f.kinds.is_empty() || f.kinds.iter().any(|k| &r.kind == k || r.in_group(k)))
                && (f.ids.is_empty() || f.ids.contains(&r.id))
                && place.as_ref().is_none_or(|p| match r.para {
                    Some(para) => p.paras.contains(&(story.clone(), para)),
                    None if r.covers.is_empty() => p.whole.contains(story),
                    None => r
                        .covers
                        .iter()
                        .any(|&c| p.paras.contains(&(story.clone(), c))),
                }));
        if ok {
            picked.push(i);
        }
    }
    if !picked.iter().any(|&i| !revs[i].is_marker()) {
        return Err(refuse(
            RefusalKind::TargetNotFound,
            format!(
                "no pending revision matches {} ({} pending in the document)",
                f.describe(),
                revs.iter().filter(|r| !r.is_marker()).count()
            ),
        )
        .at("filter")
        .with_option(list_option()));
    }
    // a move is one decision: its source, its destination and their markers
    let names: BTreeSet<&String> = picked
        .iter()
        .filter_map(|&i| revs[i].move_name.as_ref())
        .collect();
    if !names.is_empty() {
        for (i, r) in revs.iter().enumerate() {
            if r.move_name.as_ref().is_some_and(|n| names.contains(n)) && !picked.contains(&i) {
                picked.push(i);
            }
        }
        picked.sort_unstable();
    }
    Ok(picked)
}

/// Why a selected revision cannot be resolved this way, if it cannot.
fn cannot(rev: &Rev, accept: bool) -> Option<&'static str> {
    match (rev.shape, accept) {
        (Shape::Unknown, _) => Some("it is recorded in a place this engine does not resolve"),
        (Shape::NumberingChange, false) => Some(
            "the record keeps only the old number's text, not the numbering it came from; it can be accepted, not rejected",
        ),
        (Shape::InsWrapperRange, false) | (Shape::DelWrapperRange, true) => Some(
            "removing a tracked content-control or custom-XML wrapper is not supported",
        ),
        _ => None,
    }
}

// ---------------------------------------------------------------- the ops

fn decide(engine: &mut DocxEngine, op: &Value, ctx: &mut OpCtx, accept: bool) -> Result<()> {
    let filter = Filter::parse(op)?;
    let name = if accept {
        "accept_revisions"
    } else {
        "reject_revisions"
    };
    let rctx = ReadCtx::new(engine)?;
    let revs = inventory(&rctx);
    let picked = select(engine, &rctx, &revs, &filter, op)?;

    let stuck: Vec<&Rev> = picked
        .iter()
        .map(|&i| &revs[i])
        .filter(|r| cannot(r, accept).is_some())
        .collect();
    if !stuck.is_empty() {
        let lines: Vec<String> = stuck
            .iter()
            .take(12)
            .map(|r| {
                format!(
                    "id {} ({}, {}, {}): {}",
                    r.id,
                    r.kind,
                    r.author,
                    r.at,
                    cannot(r, accept).unwrap_or_default()
                )
            })
            .collect();
        let mut r = unsupported(format!(
            "{} of the {} selected revision(s) cannot be {}: {}. Nothing was changed",
            stuck.len(),
            picked.iter().filter(|&&i| !revs[i].is_marker()).count(),
            if accept { "accepted" } else { "rejected" },
            lines.join("; ")
        ))
        .at("ids");
        let rest: BTreeSet<&String> = picked
            .iter()
            .map(|&i| &revs[i])
            .filter(|r| !r.is_marker() && cannot(r, accept).is_none())
            .map(|r| &r.id)
            .collect();
        let stuck_ids: BTreeSet<&String> = stuck.iter().map(|r| &r.id).collect();
        let rest: Vec<&String> = rest
            .into_iter()
            .filter(|i| !stuck_ids.contains(i))
            .collect();
        if !rest.is_empty() {
            r = r.with_option(FixOption::ops(
                format!("Decide the other {} and leave these pending", rest.len()),
                vec![json!({"op": name, "ids": rest})],
            ));
        }
        return Err(r.with_option(list_option()));
    }

    // what the receipt says about each decision, taken before anything moves
    let mut entries: Vec<(String, Value)> = vec![];
    for &i in &picked {
        let r = &revs[i];
        if r.is_marker() {
            continue;
        }
        let doc = &*rctx.stories[r.story].doc;
        let mut v = json!({"id": r.id, "kind": r.kind, "author": r.author});
        let text = content_root(doc, r)
            .map(|n| text_of(doc, n))
            .unwrap_or_default();
        if !text.is_empty() {
            v["text"] = json!(clip(&text, 80));
        }
        if let Some(m) = &r.move_name {
            v["move"] = json!(m);
        }
        entries.push((r.at.clone(), v));
    }
    // the paragraphs of the stories a decision can touch, to say which ids moved
    let touched: BTreeSet<&String> = picked
        .iter()
        .map(|&i| &rctx.stories[revs[i].story].story.part)
        .collect();
    let before: Vec<(String, Vec<NodeId>)> = rctx
        .stories
        .iter()
        .filter(|l| touched.contains(&l.story.part))
        .map(|l| {
            (
                l.story.name.clone(),
                l.model.paras.iter().map(|p| p.node).collect(),
            )
        })
        .collect();

    // resolve part by part
    let mut by_part: BTreeMap<String, Vec<Pick>> = BTreeMap::new();
    for &i in &picked {
        let r = &revs[i];
        by_part
            .entry(rctx.stories[r.story].story.part.clone())
            .or_default()
            .push(Pick {
                node: r.node,
                shape: r.shape,
            });
    }
    drop(rctx);
    let mut out = Outcome::default();
    for (part, picks) in &by_part {
        let doc = engine.doc_mut(part)?;
        resolve::resolve(doc, picks, accept, &mut out);
    }

    let (what, done) = if accept {
        ("revision_accepted", "accepted")
    } else {
        ("revision_rejected", "rejected")
    };
    for (at, v) in entries {
        ctx.requested(at, what, Some(v), Some(json!(done)));
    }
    for l in &out.lost {
        ctx.side_effect(
            "revisions",
            "revision_removed",
            Some(json!({"id": l.id, "kind": l.kind, "author": l.author})),
            Some(json!("it was inside content this decision removed")),
        );
    }
    for b in &out.bookmarks {
        ctx.side_effect(
            "bookmarks",
            "bookmark_removed",
            Some(json!(b)),
            Some(json!("it lay inside content this decision removed")),
        );
        ctx.warn(format!(
            "bookmark '{b}' was inside the removed content and is gone; a cross-reference to it no longer resolves"
        ));
    }
    if out.sections > 0 {
        ctx.side_effect(
            "sections",
            "section_break_removed",
            Some(json!(out.sections)),
            Some(json!(
                "a section break belongs to its paragraph mark and went with it"
            )),
        );
    }
    if out.objects > 0 {
        ctx.warn(format!(
            "{} drawing(s) or embedded object(s) were in the removed content; their image or object parts are still in the package",
            out.objects
        ));
    }
    if out.kept_marks > 0 {
        ctx.warn(format!(
            "{} paragraph mark(s) could not be removed because no paragraph follows to join (the end of a table cell or of the story, or a table comes next); the revision is resolved and the paragraph stays",
            out.kept_marks
        ));
    }
    deps::remove_dependents(engine, &mut out, ctx)?;

    // paragraph ids after the decision
    let styles = engine.styles()?;
    let stories_now = engine.stories()?;
    for (story, old) in before {
        // a note that left with its reference has no paragraphs to renumber
        let Some(s) = stories_now.iter().find(|s| s.name == story) else {
            continue;
        };
        let now: Vec<NodeId> = engine
            .load_story(s, &styles)?
            .model
            .paras
            .iter()
            .map(|p| p.node)
            .collect();
        if now.len() == old.len() {
            continue;
        }
        let first = old
            .iter()
            .zip(&now)
            .position(|(a, b)| a != b)
            .unwrap_or(now.len().min(old.len()));
        ctx.shifted(
            format!("{story}/p{}-p{}", first + 1, now.len().max(first + 1)),
            "paragraph_ids",
            Some(json!(format!("{} paragraphs", old.len()))),
            Some(json!(format!(
                "{} paragraphs; ids from p{} on name other paragraphs now",
                now.len(),
                first + 1
            ))),
        );
    }
    Ok(())
}
