//! What leaves the document with content a review decision removed: the
//! comments and notes whose reference mark was in that content.
//!
//! Word deletes a comment when the text holding its reference is deleted,
//! and a footnote or endnote when its reference is. A reply goes with the
//! comment it answers. A comment or note that is still referenced somewhere
//! else in the document stays.

use super::resolve::Outcome;
use crate::anchor::clip;
use crate::names::{W, W14, W15, W16CEX, W16CID};
use crate::ops::OpCtx;
use crate::read::revisions::text_of;
use crate::DocxEngine;
use lumeo_core::xmltree::NodeId;
use lumeo_core::Result;
use serde_json::json;
use std::collections::BTreeSet;

fn story_parts(engine: &DocxEngine) -> Result<Vec<String>> {
    let mut parts: Vec<String> = engine.stories()?.into_iter().map(|s| s.part).collect();
    parts.sort();
    parts.dedup();
    Ok(parts)
}

/// Ids still referenced by a `w:{element}` somewhere in the stories.
fn referenced(engine: &DocxEngine, element: &str) -> Result<BTreeSet<String>> {
    let mut out = BTreeSet::new();
    for part in story_parts(engine)? {
        let doc = engine.doc(&part)?;
        for n in crate::story::live_descendants(&doc, doc.document()) {
            if doc.is(n, W, element) {
                if let Some(id) = doc.attr(n, W, "id") {
                    out.insert(id);
                }
            }
        }
    }
    Ok(out)
}

/// Remove the notes and comments whose references went with removed
/// content, and record each in the receipt.
pub(super) fn remove_dependents(
    engine: &mut DocxEngine,
    out: &mut Outcome,
    ctx: &mut OpCtx,
) -> Result<()> {
    for (rel, element, reference) in [
        ("footnotes", "footnote", "footnoteReference"),
        ("endnotes", "endnote", "endnoteReference"),
    ] {
        let wanted = if element == "footnote" {
            std::mem::take(&mut out.footnotes)
        } else {
            std::mem::take(&mut out.endnotes)
        };
        if wanted.is_empty() {
            continue;
        }
        let still = referenced(engine, reference)?;
        let Some(part) = engine.main_related(rel) else {
            continue;
        };
        let doc = engine.doc_mut(&part)?;
        for n in doc.elements(doc.root()).collect::<Vec<_>>() {
            let Some(id) = doc.attr(n, W, "id").filter(|_| doc.is(n, W, element)) else {
                continue;
            };
            if !wanted.contains(&id) || still.contains(&id) {
                continue;
            }
            // a comment anchored in the note goes with it
            for d in doc.descendants(n) {
                if doc.is(d, W, "commentReference") {
                    if let Some(c) = doc.attr(d, W, "id") {
                        out.comments.insert(c);
                    }
                }
            }
            let text = text_of(doc, n);
            doc.detach(n);
            ctx.side_effect(
                format!("{element}:{id}"),
                &format!("{element}_removed"),
                Some(json!(clip(text.trim(), 120))),
                None,
            );
        }
    }
    remove_comments(engine, std::mem::take(&mut out.comments), ctx)
}

