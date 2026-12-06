//! Authoring: new content, and content brought in from another document.
//!
//! | op                     | what it does                                         |
//! |------------------------|------------------------------------------------------|
//! | `insert_blocks`        | headings, paragraphs, lists, tables, page breaks     |
//! | `insert_from`          | blocks copied from another document, with what they depend on |
//! | `set_header` / `set_footer` | write a header or footer                        |
//! | `copy_headers_footers` | take the headers and footers of another document     |
//!
//! The files under `authoring/`:
//! - `build.rs`     blocks from their JSON description
//! - `slot.rs`      where blocks go (`after` / `before` / `at`)
//! - `numbering.rs` list definitions for new lists
//! - `notes.rs`     built-in styles, footnotes, endnotes and comments that
//!   new content needs
//! - `import.rs`    copying between documents: styles, numbering, pictures,
//!   links, notes, comments, bookmarks, ids
//! - `headers.rs`   header and footer parts and the section references
//! - `pkg.rs`       relationships, new parts, content types
//! - `xmlcopy.rs`   copying XML between trees with their namespaces
//!
//! A new, empty document is `crate::blank` (used by `lumeo-docx new`).

mod build;
mod headers;
mod import;
mod notes;
mod numbering;
mod pkg;
mod slot;
mod xmlcopy;

use super::{EditKind, OpCtx, OpSpec};
use crate::anchor::clip;
use crate::edit::IdAlloc;
use crate::model::{story_paragraphs, tables};
use crate::track::Track;
use crate::DocxEngine;
use build::{Builder, Built};
use lumeo_core::xmltree::NodeId;
use lumeo_core::Result;
use notes::Side;
use serde_json::{json, Value};
use slot::{Placed, Slot};

