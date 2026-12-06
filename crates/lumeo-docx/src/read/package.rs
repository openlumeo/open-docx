//! Package-level listings: stories, links, styles, protection, parts; and
//! the checks on relationship ids and bookmarks.

use super::{CheckSpec, ReadCtx, ReadTarget};
use crate::anchor::clip;
use crate::model::{para_style, tables, View};
use crate::names::{R, W};
use crate::ops::links::collect_links;
use crate::DocxEngine;
use lumeo_core::Result;
use serde_json::{json, Map, Value};
use std::collections::{BTreeMap, BTreeSet};

pub(super) const TARGETS: &[ReadTarget] = &[
    ReadTarget {
        name: "stories",
        about: "every story with its size",
        list: stories,
        summary: None, // the outline lists stories itself
    },
    ReadTarget {
        name: "links",
        about: "hyperlinks with their visible text and target",
        list: links,
        summary: Some(
            |items| json!({"count": items.len(), "items": items.iter().map(|i| json!({"at": i["at"], "text": i["text"]})).collect::<Vec<_>>()}),
        ),
    },
    ReadTarget {
        name: "styles",
        about: "styles in use, and the default ones",
        list: styles,
        summary: None,
    },
    ReadTarget {
        name: "protection",
        about: "the editing restriction and whether Track Changes is on",
        list: protection,
        summary: None, // the outline shows it under `protection` when there is one
    },
    ReadTarget {
        name: "sections",
        about: "sections with page size and the headers and footers they use",
        list: sections,
        summary: Some(|items| json!({"count": items.len()})),
    },
    ReadTarget {
        name: "parts",
        about: "the package parts",
        list: parts,
        summary: None,
    },
];

pub(super) const CHECKS: &[CheckSpec] = &[
    CheckSpec {
        name: "docx.relationship_ids",
        ok: "every r:id, r:embed and r:link resolves in its part's relationships",
        failed: "relationship ids used in the text are missing from the part's relationships",
        run: relationship_ids,
    },
    CheckSpec {
        name: "docx.bookmarks",
        ok: "bookmark ids are unique and every bookmark start has its end",
        failed: "bookmarks are broken",
        run: bookmarks,
    },
];

pub(crate) fn stories(ctx: &ReadCtx) -> Result<Vec<Value>> {
    Ok(ctx
        .stories
        .iter()
        .map(|l| {
            let text: Vec<String> = l
                .model
                .paras
                .iter()
                .map(|p| p.text(View::Current))
                .collect();
            let chars: usize = text.iter().map(|t| t.chars().count()).sum();
            let mut m = Map::new();
            m.insert("name".into(), json!(l.story.name));
            m.insert("paragraphs".into(), json!(l.model.paras.len()));
            let t = tables(&l.doc, l.story.root).len();
            if t > 0 {
                m.insert("tables".into(), json!(t));
            }
            m.insert("chars".into(), json!(chars));
            if let Some(h) = &l.story.host {
                m.insert("in".into(), json!(h));
            }
            if l.story.name != "body" {
                let first = text
                    .iter()
                    .find(|t| !t.trim().is_empty())
                    .cloned()
                    .unwrap_or_default();
                m.insert("text".into(), json!(clip(first.trim(), 60)));
            }
            Value::Object(m)
        })
        .collect())
}

fn links(ctx: &ReadCtx) -> Result<Vec<Value>> {
    Ok(collect_links(ctx.engine, &ctx.stories)?
        .into_iter()
        .map(|k| {
            let l = &ctx.stories[k.story];
            let mut m = Map::new();
            m.insert("at".into(), json!(l.address(k.para)));
            m.insert("text".into(), json!(clip(&k.text, 80)));
            if let Some(u) = k.url {
                m.insert("url".into(), json!(u));
            }
            if let Some(b) = k.bookmark {
                m.insert("bookmark".into(), json!(b));
            }
            if k.field.is_some() {
                m.insert("kind".into(), json!("field"));
            }
            Value::Object(m)
        })
        .collect())
}

