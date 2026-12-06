//! Footnotes and endnotes: add, edit, delete.
//!
//! A note is a `w:footnote` / `w:endnote` in its part and a run with
//! `w:footnoteReference` / `w:endnoteReference` in the body. A new note
//! looks like the notes the document already has (their reference run,
//! their paragraph and number formatting); in a document without notes it
//! uses the built-in note styles, which are added when missing, and the
//! part is created with its separators.

use super::parts::{
    child, child_val, drop_empty_run, el, graft, mark_run, required_text, settings_put, CT_BASE,
    REL_BASE, URI_W, XML_HEAD,
};
use super::place::Spot;
use crate::edit::{
    dominant_run, new_run, replace_range, split_after, split_before, wrap_deleted, IdAlloc,
};
use crate::model::{StoryModel, View};
use crate::names::W;
use crate::ops::OpCtx;
use crate::story::{live_descendants, StoryKind};
use crate::track::{author_of, new_revision, Track};
use crate::{invalid, refuse, unsupported, DocxEngine};
use lumeo_core::xmltree::{NodeId, XmlDoc};
use lumeo_core::{FixOption, RefusalKind, Result};
use serde_json::{json, Value};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Footnote,
    Endnote,
}

impl Kind {
    fn parse(s: &str) -> Option<Kind> {
        match s {
            "footnote" => Some(Kind::Footnote),
            "endnote" => Some(Kind::Endnote),
            _ => None,
        }
    }
    fn name(self) -> &'static str {
        match self {
            Kind::Footnote => "footnote",
            Kind::Endnote => "endnote",
        }
    }
    /// Relationship short type, part stem and root element.
    fn plural(self) -> &'static str {
        match self {
            Kind::Footnote => "footnotes",
            Kind::Endnote => "endnotes",
        }
    }
    fn reference(self) -> &'static str {
        match self {
            Kind::Footnote => "footnoteReference",
            Kind::Endnote => "endnoteReference",
        }
    }
    /// The automatic number inside the note.
    fn mark(self) -> &'static str {
        match self {
            Kind::Footnote => "footnoteRef",
            Kind::Endnote => "endnoteRef",
        }
    }
    fn settings(self) -> &'static str {
        match self {
            Kind::Footnote => "footnotePr",
            Kind::Endnote => "endnotePr",
        }
    }
    fn text_style(self) -> (&'static str, &'static str, String) {
        let (name, id) = match self {
            Kind::Footnote => ("footnote text", "FootnoteText"),
            Kind::Endnote => ("endnote text", "EndnoteText"),
        };
        (
            name,
            id,
            format!(
                r#"<w:style w:type="paragraph" w:styleId="{id}"><w:name w:val="{name}"/><w:basedOn w:val="{{base}}"/><w:uiPriority w:val="99"/><w:semiHidden/><w:unhideWhenUsed/><w:pPr><w:spacing w:after="0" w:line="240" w:lineRule="auto"/></w:pPr><w:rPr><w:sz w:val="20"/><w:szCs w:val="20"/></w:rPr></w:style>"#
            ),
        )
    }
    fn reference_style(self) -> (&'static str, &'static str, String) {
        let (name, id) = match self {
            Kind::Footnote => ("footnote reference", "FootnoteReference"),
            Kind::Endnote => ("endnote reference", "EndnoteReference"),
        };
        (
            name,
            id,
            format!(
                r#"<w:style w:type="character" w:styleId="{id}"><w:name w:val="{name}"/><w:uiPriority w:val="99"/><w:semiHidden/><w:unhideWhenUsed/><w:rPr><w:vertAlign w:val="superscript"/></w:rPr></w:style>"#
            ),
        )
    }
}

fn is_normal(doc: &XmlDoc, note: NodeId) -> bool {
    !matches!(doc.attr(note, W, "type").as_deref(), Some(t) if t != "normal")
}

/// How the document's existing notes of a kind are written.
#[derive(Default)]
struct Convention {
    /// A reference run in the body.
    reference: Option<NodeId>,
    /// A note of this kind (its first paragraph is the pattern).
    note: Option<NodeId>,
}

impl DocxEngine {
    fn note_convention(&self, kind: Kind, part: Option<&str>) -> Result<Convention> {
        let mut c = Convention::default();
        let main = self.doc(self.main_part())?;
        c.reference = live_descendants(&main, main.root())
            .into_iter()
            .find(|&n| main.is(n, W, kind.reference()))
            .and_then(|n| main.parent(n))
            .filter(|&r| main.is(r, W, "r"));
        if let Some(part) = part {
            let doc = self.doc(part)?;
            c.note = doc
                .elements(doc.root())
                .find(|&n| doc.is(n, W, kind.name()) && is_normal(&doc, n));
        }
        Ok(c)
    }