pub(super) const OPS: &[OpSpec] = &[
    OpSpec {
        name: "insert_blocks",
        required: &["blocks"],
        optional: &["after", "before", "at", "track"],
        kind: EditKind::Content,
        run: insert_blocks,
        example: r#"{"op":"insert_blocks","after":{"text":"Garden layout"},"blocks":[{"type":"heading","level":2,"runs":[{"text":"Planting","bold":true},{"text":" calendar","italic":true}]},"Sow after the last frost.",{"type":"list","kind":"number","items":["Prepare the beds",{"text":"Choose the seeds","sublist":{"kind":"bullet","items":["Beans","Squash"]}}]},{"type":"table","rows":[["Crop","Month"],["Peas","March"]],"header":true}]}"#,
        note: "Where: exactly one of after / before (a paragraph as an anchor or address, or a table \"t2\") or at (\"start\" | \"end\" of the body, \"header1/end\" for another story; in a story that holds only an empty paragraph the blocks take its place). Blocks, in order: a string (a paragraph); {type: heading, level: 1-9, text | runs}; {type: title}; {type: paragraph, text | runs, style?, align?}; {type: list, kind: number | bullet, items: [string | {text | runs, sublist: {kind?, items}}]}; {type: table, rows: [[cell, ...], ...], header?: true, style?, widths?: [twips per column]}; {type: page_break}. runs: [{text, bold?, italic?, underline?, link?: URL or \"#bookmark\", footnote?: \"note text\", endnote?, comment?: {text, author, initials?, date?}, field?: \"PAGE\"}] (a string is a plain run). Looks native: headings use the document's heading styles, a list gets real numbering (a new list on the definition the document's own lists use, else a new definition; a sublist of the other kind gets its own), a table takes the table style the document's tables use (else Table Grid) and the width of the text column; plain paragraphs copy the formatting of the anchor paragraph when it is body text (after a heading: the style that follows it); a built-in style the document lacks is added. \"track\" records everything as tracked insertions. Paragraph ids after the insertion shift.",
    },
    OpSpec {
        name: "insert_from",
        required: &["source"],
        optional: &["range", "after", "before", "at", "styles", "break", "track"],
        kind: EditKind::Content,
        run: import::insert_from,
        example: r#"{"op":"insert_from","source":"recipes.docx","range":{"from":{"text":"Soups"},"to":{"text":"Desserts"},"inclusive":false},"after":{"text":"Menu ideas"},"styles":"source"}"#,
        note: "Copies blocks from another .docx (\"source\": its path, relative to the working directory) into this document. range (in the source): omitted = the whole body; an address \"p3-p9\" | \"p4\" | \"t2\"; {from, to, inclusive} (two anchors in the source; inclusive false leaves both end paragraphs out); {section: \"Heading text\"} (the heading and everything under it). Where: one of after / before / at, as for insert_blocks. break: \"page\" starts the copy on a new page. What comes along, renumbered so nothing collides: styles, list numbering (as new lists), pictures and other embedded parts, hyperlinks, footnotes and endnotes, comments, bookmarks (renamed on a name collision, with the REF fields and internal links inside the copy following), content-control and revision ids. styles: \"target\" (default: a style both documents define takes this document's definition; the receipt warns when the two differ) or \"source\" (a style defined differently in the source is imported under a new name so the copy keeps its look); styles this document lacks are always imported. Pending tracked changes in the copied range are carried as they are. Not carried, and said in the receipt: section breaks and their headers (use copy_headers_footers), data bindings of content controls, comment threading. \"track\" records the insertion as a tracked change.",
    },
    OpSpec {
        name: "set_header",
        required: &[],
        optional: &["text", "runs", "blocks", "align", "type", "section"],
        kind: EditKind::Content,
        run: headers::set_header,
        example: r#"{"op":"set_header","text":"Harbour Rowing Club","align":"right"}"#,
        note: "Writes a header: one of text / runs (one paragraph; runs as in insert_blocks, with {\"field\": \"PAGE\"} for a live page number) or blocks (as in insert_blocks). align: left | center | right. type: default (every page; the default), first (first page of the section: switches on \"different first page\") or even (even pages: switches on \"different odd and even pages\" for the whole document). section: a section number (read FILE sections); omitted = the whole document. What the header held before is replaced; a header part no section uses any more is removed.",
    },
    OpSpec {
        name: "set_footer",
        required: &[],
        optional: &["text", "runs", "blocks", "align", "type", "section"],
        kind: EditKind::Content,
        run: headers::set_footer,
        example: r#"{"op":"set_footer","runs":[{"text":"Page "},{"field":"PAGE"},{"text":" of "},{"field":"NUMPAGES"}],"align":"center"}"#,
        note: "Writes a footer; same fields and rules as set_header. A live page number is the run {\"field\": \"PAGE\"}; the page count is {\"field\": \"NUMPAGES\"}.",
    },
    OpSpec {
        name: "copy_headers_footers",
        required: &["source"],
        optional: &["section", "to"],
        kind: EditKind::Content,
        run: headers::copy_headers_footers,
        example: r#"{"op":"copy_headers_footers","source":"club-template.docx"}"#,
        note: "Takes the letterhead of another .docx: the headers and footers of one of its sections (\"section\": a section number of the source, default 1) with their pictures, links, fields and styles, and uses them in this document (\"to\": a section number here; omitted = every section). The first-page and even-page variants come along with the settings that switch them on (different first page; different odd and even pages); a variant the source does not have is removed here. Headers and footers no section uses any more are removed. The page size and margins of this document are kept.",
    },
];