fn styles(ctx: &ReadCtx) -> Result<Vec<Value>> {
    let sheet = ctx.engine.styles()?;
    let mut used: BTreeMap<String, usize> = BTreeMap::new();
    for l in &ctx.stories {
        for n in ctx.owned(l) {
            let id = if l.doc.is(n, W, "p") {
                para_style(&l.doc, n)
            } else if l.doc.is(n, W, "rStyle") || l.doc.is(n, W, "tblStyle") {
                l.doc.attr(n, W, "val")
            } else {
                None
            };
            if let Some(id) = id {
                *used.entry(id).or_default() += 1;
            }
        }
    }
    let mut out: Vec<Value> = sheet
        .by_id
        .values()
        .filter(|s| used.contains_key(&s.id) || s.is_default)
        .map(|s| {
            let mut m = Map::new();
            m.insert("id".into(), json!(s.id));
            if s.name != s.id {
                m.insert("name".into(), json!(s.name));
            }
            m.insert("type".into(), json!(s.kind));
            if let Some(b) = &s.based_on {
                m.insert("based_on".into(), json!(b));
            }
            if s.is_default {
                m.insert("default".into(), json!(true));
            }
            if let Some(h) = sheet.heading_level(&s.id) {
                m.insert("heading_level".into(), json!(h));
            }
            m.insert("used".into(), json!(used.get(&s.id).copied().unwrap_or(0)));
            Value::Object(m)
        })
        .collect();
    let unused = sheet.by_id.len() - out.len();
    if unused > 0 {
        out.push(json!({"note": format!("{unused} more style(s) are defined but not used; any paragraph style can be given to insert_paragraph by name")}));
    }
    Ok(out)
}

fn protection(ctx: &ReadCtx) -> Result<Vec<Value>> {
    let mut v = match ctx.engine.protection()? {
        Some(p) => p.to_json(),
        None => json!({"mode": "none", "enforced": false}),
    };
    v["track_revisions"] = json!(ctx.engine.track_revisions_on()?);
    Ok(vec![v])
}

/// Sections of the body: each `w:sectPr` closes one (a paragraph carries
/// it for every section but the last, whose `w:sectPr` ends the body).
fn sections(ctx: &ReadCtx) -> Result<Vec<Value>> {
    let Some(body) = ctx.stories.iter().find(|l| l.story.name == "body") else {
        return Ok(vec![]);
    };
    let doc = &*body.doc;
    let rels = lumeo_core::rels::relationships(&ctx.engine.pkg, &body.story.part)?;
    let story_of = |rid: &str| -> Option<String> {
        let part = rels.iter().find(|r| r.id == rid)?.target_part.clone()?;
        ctx.stories
            .iter()
            .find(|l| l.story.part == part && l.story.host.is_none())
            .map(|l| l.story.name.clone())
    };
    let mut found: Vec<(Option<usize>, lumeo_core::xmltree::NodeId)> = body
        .model
        .paras
        .iter()
        .enumerate()
        .filter_map(|(i, p)| Some((Some(i), doc.path(p.node, W, &["pPr", "sectPr"])?)))
        .collect();
    if let Some(last) = doc.child(body.story.root, W, "sectPr") {
        found.push((None, last));
    }
    Ok(found
        .into_iter()
        .enumerate()
        .map(|(n, (para, sect))| {
            let mut m = Map::new();
            m.insert("section".into(), json!(n + 1));
            m.insert(
                "ends".into(),
                match para {
                    Some(i) => json!(body.address(i)),
                    None => json!("end of the body"),
                },
            );
            if let Some(t) = doc
                .child(sect, W, "type")
                .and_then(|t| doc.attr(t, W, "val"))
            {
                m.insert("break".into(), json!(t));
            }
            if let Some(pg) = doc.child(sect, W, "pgSz") {
                let dim = |a: &str| doc.attr(pg, W, a).unwrap_or_default();
                m.insert(
                    "page_twips".into(),
                    json!(format!("{}x{}", dim("w"), dim("h"))),
                );
                if doc.attr(pg, W, "orient").as_deref() == Some("landscape") {
                    m.insert("landscape".into(), json!(true));
                }
            }
            for (element, key) in [
                ("headerReference", "headers"),
                ("footerReference", "footers"),
            ] {
                let mut refs = Map::new();
                for r in doc.elements(sect).filter(|&r| doc.is(r, W, element)) {
                    let kind = doc.attr(r, W, "type").unwrap_or_else(|| "default".into());
                    let story = doc.attr(r, R, "id").and_then(|id| story_of(&id));
                    refs.insert(kind, json!(story));
                }
                if !refs.is_empty() {
                    m.insert(key.into(), Value::Object(refs));
                }
            }
            Value::Object(m)
        })
        .collect())
}

