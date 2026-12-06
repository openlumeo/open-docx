//! Captions, cross-references and bookmarks.
//!
//! A caption is a paragraph in the Caption style: a label ("Figure"), a
//! `SEQ` field that numbers it, and a description. A cross-reference is a
//! `REF` (or `PAGEREF`) field that points at a bookmark; to refer to a
//! caption, a hidden `_Ref` bookmark is put around its label and number,
//! as Word does.

use super::fields::{field_runs, find_bookmark, no_bookmark, put_inline};
use super::parts::{after_ppr, child, child_val, el, required_text, text_field};
use super::place::{marker_after, marker_before, Cursor, Spot};
use crate::anchor::{clip, parse_address, Anchor, Loaded, Place, Resolved};
use crate::edit::{new_run, IdAlloc};
use crate::model::{Field, ItemKind, StoryModel, View};
use crate::names::W;
use crate::normalize::fold;
use crate::ops::paragraphs::mark_paragraph;
use crate::ops::OpCtx;
use crate::read::review::bookmark_facts;
use crate::track::{new_revision, Track};
use crate::{invalid, refuse, unsupported, DocxEngine};
use lumeo_core::xmltree::{NodeId, XmlDoc};
use lumeo_core::{FixOption, RefusalKind, Result};
use serde_json::{json, Value};

const STYLE_CAPTION: &str = r#"<w:style w:type="paragraph" w:styleId="Caption"><w:name w:val="caption"/><w:basedOn w:val="{base}"/><w:next w:val="{base}"/><w:uiPriority w:val="35"/><w:unhideWhenUsed/><w:qFormat/><w:pPr><w:spacing w:after="200" w:line="240" w:lineRule="auto"/></w:pPr><w:rPr><w:i/><w:iCs/><w:color w:val="44546A"/><w:sz w:val="18"/><w:szCs w:val="18"/></w:rPr></w:style>"#;

// ---------------------------------------------------------------- SEQ numbering

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Step {
    Next,
    Repeat,
    Reset(i64),
}

struct Seq {
    /// Index into the story's fields.
    field: usize,
    step: Step,
    /// The number is written in plain digits (`\* ARABIC` or no format).
    arabic: bool,
    /// `\s`: the count restarts at headings; not followed here.
    by_heading: bool,
}

/// The parts of a `SEQ` instruction for sequence `ident`.
fn parse_seq(field: usize, f: &Field, ident: &str) -> Option<Seq> {
    if f.kind() != "SEQ" {
        return None;
    }
    let tokens: Vec<&str> = f.instr.split_whitespace().collect();
    if !tokens.get(1)?.eq_ignore_ascii_case(ident) {
        return None;
    }
    let mut seq = Seq {
        field,
        step: Step::Next,
        arabic: true,
        by_heading: false,
    };
    let mut i = 2;
    while i < tokens.len() {
        let t = tokens[i].to_ascii_lowercase();
        if t == "\\c" {
            seq.step = Step::Repeat;
        } else if let Some(rest) = t.strip_prefix("\\r") {
            let n = if rest.is_empty() {
                i += 1;
                tokens.get(i).and_then(|n| n.parse().ok())
            } else {
                rest.parse().ok()
            };
            seq.step = Step::Reset(n.unwrap_or(1));
        } else if t.starts_with("\\s") {
            seq.by_heading = true;
        } else if t == "\\*" {
            i += 1;
            seq.arabic = tokens.get(i).is_none_or(|f| {
                matches!(f.to_ascii_uppercase().as_str(), "ARABIC" | "MERGEFORMAT")
            });
        }
        i += 1;
    }
    Some(seq)
}

fn advance(n: i64, step: Step) -> i64 {
    match step {
        Step::Next => n + 1,
        Step::Repeat => n,
        Step::Reset(k) => k,
    }
}

// ---------------------------------------------------------------- add_caption

/// The block a caption goes with: its node, the story and the paragraph
/// indices it spans.
struct Block {
    loaded: Loaded,
    node: NodeId,
    first: usize,
    last: usize,
    table: bool,
}

