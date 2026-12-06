//! What new content leans on outside its own story: built-in styles,
//! footnotes and endnotes, comments. Each helper finds the thing in the
//! document, or adds it (creating the part when the document has none).
//!
//! The note and comment writers here serve content authored or copied by
//! this module only; the ops that edit notes and comments of an existing
//! document live in `ops/review.rs`.

use super::pkg::{self, CT_W, REL_BASE};
use super::xmlcopy::{element, fragment};
use crate::blank::{style_xml, BUILT_IN, NS_W};
use crate::names::W;
use crate::{refuse, DocxEngine};
use lumeo_core::xmltree::{NodeId, XmlDoc};
use lumeo_core::{RefusalKind, Result};

const XML: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>"#;

/// A change outside the edited story, for the receipt.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Side {
    pub location: String,
    pub what: &'static str,
    pub detail: String,
}

pub(super) fn side(notes: &mut Vec<Side>, location: &str, what: &'static str, detail: String) {
    let s = Side {
        location: location.to_string(),
        what,
        detail,
    };
    if !notes.contains(&s) {
        notes.push(s);
    }
}

/// The main-document part of this relationship type, created when missing.
pub(super) fn ensure_part(
    engine: &mut DocxEngine,
    short: &str,
    file: &str,
    content_type: &str,
    xml: impl FnOnce() -> String,
    notes: &mut Vec<Side>,
) -> Result<String> {
    let main = engine.main_part().to_string();
    if let Some(p) = pkg::related(engine, &main, short)? {
        return Ok(p);
    }
    let dir = main.rfind('/').map_or("", |i| &main[..i]);
    let mut name = if dir.is_empty() {
        format!("{file}.xml")
    } else {
        format!("{dir}/{file}.xml")
    };
    if engine.pkg.has_part(&name) {
        // a part of that name nothing points at: leave it alone
        name = pkg::free_name(engine, dir, file, "xml");
    }
    pkg::add_part(engine, &name, xml().into_bytes(), content_type)?;
    pkg::add_rel(
        engine,
        &main,
        &format!("{REL_BASE}/{short}"),
        &pkg::relative_target(&main, &name),
        false,
    )?;
    // the engine's own lookups read relationships from the package
    engine.flush()?;
    side(notes, &name, "part", "created".to_string());
    Ok(name)
}

pub(super) fn styles_part(engine: &mut DocxEngine, notes: &mut Vec<Side>) -> Result<String> {
    // an empty sheet changes nothing: text without a style keeps Word's own defaults
    ensure_part(
        engine,
        "styles",
        "styles",
        &format!("{CT_W}.styles+xml"),
        || format!(r#"{XML}<w:styles xmlns:w="{NS_W}"></w:styles>"#),
        notes,
    )
}

fn style_named(doc: &XmlDoc, name: &str, kind: &str) -> Option<String> {
    doc.elements(doc.root()).find_map(|s| {
        if !doc.is(s, W, "style") || doc.attr(s, W, "type").as_deref() != Some(kind) {
            return None;
        }
        let n = doc
            .child(s, W, "name")
            .and_then(|n| doc.attr(n, W, "val"))?;
        n.eq_ignore_ascii_case(name)
            .then(|| doc.attr(s, W, "styleId"))
            .flatten()
    })
}

fn default_style(doc: &XmlDoc, kind: &str) -> Option<String> {
    doc.elements(doc.root()).find_map(|s| {
        (doc.is(s, W, "style")
            && doc.attr(s, W, "type").as_deref() == Some(kind)
            && matches!(
                doc.attr(s, W, "default").as_deref(),
                Some("1" | "true" | "on")
            ))
        .then(|| doc.attr(s, W, "styleId"))
        .flatten()
    })
}

/// The built-in style with this id in [`BUILT_IN`], as a key into the list.
pub(super) fn built_in(name_or_id: &str) -> Option<&'static str> {
    let fold = |s: &str| s.to_lowercase().replace(' ', "");
    let wanted = fold(name_or_id);
    BUILT_IN
        .iter()
        .find(|(id, name, _)| fold(id) == wanted || fold(name) == wanted)
        .map(|(id, _, _)| *id)
}

