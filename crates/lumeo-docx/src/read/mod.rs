//! Read targets, outline summaries and verify checks, one file per feature
//! area. Each area file exports
//! - `TARGETS`: listing targets for `read` ([`ReadTarget`]); a target with a
//!   `summary` also appears in the outline under its name;
//! - `CHECKS`: verify checks ([`CheckSpec`]).
//!
//! To add either, write the function in the area's file and add an entry to
//! that file's list. [`TARGET_GROUPS`] and [`CHECK_GROUPS`] already name
//! every area file.
//!
//! | file            | targets                                     | checks |
//! |-----------------|---------------------------------------------|--------|
//! | `content.rs`    | stories, paragraphs, sections, tables, cells | |
//! | `package.rs`    | stories, links, styles, protection, parts   | relationship ids, bookmarks |
//! | `revisions.rs`  | revisions                                   | revision ids |
//! | `review.rs`     | comments, notes, fields, bookmarks          | comment anchors and threads, note references, field boundaries |
//! | `structure.rs`  | tables, controls, images, numbering         | table grid and merges, numbering, controls, bound controls, images |

pub(crate) mod content;
pub(crate) mod package;
pub(crate) mod review;
pub(crate) mod revisions;
pub(crate) mod structure;

use crate::anchor::{parse_address, Loaded};
use crate::model::View;
use crate::story::short_list;
use crate::{invalid, refuse, DocxEngine};
use lumeo_core::xmltree::{NodeId, XmlDoc};
use lumeo_core::{FixOption, RefusalKind, Result};
use serde_json::{json, Value};

/// Everything a listing or a check may look at: every story, loaded once.
pub(crate) struct ReadCtx<'a> {
    pub engine: &'a DocxEngine,
    pub stories: Vec<Loaded>,
}

impl<'a> ReadCtx<'a> {
    pub fn new(engine: &'a DocxEngine) -> Result<ReadCtx<'a>> {
        Ok(ReadCtx {
            engine,
            stories: engine.load(None)?,
        })
    }

    /// Elements of a story that belong to it: not in a fallback copy and not
    /// in a text box nested in it (that is another story).
    pub fn owned(&self, l: &Loaded) -> Vec<NodeId> {
        let doc = &*l.doc;
        let root = l.story.root;
        let skip = move |d: &XmlDoc, n: NodeId| {
            crate::story::is_fallback(d, n)
                || (d.is(n, crate::names::W, "txbxContent") && n != root)
        };
        doc.descendants_filtered(root, &skip)
    }

    /// `story/pN` of the paragraph that holds a node (the story name alone
    /// for nodes outside paragraphs).
    pub fn address_of(&self, l: &Loaded, node: NodeId) -> String {
        let doc = &*l.doc;
        let mut cur = Some(node);
        while let Some(n) = cur {
            if let Some(i) = l.model.index_of(n) {
                return l.address(i);
            }
            cur = doc.parent(n);
        }
        l.story.name.clone()
    }
}

/// A listing target of `read`.
pub(crate) struct ReadTarget {
    pub name: &'static str,
    /// What the list holds, for the "no such target" message.
    pub about: &'static str,
    /// Every entry, in document order. `read` pages them.
    pub list: fn(&ReadCtx) -> Result<Vec<Value>>,
    /// The outline's entry for a non-empty list. `None`: not in the outline.
    pub summary: Option<fn(&[Value]) -> Value>,
}

/// A verify check: `run` returns one line per problem found.
pub(crate) struct CheckSpec {
    pub name: &'static str,
    /// The detail shown when the check passes.
    pub ok: &'static str,
    /// The detail shown when it fails (the lines follow as locations).
    pub failed: &'static str,
    pub run: fn(&ReadCtx) -> Vec<String>,
}

pub(crate) const TARGET_GROUPS: &[&[ReadTarget]] = &[
    package::TARGETS,
    revisions::TARGETS,
    review::TARGETS,
    structure::TARGETS,
];

pub(crate) const CHECK_GROUPS: &[&[CheckSpec]] = &[
    package::CHECKS,
    revisions::CHECKS,
    review::CHECKS,
    structure::CHECKS,
];

pub(crate) fn targets() -> impl Iterator<Item = &'static ReadTarget> {
    TARGET_GROUPS.iter().flat_map(|g| g.iter())
}

pub(crate) fn checks() -> impl Iterator<Item = &'static CheckSpec> {
    CHECK_GROUPS.iter().flat_map(|g| g.iter())
}

pub(crate) const DEFAULT_ITEMS: usize = 50;
/// A read never returns more than this many characters of JSON (about 4000 tokens).
pub(crate) const MAX_CHARS: usize = 16_000;

/// Page a list: entries `offset..offset+limit`, stopping early at the
/// character budget.
pub(crate) fn page(
    key: &str,
    entries: Vec<Value>,
    offset: usize,
    limit: usize,
    head: Value,
) -> Value {
    let total = entries.len();
    let limit = if limit == 0 { DEFAULT_ITEMS } else { limit };
    let mut out = vec![];
    let mut used = 0usize;
    for e in entries.into_iter().skip(offset).take(limit) {
        let len = serde_json::to_string(&e).map_or(0, |s| s.len());
        if !out.is_empty() && used + len > MAX_CHARS {
            break;
        }
        used += len;
        out.push(e);
    }
    let mut v = head;
    v["total"] = json!(total);
    if offset > 0 {
        v["offset"] = json!(offset);
    }
    let next = offset + out.len();
    v[key] = Value::Array(out);
    if next < total {
        v["next_offset"] = json!(next);
    }
    v
}