    /// The notes part of a kind, created with its separators when missing.
    fn ensure_notes_part(&mut self, ctx: &mut OpCtx, kind: Kind) -> Result<String> {
        if let Some(p) = self.main_related(kind.plural()) {
            return Ok(p);
        }
        let (root, note) = (kind.plural(), kind.name());
        let sep = |ty: &str, id: i32, mark: &str| {
            format!(
                r#"<w:{note} w:type="{ty}" w:id="{id}"><w:p><w:pPr><w:spacing w:after="0" w:line="240" w:lineRule="auto"/></w:pPr><w:r><w:{mark}/></w:r></w:p></w:{note}>"#
            )
        };
        let xml = format!(
            "{XML_HEAD}\n<w:{root} xmlns:w=\"{URI_W}\">{}{}</w:{root}>",
            sep("separator", -1, "separator"),
            sep("continuationSeparator", 0, "continuationSeparator")
        );
        let part = self.new_main_part(
            ctx,
            root,
            &format!("{REL_BASE}/{root}"),
            &format!("{CT_BASE}.{root}+xml"),
            xml,
        )?;
        // the settings name the separator notes
        if let Some(settings) = self.main_related("settings") {
            let doc = self.doc_mut(&settings)?;
            let root = doc.root();
            if doc.child(root, W, kind.settings()).is_none() {
                let pr = graft(
                    doc,
                    root,
                    &format!(
                        r#"<w:{0}><w:{note} w:id="-1"/><w:{note} w:id="0"/></w:{0}>"#,
                        kind.settings()
                    ),
                );
                settings_put(doc, pr);
                ctx.side_effect(
                    settings,
                    kind.settings(),
                    None,
                    Some(json!("separator notes registered")),
                );
            }
        }
        Ok(part)
    }
}

/// A note named as its story: `footnote:2`, `endnote:1`.
fn parse_note(op: &Value) -> Result<(Kind, String, String)> {
    let raw = required_text(op, "note")?.trim().to_string();
    let parsed = raw.split_once(':').and_then(|(k, id)| {
        let id = id.trim();
        let ok = !id.is_empty()
            && id
                .trim_start_matches('-')
                .bytes()
                .all(|b| b.is_ascii_digit());
        Kind::parse(&k.trim().to_ascii_lowercase())
            .filter(|_| ok)
            .map(|k| (k, id.to_string()))
    });
    match parsed {
        Some((kind, id)) => {
            let name = format!("{}:{id}", kind.name());
            Ok((kind, id, name))
        }
        None => Err(invalid(format!(
            "\"note\" names a note as its story, e.g. \"footnote:2\" or \"endnote:1\" (read notes lists them); got \"{raw}\""
        ))
        .at("note")
        .with_option(FixOption::call(
            "List the notes",
            json!({"tool": "read", "target": "notes"}),
        ))),
    }
}

// ---------------------------------------------------------------- add_note