/// The id the document gives a built-in style (found by its name, as Word
/// names it in every language). When the document does not define the
/// style, the standard definition is added.
pub(super) fn ensure_style(
    engine: &mut DocxEngine,
    id: &str,
    notes: &mut Vec<Side>,
) -> Result<String> {
    let (id, name, kind) = BUILT_IN
        .iter()
        .find(|(i, _, _)| *i == id)
        .copied()
        .ok_or_else(|| refuse(RefusalKind::Internal, format!("no built-in style '{id}'")))?;
    let part = styles_part(engine, notes)?;
    let doc = engine.doc(&part)?;
    if let Some(found) = style_named(&doc, name, kind) {
        return Ok(found);
    }
    let taken = |x: &str| {
        doc.elements(doc.root())
            .any(|s| doc.attr(s, W, "styleId").as_deref() == Some(x))
    };
    let mut new_id = id.to_string();
    let mut n = 1;
    while taken(&new_id) {
        n += 1;
        new_id = format!("{id}{n}");
    }
    let parents: Vec<(&str, Option<String>)> = vec![
        ("Normal", default_style(&doc, "paragraph")),
        ("DefaultParagraphFont", default_style(&doc, "character")),
        ("TableNormal", default_style(&doc, "table")),
    ];
    drop(doc);
    let doc = engine.doc_mut(&part)?;
    let root = doc.root();
    let style = element(doc, root, &style_xml(id).expect("listed in BUILT_IN"))?;
    doc.set_attr(style, W, "styleId", "w", &new_id);
    // a second default style of a kind is never added
    doc.remove_attr(style, W, "default");
    for link in ["basedOn", "next"] {
        let Some(n) = doc.child(style, W, link) else {
            continue;
        };
        let val = doc.attr(n, W, "val").unwrap_or_default();
        match parents.iter().find(|(from, _)| *from == val) {
            Some((_, Some(to))) => doc.set_attr(n, W, "val", "w", to),
            _ => doc.detach(n),
        }
    }
    let last = doc.elements(root).rfind(|&s| doc.is(s, W, "style"));
    match last {
        Some(l) => doc.insert_after(l, style),
        None => doc.append(root, style),
    }
    side(
        notes,
        &part,
        "style",
        format!(
            "{name} was not defined in the document: its standard definition was added as {new_id}"
        ),
    );
    Ok(new_id)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum NoteKind {
    Footnote,
    Endnote,
}

impl NoteKind {
    pub fn word(self) -> &'static str {
        match self {
            NoteKind::Footnote => "footnote",
            NoteKind::Endnote => "endnote",
        }
    }
    fn styles(self) -> (&'static str, &'static str) {
        match self {
            NoteKind::Footnote => ("FootnoteText", "FootnoteReference"),
            NoteKind::Endnote => ("EndnoteText", "EndnoteReference"),
        }
    }
}

/// The notes part of a kind, created with its two separators when missing.
pub(super) fn notes_part(
    engine: &mut DocxEngine,
    kind: NoteKind,
    notes: &mut Vec<Side>,
) -> Result<String> {
    let w = kind.word();
    ensure_part(
        engine,
        &format!("{w}s"),
        &format!("{w}s"),
        &format!("{CT_W}.{w}s+xml"),
        || {
            format!(
                r#"{XML}<w:{w}s xmlns:w="{NS_W}"><w:{w} w:type="separator" w:id="-1"><w:p><w:pPr><w:spacing w:after="0" w:line="240" w:lineRule="auto"/></w:pPr><w:r><w:separator/></w:r></w:p></w:{w}><w:{w} w:type="continuationSeparator" w:id="0"><w:p><w:pPr><w:spacing w:after="0" w:line="240" w:lineRule="auto"/></w:pPr><w:r><w:continuationSeparator/></w:r></w:p></w:{w}></w:{w}s>"#
            )
        },
        notes,
    )
}