fn caption_target(engine: &DocxEngine, op: &Value) -> Result<Block> {
    if let Some(s) = op["target"].as_str() {
        if let Some(addr) = parse_address(s) {
            if let Some(Place::Table(steps)) = &addr.place {
                if steps.last().is_some_and(|s| s.0 == 't') {
                    let story = addr.story.clone().unwrap_or_else(|| "body".to_string());
                    let loaded = engine.load(Some(&story))?.remove(0);
                    let place = addr.place.clone().expect("checked");
                    let resolved = loaded.resolve(&place, s)?;
                    let Resolved::Table(node) = resolved else {
                        return Err(invalid(format!("'{s}' is not a table")).at("target"));
                    };
                    let paras = loaded.paras_of(&resolved);
                    let (Some(&first), Some(&last)) = (paras.first(), paras.last()) else {
                        return Err(unsupported(format!("table {s} has no cell to count from"))
                            .at("target"));
                    };
                    return Ok(Block {
                        loaded,
                        node,
                        first,
                        last,
                        table: true,
                    });
                }
            }
        }
    }
    let anchor = Anchor::parse(&op["target"], "target")?;
    let (loaded, para) = engine.resolve_paragraph(&anchor, op, "target")?;
    let node = loaded.model.paras[para].node;
    Ok(Block {
        loaded,
        node,
        first: para,
        last: para,
        table: false,
    })
}

/// Rewrite the stored number of a `SEQ` field when it is one plain text
/// node; otherwise mark the field dirty so Word renumbers it.
fn restore_number(doc: &mut XmlDoc, model: &StoryModel, field: usize, number: i64) {
    let f = &model.fields[field];
    let pm = &model.paras[f.para];
    let texts: Vec<NodeId> = pm
        .items
        .iter()
        .filter(|it| it.ctx.field == Some(field as u32) && it.visible(View::Current))
        .filter(|it| it.kind == ItemKind::Text)
        .map(|it| it.node)
        .collect();
    match texts.as_slice() {
        [one] if doc.own_text(*one).trim() == f.result.trim() => {
            doc.set_text(*one, &number.to_string());
        }
        _ => {
            if let Some(n) = f.begin.or(f.simple) {
                doc.set_attr(n, W, "dirty", "w", "true");
            }
        }
    }
}