pub(super) fn add_note(engine: &mut DocxEngine, op: &Value, ctx: &mut OpCtx) -> Result<()> {
    let kind = Kind::parse(required_text(op, "kind")?).ok_or_else(|| {
        invalid(format!(
            "\"kind\" must be \"footnote\" or \"endnote\", got {}",
            op["kind"]
        ))
        .at("kind")
    })?;
    let text = required_text(op, "text")?.replace("\r\n", "\n");
    let track = Track::parse(op)?;
    let spot = Spot::parse(engine, op, "the note reference")?;
    if spot.loaded.story.kind != StoryKind::Body {
        return Err(unsupported(format!(
            "Word allows {} references in the body text only, not in a {}",
            kind.name(),
            spot.loaded.story.kind.as_str()
        ))
        .at(spot.field));
    }
    let existing = engine.main_related(kind.plural());
    let convention = engine.note_convention(kind, existing.as_deref())?;
    // without notes to copy from, the built-in styles carry the formatting
    let (mut text_style, mut ref_style) = (None, None);
    if convention.note.is_none() {
        let (name, id, xml) = kind.text_style();
        text_style = engine.ensure_style(ctx, name, "paragraph", id, &xml)?;
    }
    if convention.note.is_none() || convention.reference.is_none() {
        let (name, id, xml) = kind.reference_style();
        ref_style = engine.ensure_style(ctx, name, "character", id, &xml)?;
    }
    let part = engine.ensure_notes_part(ctx, kind)?;
    // an id above every note of the part
    let id = {
        let doc = engine.doc(&part)?;
        let max = doc
            .elements(doc.root())
            .filter_map(|n| doc.attr(n, W, "id")?.parse::<i64>().ok())
            .max()
            .unwrap_or(0);
        (max.max(0) + 1).to_string()
    };
    let mut ids = match &track {
        Some(_) => Some(IdAlloc::start(engine)?),
        None => None,
    };
    let mut revisions: Vec<u64> = vec![];

    // the reference in the body
    let main_part = spot.loaded.story.part.clone();
    let doc = engine.doc_mut(&main_part)?;
    let (mut cursor, _) = spot.cursor(doc, "a note reference")?;
    let (run, mark) = mark_run(
        doc,
        cursor.context(),
        convention.reference,
        ref_style.as_deref(),
        kind.reference(),
    );
    doc.set_attr(mark, W, "id", "w", &id);
    cursor.put(doc, run);
    if let (Some(t), Some(ids)) = (&track, ids.as_mut()) {
        let own = doc
            .parent(run)
            .filter(|&p| doc.is(p, W, "ins") && author_of(doc, p) == t.author);
        if own.is_none() {
            let rev = ids.take();
            revisions.push(rev);
            let ins = new_revision(doc, run, "ins", rev, t);
            doc.wrap(run, run, ins);
        }
    }

    // the note
    let doc = engine.doc_mut(&part)?;
    let root = doc.root();
    let note = el(doc, root, kind.name());
    doc.set_attr(note, W, "id", "w", &id);
    let p = child(doc, note, "p");
    let pattern = convention.note.and_then(|n| {
        let model = StoryModel::build(doc, n);
        let first = model.paras.first()?;
        let mark_run = doc
            .descendants(first.node)
            .into_iter()
            .find(|&x| doc.is(x, W, kind.mark()))
            .and_then(|x| doc.parent(x));
        Some((
            doc.child(first.node, W, "pPr"),
            mark_run,
            dominant_run(first),
        ))
    });
    let (number, body) = match pattern {
        Some((ppr, mark_like, text_like)) => {
            if let Some(ppr) = ppr {
                let copy = doc.deep_clone(ppr);
                doc.append(p, copy);
            }
            let (number, _) = mark_run(doc, p, mark_like, ref_style.as_deref(), kind.mark());
            (number, new_run(doc, p, text_like, &format!(" {text}")))
        }
        None => {
            if let Some(style) = &text_style {
                let ppr = child(doc, p, "pPr");
                child_val(doc, ppr, "pStyle", style);
            }
            let (number, _) = mark_run(doc, p, None, ref_style.as_deref(), kind.mark());
            (number, new_run(doc, p, None, &format!(" {text}")))
        }
    };
    doc.append(p, number);
    doc.append(p, body);
    if let (Some(t), Some(ids)) = (&track, ids.as_mut()) {
        let rev = ids.take();
        revisions.push(rev);
        let ins = new_revision(doc, p, "ins", rev, t);
        doc.wrap(number, body, ins);
    }
    doc.append(root, note);
    if let Some(i) = ids {
        i.finish(engine);
    }
    let mut after = json!({"note": format!("{}:{id}", kind.name()), "text": text});
    if track.is_some() {
        after["revisions"] = json!(revisions);
    }
    ctx.requested(spot.address(), kind.name(), None, Some(after));
    Ok(())
}

// ---------------------------------------------------------------- edit_note