/// An id no element named `local` under the root of `part` uses yet.
pub(super) fn next_child_id(doc: &XmlDoc, local: &str, least: i64) -> i64 {
    doc.elements(doc.root())
        .filter(|&n| doc.is(n, W, local))
        .filter_map(|n| doc.attr(n, W, "id").and_then(|v| v.parse::<i64>().ok()))
        .max()
        .map_or(least, |m| (m + 1).max(least))
}

/// Add a footnote or endnote with this text. Returns the part, the note's
/// id and its element (to add formatted content to).
pub(super) fn add_note(
    engine: &mut DocxEngine,
    kind: NoteKind,
    text: &str,
    notes: &mut Vec<Side>,
) -> Result<(String, String, NodeId)> {
    let (text_style, ref_style) = kind.styles();
    let text_style = ensure_style(engine, text_style, notes)?;
    let ref_style = ensure_style(engine, ref_style, notes)?;
    let part = notes_part(engine, kind, notes)?;
    let w = kind.word();
    let doc = engine.doc_mut(&part)?;
    let root = doc.root();
    let id = next_child_id(doc, w, 1).to_string();
    let note = element(
        doc,
        root,
        &format!(
            r#"<w:{w} w:id="{id}"><w:p><w:pPr><w:pStyle w:val="{}"/></w:pPr><w:r><w:rPr><w:rStyle w:val="{}"/></w:rPr><w:{w}Ref/></w:r><w:r><w:t xml:space="preserve"> {}</w:t></w:r></w:p></w:{w}>"#,
            lumeo_core::xml::escape_attr(&text_style),
            lumeo_core::xml::escape_attr(&ref_style),
            lumeo_core::xml::escape_text(text)
        ),
    )?;
    doc.append(root, note);
    Ok((part, id, note))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct CommentSpec {
    pub text: String,
    pub author: String,
    pub initials: Option<String>,
    pub date: Option<String>,
}

pub(super) fn comments_part(engine: &mut DocxEngine, notes: &mut Vec<Side>) -> Result<String> {
    ensure_part(
        engine,
        "comments",
        "comments",
        &format!("{CT_W}.comments+xml"),
        || format!(r#"{XML}<w:comments xmlns:w="{NS_W}"></w:comments>"#),
        notes,
    )
}

/// Add a comment; returns its id.
pub(super) fn add_comment(
    engine: &mut DocxEngine,
    c: &CommentSpec,
    notes: &mut Vec<Side>,
) -> Result<String> {
    let text_style = ensure_style(engine, "CommentText", notes)?;
    let ref_style = ensure_style(engine, "CommentReference", notes)?;
    let part = comments_part(engine, notes)?;
    let doc = engine.doc_mut(&part)?;
    let root = doc.root();
    let id = next_child_id(doc, "comment", 0).to_string();
    let esc = lumeo_core::xml::escape_attr;
    let mut attrs = format!(r#"w:id="{id}" w:author="{}""#, esc(&c.author));
    if let Some(d) = &c.date {
        attrs.push_str(&format!(r#" w:date="{}""#, esc(d)));
    }
    if let Some(i) = &c.initials {
        attrs.push_str(&format!(r#" w:initials="{}""#, esc(i)));
    }
    let mut paragraphs = String::new();
    for (n, line) in c.text.split('\n').enumerate() {
        let mark = if n == 0 {
            format!(
                r#"<w:r><w:rPr><w:rStyle w:val="{}"/></w:rPr><w:annotationRef/></w:r>"#,
                esc(&ref_style)
            )
        } else {
            String::new()
        };
        paragraphs.push_str(&format!(
            r#"<w:p><w:pPr><w:pStyle w:val="{}"/></w:pPr>{mark}<w:r><w:t xml:space="preserve">{}</w:t></w:r></w:p>"#,
            esc(&text_style),
            lumeo_core::xml::escape_text(line)
        ));
    }
    let comment = fragment(
        doc,
        root,
        &format!("<w:comment {attrs}>{paragraphs}</w:comment>"),
    )?;
    for c in comment {
        doc.append(root, c);
    }
    Ok(id)
}