pub(super) fn add_caption(engine: &mut DocxEngine, op: &Value, ctx: &mut OpCtx) -> Result<()> {
    let label = required_text(op, "label")?.trim().to_string();
    if !label
        .chars()
        .all(|c| c.is_alphanumeric() || c == ' ' || c == '_')
    {
        return Err(invalid(format!(
            "\"label\" is the caption's label, e.g. Figure, Table or Equation (letters, digits, spaces); got \"{label}\""
        ))
        .at("label"));
    }
    let ident = label.replace(' ', "_");
    let text = text_field(op, "text")?
        .map(str::trim)
        .filter(|t| !t.is_empty());
    let separator = text_field(op, "separator")?.unwrap_or(": ");
    let track = Track::parse(op)?;
    let block = caption_target(engine, op)?;
    let below = match text_field(op, "position")? {
        None => !block.table,
        Some("below") => true,
        Some("above") => false,
        Some(other) => {
            return Err(invalid(format!(
                "\"position\" must be \"above\" or \"below\", got \"{other}\""
            ))
            .at("position"))
        }
    };
    let style = engine.ensure_style(ctx, "caption", "paragraph", "Caption", STYLE_CAPTION)?;
    let loaded = &block.loaded;
    // the index the caption paragraph will have
    let pos = if below { block.last + 1 } else { block.first };
    let seqs: Vec<Seq> = loaded
        .model
        .fields
        .iter()
        .enumerate()
        .filter_map(|(i, f)| parse_seq(i, f, &ident))
        .collect();
    let follows_headings = seqs.iter().any(|s| s.by_heading);
    let mut n = 0i64;
    for s in seqs
        .iter()
        .filter(|s| loaded.model.fields[s.field].para < pos)
    {
        n = advance(n, s.step);
    }
    let number = n + 1;

    let part = loaded.story.part.clone();
    let mut ids = match &track {
        Some(_) => Some(IdAlloc::start(engine)?),
        None => None,
    };
    let doc = engine.doc_mut(&part)?;
    let p = el(doc, block.node, "p");
    if let Some(style) = &style {
        let ppr = child(doc, p, "pPr");
        child_val(doc, ppr, "pStyle", style);
    }
    let mut runs = vec![new_run(doc, p, None, &format!("{label} "))];
    let shown = if follows_headings {
        String::new()
    } else {
        number.to_string()
    };
    runs.extend(field_runs(
        doc,
        p,
        None,
        &format!("SEQ {ident} \\* ARABIC"),
        &shown,
    ));
    if let Some(t) = text {
        runs.push(new_run(doc, p, None, &format!("{separator}{t}")));
    }
    for &r in &runs {
        doc.append(p, r);
    }
    let mut revisions = vec![];
    if let (Some(t), Some(ids)) = (&track, ids.as_mut()) {
        let (mark, id) = (ids.take(), ids.take());
        revisions = vec![mark, id];
        mark_paragraph(doc, p, "ins", mark, t);
        let ins = new_revision(doc, p, "ins", id, t);
        doc.wrap(runs[0], *runs.last().expect("runs"), ins);
    }
    if below {
        doc.insert_after(block.node, p);
    } else {
        doc.insert_before(block.node, p);
    }
    // the captions after it move up by one
    let mut renumbered: Vec<(String, String, String)> = vec![];
    if follows_headings {
        ctx.warn(format!(
            "the {label} captions of this document restart their numbering at headings (SEQ \\s), which is not computed here: the new caption has no stored number until Word updates its fields"
        ));
    } else {
        let mut cur = number;
        for s in seqs
            .iter()
            .filter(|s| loaded.model.fields[s.field].para >= pos)
        {
            cur = advance(cur, s.step);
            let f = &loaded.model.fields[s.field];
            if matches!(s.step, Step::Reset(_)) {
                break;
            }
            if !s.arabic || f.result.trim() == cur.to_string() {
                continue;
            }
            restore_number(doc, &loaded.model, s.field, cur);
            renumbered.push((
                // its paragraph moved down by the new one
                format!("{}/p{}", loaded.story.name, f.para + 2),
                f.result.trim().to_string(),
                cur.to_string(),
            ));
        }
    }
    if let Some(i) = ids {
        i.finish(engine);
    }
    let caption = format!(
        "{label} {shown}{}",
        text.map(|t| format!("{separator}{t}")).unwrap_or_default()
    );
    let story = &loaded.story.name;
    let total = loaded.model.paras.len();
    let mut after = json!({"text": caption, "label": label, "number": number});
    if track.is_some() {
        after["revisions"] = json!(revisions);
    }
    ctx.requested(
        format!("{story}/p{}", pos + 1),
        "caption",
        None,
        Some(after),
    );
    if pos < total {
        ctx.shifted(
            format!("{story}/p{}-p{}", pos + 2, total + 1),
            "paragraph_ids",
            Some(json!(format!("p{}-p{}", pos + 1, total))),
            Some(json!(format!("p{}-p{}", pos + 2, total + 1))),
        );
    }
    let any = !renumbered.is_empty();
    for (at, before, now) in renumbered {
        ctx.side_effect(at, "caption_number", Some(json!(before)), Some(json!(now)));
    }
    if any {
        ctx.warn(format!(
            "later {label} captions were renumbered; cross-references to them still show the old numbers until Word updates the fields (update_fields_on_open asks it to)"
        ));
    }
    Ok(())
}

// ---------------------------------------------------------------- bookmarks

/// Why a name cannot be a bookmark name, if it cannot.
fn bad_bookmark_name(name: &str) -> Option<&'static str> {
    let mut chars = name.chars();
    match chars.next() {
        None => return Some("it is empty"),
        Some(c) if !(c.is_alphabetic() || c == '_') => return Some("it must start with a letter"),
        _ => {}
    }
    if name.chars().count() > 40 {
        return Some("it is longer than 40 characters");
    }
    if !name.chars().all(|c| c.is_alphanumeric() || c == '_') {
        return Some("it may hold letters, digits and underscores only (no spaces)");
    }
    None
}

impl DocxEngine {
    /// A bookmark id above every bookmark id of the document.
    fn fresh_bookmark_id(&self) -> Result<String> {
        let parts = self.story_part_names()?;
        let max = self.max_id(&parts, &|doc, n| {
            (doc.is(n, W, "bookmarkStart") || doc.is(n, W, "bookmarkEnd"))
                .then(|| doc.attr(n, W, "id")?.parse::<i64>().ok())
                .flatten()
        })?;
        Ok((max.unwrap_or(-1).max(-1) + 1).to_string())
    }
}

fn bookmark_marks(doc: &mut XmlDoc, context: NodeId, id: &str, name: &str) -> (NodeId, NodeId) {
    let start = el(doc, context, "bookmarkStart");
    doc.set_attr(start, W, "id", "w", id);
    doc.set_attr(start, W, "name", "w", name);
    let end = el(doc, context, "bookmarkEnd");
    doc.set_attr(end, W, "id", "w", id);
    (start, end)
}