fn part_read(engine: &DocxEngine, name: &str, offset: usize, limit: usize) -> Result<Value> {
    let canon = engine
        .pkg
        .resolve(name)
        .ok_or_else(|| {
            refuse(
                RefusalKind::TargetNotFound,
                format!("no part named '{name}'; read parts lists them"),
            )
            .at(name.to_string())
            .with_option(FixOption::call(
                "List the parts",
                json!({"tool": "read", "target": "parts"}),
            ))
        })?
        .to_string();
    let bytes = engine.pkg.part(&canon)?;
    let Ok(text) = std::str::from_utf8(&bytes) else {
        return Ok(
            json!({"part": canon, "bytes": bytes.len(), "binary": true, "note": "binary part; it has no text to read"}),
        );
    };
    let total = text.chars().count();
    let limit = if limit == 0 {
        4000
    } else {
        limit.min(MAX_CHARS * 4)
    };
    let start = offset.min(total);
    let end = start.saturating_add(limit).min(total);
    let slice: String = text.chars().skip(start).take(end - start).collect();
    Ok(json!({
        "part": canon,
        "total_chars": total,
        "offset": start,
        "returned_chars": end - start,
        "next_offset": if end < total { Some(end) } else { None },
        "text": slice,
    }))
}

pub(crate) fn read(
    engine: &DocxEngine,
    target: &str,
    offset: usize,
    limit: usize,
) -> Result<Value> {
    let raw = target.trim();
    if raw.is_empty() {
        return Err(invalid("the read target is empty").at("target"));
    }
    let (view, t) = match raw.strip_prefix("original:") {
        Some(rest) => (View::Original, rest.trim()),
        None => (
            View::Current,
            raw.strip_prefix("current:").unwrap_or(raw).trim(),
        ),
    };
    if let Some(name) = t.strip_prefix("part:") {
        return part_read(engine, name.trim(), offset, limit);
    }
    // `footnotes` / `endnotes`: the notes list, one kind only
    for (alias, kind) in [("footnotes", "footnote"), ("endnotes", "endnote")] {
        if t.eq_ignore_ascii_case(alias) {
            if let Some(spec) = targets().find(|s| s.name == "notes") {
                let ctx = ReadCtx::new(engine)?;
                let entries: Vec<Value> = (spec.list)(&ctx)?
                    .into_iter()
                    .filter(|e| e["kind"] == kind)
                    .collect();
                return Ok(page(
                    "notes",
                    entries,
                    offset,
                    limit,
                    json!({"target": alias}),
                ));
            }
        }
    }
    if let Some(spec) = targets().find(|s| s.name.eq_ignore_ascii_case(t)) {
        let ctx = ReadCtx::new(engine)?;
        let entries = (spec.list)(&ctx)?;
        return Ok(page(
            spec.name,
            entries,
            offset,
            limit,
            json!({"target": spec.name}),
        ));
    }
    if let Some(heading) = t.strip_prefix("section:") {
        return content::read_section(engine, heading.trim(), view, offset, limit);
    }
    if let Some(addr) = parse_address(t) {
        return content::read_address(engine, &addr, t, view, offset, limit);
    }
    if engine.pkg.resolve(t).is_some() {
        return part_read(engine, t, offset, limit);
    }
    let lists: Vec<String> = targets().map(|s| s.name.to_string()).collect();
    let stories: Vec<String> = engine.stories()?.into_iter().map(|s| s.name).collect();
    Err(refuse(
        RefusalKind::TargetNotFound,
        format!(
            "'{raw}' is not a read target. Use a story ({}), an address (p12, p3-p9, header1/p2, t1, t1/r2/c1), section:HEADING TEXT, a list ({}) or part:NAME; original:TARGET shows the text as it was before the pending revisions",
            short_list(&stories, 12),
            lists.join(", ")
        ),
    )
    .at(raw.to_string())
    .with_option(FixOption::call("Read the body", json!({"tool": "read", "target": "body"})))
    .with_option(FixOption::call("See the outline", json!({"tool": "outline"}))))
}

pub(crate) fn explain(engine: &DocxEngine, target: &str) -> Result<Value> {
    let t = target.trim();
    let part = t.strip_prefix("part:").unwrap_or(t);
    if let Some(canon) = engine.pkg.resolve(part) {
        return package::explain_part(engine, canon);
    }
    match parse_address(t) {
        Some(addr) => content::explain_address(engine, &addr, t),
        None => Err(refuse(
            RefusalKind::TargetNotFound,
            format!("'{target}' is neither an address (p12, header1/p2, t1/r2/c1) nor a part name"),
        )
        .at(target.to_string())
        .with_option(FixOption::call(
            "See the outline",
            json!({"tool": "outline"}),
        ))),
    }
}