fn parts(ctx: &ReadCtx) -> Result<Vec<Value>> {
    Ok(ctx
        .engine
        .pkg
        .parts_info()
        .into_iter()
        .filter(|i| i.state != "deleted")
        .map(|i| {
            let mut v = json!({"part": i.name, "bytes": i.size});
            if i.state != "original" {
                v["state"] = json!(i.state);
            }
            v
        })
        .collect())
}

pub(crate) fn explain_part(engine: &DocxEngine, part: &str) -> Result<Value> {
    let graph = lumeo_core::rels::part_graph(&engine.pkg)?;
    let edge = |e: &lumeo_core::rels::Edge, other: Value| json!({"id": e.rel.id, "type": e.rel.short_type(), "part": other});
    let outgoing: Vec<Value> = graph
        .iter()
        .filter(|e| e.source.eq_ignore_ascii_case(part))
        .map(|e| {
            edge(
                e,
                json!(e
                    .rel
                    .target_part
                    .clone()
                    .unwrap_or_else(|| e.rel.target.clone())),
            )
        })
        .collect();
    let incoming: Vec<Value> = graph
        .iter()
        .filter(|e| {
            e.rel
                .target_part
                .as_deref()
                .is_some_and(|t| t.eq_ignore_ascii_case(part))
        })
        .map(|e| edge(e, json!(e.source)))
        .collect();
    let stories: Vec<String> = engine
        .stories()?
        .into_iter()
        .filter(|s| s.part.eq_ignore_ascii_case(part))
        .map(|s| s.name)
        .collect();
    Ok(json!({
        "part": part,
        "bytes": engine.pkg.part(part)?.len(),
        "stories": stories,
        "relationships_in": incoming,
        "relationships_out": outgoing,
    }))
}

fn story_parts(ctx: &ReadCtx) -> Vec<String> {
    let set: BTreeSet<String> = ctx.stories.iter().map(|l| l.story.part.clone()).collect();
    set.into_iter().collect()
}

fn relationship_ids(ctx: &ReadCtx) -> Vec<String> {
    let mut out = vec![];
    for part in story_parts(ctx) {
        let Ok(doc) = ctx.engine.doc(&part) else {
            continue;
        };
        let ids: BTreeSet<String> = lumeo_core::rels::relationships(&ctx.engine.pkg, &part)
            .unwrap_or_default()
            .into_iter()
            .map(|r| r.id)
            .collect();
        for n in doc.descendants(doc.document()) {
            for a in &doc.el(n).attrs {
                if a.ns == R && matches!(a.local(), "id" | "embed" | "link" | "pict" | "href") {
                    let v = a.value();
                    if !v.is_empty() && !ids.contains(&v) {
                        out.push(format!(
                            "{part}: <{}> uses {}=\"{v}\"",
                            doc.el(n).name,
                            a.name
                        ));
                    }
                }
            }
        }
    }
    out
}

fn bookmarks(ctx: &ReadCtx) -> Vec<String> {
    let mut out = vec![];
    let mut names: BTreeMap<String, usize> = BTreeMap::new();
    for part in story_parts(ctx) {
        let Ok(doc) = ctx.engine.doc(&part) else {
            continue;
        };
        let mut starts: BTreeMap<String, usize> = BTreeMap::new();
        let mut ends: BTreeMap<String, usize> = BTreeMap::new();
        for n in crate::story::live_descendants(&doc, doc.document()) {
            let id = || doc.attr(n, W, "id").unwrap_or_default();
            if doc.is(n, W, "bookmarkStart") {
                *starts.entry(id()).or_default() += 1;
                if let Some(name) = doc.attr(n, W, "name") {
                    *names.entry(name).or_default() += 1;
                }
            } else if doc.is(n, W, "bookmarkEnd") {
                *ends.entry(id()).or_default() += 1;
            }
        }
        for (id, n) in &starts {
            if *n > 1 {
                out.push(format!("{part}: bookmark id {id} is used by {n} bookmarks"));
            }
            if !ends.contains_key(id) {
                out.push(format!("{part}: bookmark id {id} starts but never ends"));
            }
        }
        for id in ends.keys() {
            if !starts.contains_key(id) {
                out.push(format!("{part}: bookmark id {id} ends but never starts"));
            }
        }
    }
    for (name, n) in names {
        if n > 1 && name != "_GoBack" {
            out.push(format!("bookmark name '{name}' is used {n} times"));
        }
    }
    out
}