pub(super) fn add_bookmark(engine: &mut DocxEngine, op: &Value, ctx: &mut OpCtx) -> Result<()> {
    let name = required_text(op, "name")?.trim().to_string();
    if let Some(why) = bad_bookmark_name(&name) {
        return Err(invalid(format!("'{name}' cannot be a bookmark name: {why}")).at("name"));
    }
    let stories = engine.load(None)?;
    if let Some(b) = find_bookmark(&bookmark_facts(&stories), &name) {
        let l = &stories[b.story];
        return Err(invalid(format!(
            "a bookmark named '{}' already exists at {} ('{}'); bookmark names are unique",
            b.name,
            b.para
                .map_or_else(|| l.story.name.clone(), |p| l.address(p)),
            clip(&b.text, 40)
        ))
        .at("name"));
    }
    drop(stories);
    let anchor = Anchor::parse(&op["target"], "target")?;
    let id = engine.fresh_bookmark_id()?;
    let (loaded, para, range) = if anchor.text.is_some() {
        let (mut search, hit) = engine.resolve_text(&anchor, op, "target")?;
        (
            search.stories.swap_remove(hit.story),
            hit.para,
            Some((hit.start, hit.end)),
        )
    } else {
        let (loaded, para) = engine.resolve_paragraph(&anchor, op, "target")?;
        (loaded, para, None)
    };
    let pm = &loaded.model.paras[para];
    let proj = pm.project(View::Current);
    let doc = engine.doc_mut(&loaded.story.part)?;
    let (mut end_at, mut start_at) = match range {
        Some((s, e)) => {
            let end_at = marker_after(doc, pm, &proj, e);
            (end_at, marker_before(doc, pm, &proj, s))
        }
        None => (
            Cursor::Append(pm.node),
            match doc.children(pm.node).get(after_ppr(doc, pm.node)) {
                Some(&first) => Cursor::Before(first),
                None => Cursor::Append(pm.node),
            },
        ),
    };
    let (start, end) = bookmark_marks(doc, pm.node, &id, &name);
    start_at.put(doc, start);
    end_at.put(doc, end);
    let covered = match range {
        Some((s, e)) => proj.text[s..e].to_string(),
        None => proj.text.clone(),
    };
    ctx.requested(
        loaded.address(para),
        "bookmark",
        None,
        Some(json!({"name": name, "text": clip(&covered, 100)})),
    );
    Ok(())
}

// ---------------------------------------------------------------- insert_cross_reference