pub(super) fn edit_note(engine: &mut DocxEngine, op: &Value, ctx: &mut OpCtx) -> Result<()> {
    let (_, _, name) = parse_note(op)?;
    let text = required_text(op, "text")?.replace("\r\n", "\n");
    let track = Track::parse(op)?;
    let loaded = engine.load(Some(&name))?.remove(0);
    if loaded.model.paras.len() != 1 || text.contains('\n') {
        return Err(unsupported(format!(
            "{name} has {} paragraph(s) and the new text has {}; edit_note rewrites a note of one paragraph. Change a longer note with replace_text, insert_paragraph and delete_paragraph in story {name}",
            loaded.model.paras.len(),
            text.split('\n').count()
        ))
        .at("note")
        .with_option(FixOption::call(
            format!("Read {name}"),
            json!({"tool": "read", "target": name}),
        )));
    }
    let old = loaded.model.paras[0].text(View::Current);
    // the space between the note's number and its text stays
    let lead = old.len() - old.trim_start().len();
    if old[lead..] == text {
        return Err(invalid(format!("{name} already reads that")).at("text"));
    }
    let mut ids = match &track {
        Some(_) => Some(IdAlloc::start(engine)?),
        None => None,
    };
    let doc = engine.doc_mut(&loaded.story.part)?;
    let mut revisions = vec![];
    if old.is_empty() {
        let p = loaded.model.paras[0].node;
        let run = new_run(doc, p, None, &format!(" {text}"));
        doc.append(p, run);
        if let (Some(t), Some(ids)) = (&track, ids.as_mut()) {
            let rev = ids.take();
            revisions.push(rev);
            let ins = new_revision(doc, run, "ins", rev, t);
            doc.wrap(run, run, ins);
        }
    } else {
        let tracking = match (&track, ids.as_mut()) {
            (Some(t), Some(i)) => Some((t, i)),
            _ => None,
        };
        let done = replace_range(doc, &loaded.model, 0, lead, old.len(), &text, tracking).map_err(
            |mut r| {
                r.why = format!("{name}: {}", r.why);
                r.at("note")
            },
        )?;
        revisions = done.revision_ids;
        for note in done.notes {
            ctx.warn(format!("{name}: {note}"));
        }
    }
    if let Some(i) = ids {
        i.finish(engine);
    }
    ctx.requested(
        name,
        if track.is_some() {
            "tracked_note_text"
        } else {
            "note_text"
        },
        Some(json!(old[lead..])),
        Some(if track.is_some() {
            json!({"text": text, "revisions": revisions})
        } else {
            json!(text)
        }),
    );
    Ok(())
}

// ---------------------------------------------------------------- delete_note

pub(super) fn delete_note(engine: &mut DocxEngine, op: &Value, ctx: &mut OpCtx) -> Result<()> {
    let (kind, id, name) = parse_note(op)?;
    let track = Track::parse(op)?;
    let loaded = engine.load(Some(&name))?.remove(0);
    let text: Vec<String> = loaded
        .model
        .paras
        .iter()
        .map(|p| p.text(View::Current))
        .collect();
    let text = text.join("\n").trim().to_string();
    let note_part = loaded.story.part.clone();
    let note_node = loaded.story.root;
    // where the document refers to it
    let mut refs: Vec<(String, NodeId)> = vec![];
    for part in engine.story_part_names()? {
        let doc = engine.doc(&part)?;
        for n in live_descendants(&doc, doc.document()) {
            if doc.is(n, W, kind.reference()) && doc.attr(n, W, "id").as_deref() == Some(&id) {
                refs.push((part.clone(), n));
            }
        }
    }
    match &track {
        None => {
            for (part, n) in &refs {
                let doc = engine.doc_mut(part)?;
                let holder = doc.parent(*n).filter(|&p| doc.is(p, W, "r"));
                doc.detach(*n);
                if let Some(run) = holder {
                    drop_empty_run(doc, run);
                }
            }
            engine.doc_mut(&note_part)?.detach(note_node);
            ctx.requested(name, kind.name(), Some(json!(text)), None);
        }
        Some(t) => {
            if refs.is_empty() {
                return Err(refuse(
                    RefusalKind::TargetNotFound,
                    format!(
                        "nothing in the document refers to {name}, so there is no reference to mark as deleted; delete the note without \"track\""
                    ),
                )
                .at("note"));
            }
            let mut ids = IdAlloc::start(engine)?;
            let mut revisions = vec![];
            for (part, n) in &refs {
                let doc = engine.doc_mut(part)?;
                let Some(run) = doc.parent(*n).filter(|&p| doc.is(p, W, "r")) else {
                    continue;
                };
                if doc.ancestor(*n, W, "del").is_some() {
                    continue;
                }
                // the reference alone in its run
                split_before(doc, run, *n, 0);
                let run = doc.parent(*n).expect("attached");
                split_after(doc, run, *n, 1);
                wrap_deleted(doc, &[run], t, &mut ids, &mut revisions);
            }
            ids.finish(engine);
            if revisions.is_empty() {
                return Err(invalid(format!(
                    "the reference to {name} is already a pending deletion"
                ))
                .at("note"));
            }
            ctx.requested(
                name,
                "tracked_note_deletion",
                Some(json!(text)),
                Some(json!({"revisions": revisions, "note": "the reference is marked deleted; the note itself stays until the deletion is accepted"})),
            );
        }
    }
    Ok(())
}