fn remove_comments(
    engine: &mut DocxEngine,
    wanted: BTreeSet<String>,
    ctx: &mut OpCtx,
) -> Result<()> {
    if wanted.is_empty() {
        return Ok(());
    }
    let still = referenced(engine, "commentReference")?;
    let mut ids: BTreeSet<String> = wanted.into_iter().filter(|i| !still.contains(i)).collect();
    let Some(part) = engine.main_related("comments") else {
        return Ok(());
    };
    // comment id <-> the paragraph id that names it in the other comment parts
    let para_ids: Vec<(String, String)> = {
        let doc = engine.doc(&part)?;
        doc.elements(doc.root())
            .filter(|&c| doc.is(c, W, "comment"))
            .filter_map(|c| {
                let last = doc
                    .descendants(c)
                    .into_iter()
                    .rfind(|&p| doc.is(p, W, "p"))?;
                Some((doc.attr(c, W, "id")?, doc.attr(last, W14, "paraId")?))
            })
            .collect()
    };
    // replies go with the comment they answer
    let extended = engine.main_related("commentsExtended");
    if let Some(ext) = &extended {
        let doc = engine.doc(ext)?;
        let links: Vec<(String, String)> = doc
            .elements(doc.root())
            .filter(|&e| doc.is(e, W15, "commentEx"))
            .filter_map(|e| {
                Some((
                    doc.attr(e, W15, "paraId")?,
                    doc.attr(e, W15, "paraIdParent")?,
                ))
            })
            .collect();
        loop {
            let gone: BTreeSet<&String> = para_ids
                .iter()
                .filter(|(id, _)| ids.contains(id))
                .map(|(_, p)| p)
                .collect();
            let replies: Vec<String> = links
                .iter()
                .filter(|(_, parent)| gone.contains(parent))
                .filter_map(|(child, _)| para_ids.iter().find(|(_, p)| p == child))
                .map(|(id, _)| id.clone())
                .filter(|id| !ids.contains(id))
                .collect();
            if replies.is_empty() {
                break;
            }
            ids.extend(replies);
        }
    }
    if ids.is_empty() {
        return Ok(());
    }
    let gone_paras: BTreeSet<String> = para_ids
        .iter()
        .filter(|(id, _)| ids.contains(id))
        .map(|(_, p)| p.clone())
        .collect();

    let doc = engine.doc_mut(&part)?;
    for c in doc.elements(doc.root()).collect::<Vec<_>>() {
        let Some(id) = doc.attr(c, W, "id").filter(|_| doc.is(c, W, "comment")) else {
            continue;
        };
        if !ids.contains(&id) {
            continue;
        }
        let before = json!({
            "author": doc.attr(c, W, "author").unwrap_or_default(),
            "text": clip(text_of(doc, c).trim(), 120),
        });
        doc.detach(c);
        ctx.side_effect(
            format!("comment:{id}"),
            "comment_removed",
            Some(before),
            None,
        );
    }
    if let Some(ext) = &extended {
        let doc = engine.doc_mut(ext)?;
        for e in doc.elements(doc.root()).collect::<Vec<_>>() {
            if doc
                .attr(e, W15, "paraId")
                .is_some_and(|p| gone_paras.contains(&p))
            {
                doc.detach(e);
            }
        }
    }
    let mut durable: BTreeSet<String> = BTreeSet::new();
    if let Some(p) = engine.main_related("commentsIds") {
        let doc = engine.doc_mut(&p)?;
        for e in doc.elements(doc.root()).collect::<Vec<_>>() {
            if doc
                .attr(e, W16CID, "paraId")
                .is_some_and(|p| gone_paras.contains(&p))
            {
                if let Some(d) = doc.attr(e, W16CID, "durableId") {
                    durable.insert(d);
                }
                doc.detach(e);
            }
        }
    }
    if let Some(p) = engine.main_related("commentsExtensible") {
        let doc = engine.doc_mut(&p)?;
        for e in doc.elements(doc.root()).collect::<Vec<_>>() {
            if doc
                .attr(e, W16CEX, "durableId")
                .is_some_and(|d| durable.contains(&d))
            {
                doc.detach(e);
            }
        }
    }
    // the anchors of the removed comments, wherever they are
    for part in story_parts(engine)? {
        let found: Vec<NodeId> = {
            let doc = engine.doc(&part)?;
            doc.descendants(doc.document())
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
            // the run that holds nothing but the reference mark goes with it
            let run = doc.parent(n).filter(|&r| {
                doc.is(r, W, "r") && doc.elements(r).all(|c| c == n || doc.is(c, W, "rPr"))
            });
            doc.detach(run.unwrap_or(n));
        }
    }
    Ok(())
}