/// Report inserted blocks: one item per block with its new address, the
/// ids that shifted, and what changed outside the story.
#[allow(clippy::too_many_arguments)]
fn report(
    engine: &DocxEngine,
    ctx: &mut OpCtx,
    slot: &Slot,
    built: &[Built],
    placed: &Placed,
    revisions: &[u64],
    sides: &[Side],
    before: usize,
) -> Result<()> {
    let story = &slot.story;
    let doc = engine.doc(&story.part)?;
    let total = story_paragraphs(&doc, story.root).len();
    let mut first: Option<usize> = None;
    let mut last = 0usize;
    const SHOWN: usize = 40;
    for (i, b) in built.iter().enumerate() {
        let Some(span) = slot::span(&doc, story, b.node) else {
            continue;
        };
        first = Some(first.map_or(span.0, |f| f.min(span.0)));
        last = last.max(span.1);
        if i < SHOWN {
            let mut after = json!(clip(&b.text, 120));
            if !revisions.is_empty() {
                after = json!({"text": clip(&b.text, 120), "tracked": true});
            }
            ctx.requested(slot::address(story, span), b.what, None, Some(after));
        }
    }
    if built.len() > SHOWN {
        ctx.requested(
            story.name.clone(),
            "blocks",
            None,
            Some(json!(format!(
                "{} more block(s) inserted after those listed",
                built.len() - SHOWN
            ))),
        );
    }
    if !revisions.is_empty() {
        ctx.side_effect(
            story.name.clone(),
            "revisions",
            None,
            Some(json!({"count": revisions.len(), "first": revisions.first(), "last": revisions.last()})),
        );
    }
    if placed.replaced_blank {
        ctx.side_effect(
            story.name.clone(),
            "paragraph",
            Some(json!("")),
            Some(json!(
                "the empty paragraph the story held was replaced by the new content"
            )),
        );
    }
    if placed.separators > 0 {
        ctx.side_effect(
            story.name.clone(),
            "paragraph",
            None,
            Some(json!(format!(
                "{} empty paragraph(s) added: Word needs a paragraph between two tables and after a table that ends its container",
                placed.separators
            ))),
        );
    }
    for s in sides {
        ctx.side_effect(s.location.clone(), s.what, None, Some(json!(s.detail)));
    }
    let shift = total as i64 - before as i64;
    if placed.separator_after {
        last += 1;
    }
    if first.is_some() && shift != 0 && last + 1 < total {
        let range = |a: i64, b: i64| {
            if a == b {
                format!("p{a}")
            } else {
                format!("p{a}-p{b}")
            }
        };
        let now = range(last as i64 + 2, total as i64);
        ctx.shifted(
            format!("{}/{now}", story.name),
            "paragraph_ids",
            Some(json!(range(last as i64 + 2 - shift, total as i64 - shift))),
            Some(json!(now)),
        );
    }
    // tables after a new table have new numbers
    let all = tables(&doc, story.root);
    let new_tables: Vec<usize> = all
        .iter()
        .enumerate()
        .filter(|(_, t)| built.iter().any(|b| b.node == **t))
        .map(|(i, _)| i)
        .collect();
    if let Some(&last_new) = new_tables.last() {
        if last_new + 1 < all.len() {
            let range = |a: usize, b: usize| {
                if a == b {
                    format!("t{a}")
                } else {
                    format!("t{a}-t{b}")
                }
            };
            let now = range(last_new + 2, all.len());
            ctx.shifted(
                format!("{}/{now}", story.name),
                "table_ids",
                Some(json!(range(
                    last_new + 2 - new_tables.len(),
                    all.len() - new_tables.len()
                ))),
                Some(json!(now)),
            );
        }
    }
    Ok(())
}

/// Paragraphs of a story before an insertion, to tell what shifted.
fn counts(engine: &DocxEngine, slot: &Slot) -> Result<usize> {
    let doc = engine.doc(&slot.story.part)?;
    Ok(story_paragraphs(&doc, slot.story.root).len())
}

/// Mark blocks as tracked insertions when the op carries `track`.
fn track_blocks(
    engine: &mut DocxEngine,
    part: &str,
    nodes: &[NodeId],
    track: &Option<Track>,
) -> Result<Vec<u64>> {
    let mut revisions = vec![];
    if let Some(t) = track {
        let mut ids = IdAlloc::start(engine)?;
        let doc = engine.doc_mut(part)?;
        for &n in nodes {
            build::mark_inserted(doc, n, t, &mut ids, &mut revisions);
        }
        ids.finish(engine);
    }
    Ok(revisions)
}

fn insert_blocks(engine: &mut DocxEngine, op: &Value, ctx: &mut OpCtx) -> Result<()> {
    let specs = build::parse_blocks(&op["blocks"], "blocks")?;
    let track = Track::parse(op)?;
    let slot = slot::resolve(engine, op, "insert_blocks")?;
    let before = counts(engine, &slot)?;
    let mut b = Builder::for_slot(engine, &slot)?;
    let built = b.build(engine, slot.parent, &specs, "blocks")?;
    let nodes: Vec<NodeId> = built.iter().map(|x| x.node).collect();
    let revisions = track_blocks(engine, &b.part, &nodes, &track)?;
    let placed = slot::place(engine.doc_mut(&b.part)?, &slot, &nodes);
    report(
        engine, ctx, &slot, &built, &placed, &revisions, &b.notes, before,
    )
}
