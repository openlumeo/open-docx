//! `replace_text`: change words where they stand.

use super::{EditKind, OpCtx, OpSpec};
use crate::anchor::{clip, Anchor, Hit, Search};
use crate::edit::{replace_range, IdAlloc, SAME_AUTHOR};
use crate::model::{StoryModel, View};
use crate::track::Track;
use crate::{invalid, DocxEngine};
use lumeo_core::{FixOption, Result};
use serde_json::{json, Value};

pub(super) const OPS: &[OpSpec] = &[OpSpec {
    name: "replace_text",
    required: &["target", "with"],
    optional: &["all", "track"],
    kind: EditKind::Content,
    run: replace_text,
    example: r#"{"op":"replace_text","target":{"text":"three weeks","in":"Borrowing"},"with":"four weeks"}"#,
    note: "target is an anchor naming one occurrence; with \"all\": true every occurrence in the anchor's scope is replaced (no story/in/paragraph = the whole document: body, headers, footers, text boxes, footnotes, endnotes, comments, content controls). Matching is exact unless target.match is \"normalized\". Only the characters that differ are rewritten, so the rest of the phrase keeps its runs, formatting, bookmarks and hyperlink; the new characters take the formatting of the first character they replace. Pending deleted text is never matched. Inside someone's pending insertion an untracked replace edits the inserted text in place. \"track\" records a deletion plus an insertion (whole words). A tracked edit inside the same author's own pending insertion is refused, because Word edits its own insertion in place: send it untracked, or with track.separate_revision true when the correction must be a revision that can be accepted or rejected on its own. \"with\": \"\" deletes the text.",
}];

fn replace_text(engine: &mut DocxEngine, op: &Value, ctx: &mut OpCtx) -> Result<()> {
    let anchor = Anchor::parse(&op["target"], "target")?;
    let with = op["with"]
        .as_str()
        .ok_or_else(|| invalid("\"with\" must be a string (\"\" deletes the text)").at("with"))?;
    let all = match op.get("all") {
        None | Some(Value::Null) => false,
        Some(Value::Bool(b)) => *b,
        Some(other) => {
            return Err(invalid(format!("\"all\" must be true or false, got {other}")).at("all"))
        }
    };
    let track = Track::parse(op)?;
    let Some(needle) = anchor.text.clone() else {
        return Err(invalid(
            "\"target\" needs the text to replace: {\"text\": \"old words\", \"in\": \"Heading\"} (an address alone names a paragraph, not words)",
        )
        .at("target"));
    };
    let (search, hits): (Search, Vec<Hit>) = if all {
        if anchor.occurrence.is_some() {
            return Err(invalid(
                "\"all\": true replaces every occurrence in the scope; drop target.occurrence, or drop \"all\" to replace only that one",
            )
            .at("all"));
        }
        let s = engine.search(&anchor, View::Current, "target")?;
        if s.hits.is_empty() {
            return Err(engine.not_found_refusal(&anchor, op, "target"));
        }
        let hits = s.hits.clone();
        (s, hits)
    } else {
        let (s, hit) = engine.resolve_text(&anchor, op, "target")?;
        (s, vec![hit])
    };

    let mut ids = match &track {
        Some(_) => Some(IdAlloc::start(engine)?),
        None => None,
    };
    let mut changed = 0usize;
    // per story, in document order (so revision ids ascend through the text)
    for (si, loaded) in search.stories.iter().enumerate() {
        let mut mine: Vec<&Hit> = hits.iter().filter(|h| h.story == si).collect();
        if mine.is_empty() {
            continue;
        }
        mine.sort_by_key(|h| (h.para, h.start));
        let doc = engine.doc_mut(&loaded.story.part)?;
        let mut model: Option<StoryModel> = None;
        // how far earlier replacements in the same paragraph moved the text
        let (mut shifted_para, mut shift) = (usize::MAX, 0isize);
        for (n, h) in mine.iter().enumerate() {
            if h.para != shifted_para {
                (shifted_para, shift) = (h.para, 0);
            }
            let (start, end) = (
                (h.start as isize + shift) as usize,
                (h.end as isize + shift) as usize,
            );
            let m = model.as_ref().unwrap_or(&loaded.model);
            let tracking = match (&track, ids.as_mut()) {
                (Some(t), Some(i)) => Some((t, i)),
                _ => None,
            };
            let done = replace_range(doc, m, h.para, start, end, with, tracking).map_err(|r| {
                let at = loaded.address(h.para);
                let mut r = r;
                r.why = format!("{at}: {}", r.why);
                if r.location.as_deref() == Some(SAME_AUTHOR) {
                    let mut untracked = op.clone();
                    if let Some(o) = untracked.as_object_mut() {
                        o.remove("track");
                    }
                    r = r.with_option(FixOption::ops(
                        "Edit the pending insertion in place, without a new revision",
                        vec![untracked],
                    ));
                    let mut separate = op.clone();
                    separate["track"]["separate_revision"] = json!(true);
                    r = r.with_option(FixOption::ops(
                        "Record the correction as a revision of its own, inside the pending insertion",
                        vec![separate],
                    ));
                }
                r.at("target")
            })?;
            if done.removed.is_empty() && done.inserted.is_empty() {
                continue;
            }
            changed += 1;
            let at = loaded.address(h.para);
            let before = &loaded.model.paras[h.para].text(View::Current)[h.start..h.end];
            if track.is_some() {
                ctx.requested(
                    at.clone(),
                    "tracked_text",
                    Some(json!(before)),
                    Some(json!({"text": with, "revisions": done.revision_ids})),
                );
            } else {
                ctx.requested(at.clone(), "text", Some(json!(before)), Some(json!(with)));
            }
            for note in done.notes {
                ctx.warn(format!("{at}: {note}"));
            }
            shift += with.len() as isize - (h.end - h.start) as isize;
            // the next match in the same paragraph needs the new run layout
            if mine.get(n + 1).is_some_and(|next| next.para == h.para) {
                model
                    .get_or_insert_with(|| loaded.model.clone())
                    .rebuild_para(doc, h.para);
            }
        }
    }
    if let Some(i) = ids {
        i.finish(engine);
    }
    if changed == 0 {
        return Err(invalid(format!(
            "nothing to change: every match of '{}' already reads '{}'",
            clip(&needle, 60),
            clip(with, 60)
        ))
        .at("with"));
    }
    Ok(())
}