/// The bookmark around the label and number of a caption: an existing
/// `_Ref` bookmark that covers exactly that, or a new one. Returns the
/// bookmark's name and the text it covers.
fn caption_bookmark(
    engine: &mut DocxEngine,
    op: &Value,
    wanted: &str,
    ctx: &mut OpCtx,
) -> Result<(String, String)> {
    let stories = engine.load(None)?;
    let needle = fold(wanted).text;
    // caption paragraphs: those numbered by a SEQ field
    let mut hits: Vec<(usize, usize, usize)> = vec![];
    for (si, l) in stories.iter().enumerate() {
        for (fi, f) in l.model.fields.iter().enumerate() {
            if f.kind() == "SEQ"
                && fold(&l.model.paras[f.para].text(View::Current))
                    .text
                    .contains(needle.as_str())
                && !hits.iter().any(|h| h.0 == si && h.1 == f.para)
            {
                hits.push((si, f.para, fi));
            }
        }
    }
    let label = |h: &(usize, usize, usize)| {
        let l = &stories[h.0];
        format!(
            "{}: {}",
            l.address(h.1),
            clip(&l.model.paras[h.1].text(View::Current), 60)
        )
    };
    let (si, para, fi) = match hits.as_slice() {
        [one] => *one,
        [] => {
            let all: Vec<String> = stories
                .iter()
                .flat_map(|l| {
                    l.model
                        .fields
                        .iter()
                        .filter(|f| f.kind() == "SEQ")
                        .map(|f| clip(&l.model.paras[f.para].text(View::Current), 50))
                })
                .take(12)
                .collect();
            return Err(refuse(
                RefusalKind::TargetNotFound,
                format!(
                    "no caption contains '{}'. Captions (paragraphs numbered by a SEQ field): {}",
                    clip(wanted, 60),
                    if all.is_empty() {
                        "none; add_caption writes one".to_string()
                    } else {
                        all.join(" | ")
                    }
                ),
            )
            .at("to.caption"));
        }
        many => {
            let mut r = refuse(
                RefusalKind::AmbiguousTarget,
                format!(
                    "{} captions contain '{}'; give more of the caption's text",
                    many.len(),
                    clip(wanted, 60)
                ),
            )
            .at("to.caption");
            for h in many.iter().take(8) {
                let mut fixed = op.clone();
                fixed["to"] = json!({"caption": stories[h.0].model.paras[h.1].text(View::Current)});
                r = r.with_option(FixOption::ops(label(h), vec![fixed]));
            }
            return Err(r);
        }
    };
    let l = &stories[si];
    let pm = &l.model.paras[para];
    let proj = pm.project(View::Current);
    // label and number: the text up to the end of the SEQ field's result
    let end = proj
        .spans
        .iter()
        .filter(|s| pm.items[s.item].ctx.field == Some(fi as u32))
        .map(|s| s.end)
        .max();
    let covered = match end {
        Some(e) => proj.text[..e].to_string(),
        None => proj.text.clone(),
    };
    let marks = bookmark_facts(&stories);
    if let Some(b) = marks.iter().find(|b| {
        b.story == si && b.para == Some(para) && b.name.starts_with("_Ref") && b.text == covered
    }) {
        return Ok((b.name.clone(), covered));
    }
    let serial = marks
        .iter()
        .filter_map(|b| b.name.strip_prefix("_Ref")?.parse::<u64>().ok())
        .max()
        .unwrap_or(100_000_000)
        + 1;
    let name = format!("_Ref{serial}");
    let spot = Spot {
        loaded: engine.load(Some(&l.story.name))?.remove(0),
        para,
        at: end,
        after: true,
        field: "to",
    };
    drop(stories);
    let id = engine.fresh_bookmark_id()?;
    let part = spot.loaded.story.part.clone();
    let doc = engine.doc_mut(&part)?;
    let p = spot.loaded.model.paras[para].node;
    let (mut end_at, _) = spot.cursor(doc, "a bookmark")?;
    let (start, end_mark) = bookmark_marks(doc, p, &id, &name);
    end_at.put(doc, end_mark);
    let at = after_ppr(doc, p);
    doc.insert(p, at, start);
    ctx.side_effect(
        spot.address(),
        "bookmark",
        None,
        Some(json!({"name": name, "text": covered})),
    );
    Ok((name, covered))
}

pub(super) fn insert_cross_reference(
    engine: &mut DocxEngine,
    op: &Value,
    ctx: &mut OpCtx,
) -> Result<()> {
    let track = Track::parse(op)?;
    let text_before = text_field(op, "text_before")?;
    let page = match text_field(op, "show")? {
        None | Some("text") => false,
        Some("page") => true,
        Some(other) => {
            return Err(invalid(format!(
                "\"show\" must be \"text\" (the text of the target) or \"page\" (its page number), got \"{other}\""
            ))
            .at("show"))
        }
    };
    // check the place before anything is written
    Spot::parse(engine, op, "the cross-reference")?;
    let (name, covered) = match &op["to"] {
        Value::String(s) if !s.trim().is_empty() => {
            let stories = engine.load(None)?;
            let marks = bookmark_facts(&stories);
            let Some(b) = find_bookmark(&marks, s.trim()) else {
                return Err(no_bookmark(&marks, s.trim(), op, "to", &|op, name| {
                    let mut o = op.clone();
                    o["to"] = json!(name);
                    o
                }));
            };
            (b.name.clone(), b.text.clone())
        }
        Value::Object(m) if m.len() == 1 && m.get("caption").is_some_and(Value::is_string) => {
            let wanted = m["caption"].as_str().unwrap_or_default().to_string();
            if wanted.trim().is_empty() {
                return Err(invalid("to.caption is empty").at("to.caption"));
            }
            caption_bookmark(engine, op, &wanted, ctx)?
        }
        other => {
            return Err(invalid(format!(
                "\"to\" is the name of a bookmark (\"Scope\") or a caption ({{\"caption\": \"Figure 2\"}}); got {other}"
            ))
            .at("to"))
        }
    };
    // the caption's bookmark may have split runs: find the place again
    let spot = Spot::parse(engine, op, "the cross-reference")?;
    let (instr, result) = if page {
        (format!("PAGEREF {name} \\h"), "1".to_string())
    } else {
        (format!("REF {name} \\h"), covered)
    };
    let revision = put_inline(engine, &spot, text_before, &instr, &result, &track)?;
    let mut after = json!({"field": instr, "result": result});
    if let Some(id) = revision {
        after["revisions"] = json!([id]);
    }
    ctx.requested(spot.address(), "cross_reference", None, Some(after));
    Ok(())
}
