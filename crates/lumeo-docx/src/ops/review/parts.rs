//! What the review ops share: op fields, who and when, new package parts,
//! namespace declarations, styles, ids and a small tree builder.

use crate::model::Styles;
use crate::names::{classify, MC, NS_NONE, NS_XML, W};
use crate::ops::OpCtx;
use crate::story::live_descendants;
use crate::{invalid, DocxEngine};
use lumeo_core::xmltree::{NodeId, XmlDoc};
use lumeo_core::Result;
use serde_json::{json, Value};

pub(super) const REL_BASE: &str =
    "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
pub(super) const CT_BASE: &str = "application/vnd.openxmlformats-officedocument.wordprocessingml";
pub(super) const URI_W: &str = "http://schemas.openxmlformats.org/wordprocessingml/2006/main";
pub(super) const URI_MC: &str = "http://schemas.openxmlformats.org/markup-compatibility/2006";
pub(super) const URI_W14: &str = "http://schemas.microsoft.com/office/word/2010/wordml";
pub(super) const URI_W15: &str = "http://schemas.microsoft.com/office/word/2012/wordml";
pub(super) const XML_HEAD: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>"#;

// ---------------------------------------------------------------- op fields

/// A string field: `None` when absent or null, a refusal when not a string.
pub(super) fn text_field<'a>(op: &'a Value, key: &str) -> Result<Option<&'a str>> {
    match op.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) => Ok(Some(s)),
        Some(other) => {
            Err(invalid(format!("\"{key}\" must be a string, got {other}")).at(key.to_string()))
        }
    }
}

/// A string field that must be there and not blank.
pub(super) fn required_text<'a>(op: &'a Value, key: &str) -> Result<&'a str> {
    match text_field(op, key)? {
        Some(s) if !s.trim().is_empty() => Ok(s),
        _ => Err(invalid(format!("\"{key}\" must be a non-empty string")).at(key.to_string())),
    }
}

pub(super) fn flag(op: &Value, key: &str) -> Result<Option<bool>> {
    match op.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Bool(b)) => Ok(Some(*b)),
        Some(other) => Err(
            invalid(format!("\"{key}\" must be true or false, got {other}")).at(key.to_string()),
        ),
    }
}

pub(super) fn given(op: &Value, key: &str) -> bool {
    op.get(key).is_some_and(|v| !v.is_null())
}

/// Author, initials and date of a comment.
pub(super) struct Who {
    pub author: String,
    pub initials: String,
    pub date: Option<String>,
}

fn valid_date(s: &str) -> bool {
    let b = s.as_bytes();
    b.len() == 20
        && b.iter().enumerate().all(|(i, &c)| match i {
            4 | 7 => c == b'-',
            10 => c == b'T',
            13 | 16 => c == b':',
            19 => c == b'Z',
            _ => c.is_ascii_digit(),
        })
        && (1..=12).contains(&s[5..7].parse::<u32>().unwrap_or(0))
        && (1..=31).contains(&s[8..10].parse::<u32>().unwrap_or(0))
        && s[11..13].parse::<u32>().unwrap_or(99) < 24
        && s[14..16].parse::<u32>().unwrap_or(99) < 60
        && s[17..19].parse::<u32>().unwrap_or(99) < 61
}

/// `author`, `initials` and `date` of an op. Without `initials` they are
/// the first letters of the author's names; without `date` none is written
/// (the engine never reads the clock).
pub(super) fn who(op: &Value) -> Result<Who> {
    let author = required_text(op, "author")?.trim().to_string();
    let initials = match text_field(op, "initials")? {
        Some(i) if !i.trim().is_empty() => i.trim().to_string(),
        Some(_) => return Err(invalid(
            "\"initials\" is empty; leave it out to use the first letters of the author's names",
        )
        .at("initials")),
        None => author
            .split_whitespace()
            .filter_map(|w| w.chars().next())
            .filter(|c| c.is_alphanumeric())
            .flat_map(char::to_uppercase)
            .collect(),
    };
    let date = match text_field(op, "date")? {
        None => None,
        Some(d) if valid_date(d) => Some(d.to_string()),
        Some(d) => {
            return Err(invalid(format!(
                "\"date\" must be a UTC time like \"2026-07-13T09:00:00Z\", got \"{d}\"; leave it out to write no date"
            ))
            .at("date"))
        }
    };
    Ok(Who {
        author,
        initials,
        date,
    })
}

// ---------------------------------------------------------------- tree building

/// A new detached `w:local`.
pub(super) fn el(doc: &mut XmlDoc, context: NodeId, local: &str) -> NodeId {
    doc.new_element(context, W, local, "w")
}

/// A new `w:local` appended to `parent`.
pub(super) fn child(doc: &mut XmlDoc, parent: NodeId, local: &str) -> NodeId {
    let n = el(doc, parent, local);
    doc.append(parent, n);
    n
}

/// A new `w:local w:val="val"` appended to `parent`.
pub(super) fn child_val(doc: &mut XmlDoc, parent: NodeId, local: &str, val: &str) -> NodeId {
    let n = child(doc, parent, local);
    doc.set_attr(n, W, "val", "w", val);
    n
}

/// A new detached run holding one empty `w:local` element, with the run
/// formatting of `like` or, without it, the character style `rstyle`.
pub(super) fn mark_run(
    doc: &mut XmlDoc,
    context: NodeId,
    like: Option<NodeId>,
    rstyle: Option<&str>,
    local: &str,
) -> (NodeId, NodeId) {
    let run = crate::edit::new_run(doc, context, like, "");
    if let (None, Some(style)) = (like, rstyle) {
        let rpr = child(doc, run, "rPr");
        child_val(doc, rpr, "rStyle", style);
    }
    let mark = child(doc, run, local);
    (run, mark)
}

fn copy_into(dst: &mut XmlDoc, context: NodeId, src: &XmlDoc, node: NodeId) -> NodeId {
    let e = src.el(node);
    let n = dst.new_element(context, e.ns, e.local(), e.prefix());
    for a in &e.attrs {
        if a.name.starts_with("xmlns") {
            continue;
        }
        if a.ns == NS_NONE || a.ns == NS_XML {
            dst.set_attr_q(n, &a.name, a.ns, &a.value());
        } else {
            let fallback = a.name.split(':').next().unwrap_or("w");
            let prefix = dst
                .prefix_for(context, a.ns)
                .filter(|p| !p.is_empty())
                .unwrap_or_else(|| fallback.to_string());
            dst.set_attr_q(n, &format!("{prefix}:{}", a.local()), a.ns, &a.value());
        }
    }
    let kids: Vec<NodeId> = src.children(node).to_vec();
    if kids.iter().any(|&k| src.is_element(k)) {
        for k in kids {
            if src.is_element(k) {
                let c = copy_into(dst, context, src, k);
                dst.append(n, c);
            }
        }
    } else {
        let t = src.own_text(node);
        if !t.is_empty() {
            dst.set_text(n, &t);
        }
    }
    n
}

/// Build one element from WordprocessingML text written with the usual
/// prefixes (`w:`, `w14:`, `w15:`); names are spelled with the prefixes the
/// target tree binds at `context`.
pub(super) fn graft(dst: &mut XmlDoc, context: NodeId, xml: &str) -> NodeId {
    let src = format!(
        "<w:x xmlns:w=\"{URI_W}\" xmlns:w14=\"{URI_W14}\" xmlns:w15=\"{URI_W15}\">{xml}</w:x>"
    );
    let parsed = XmlDoc::parse(&src, classify).expect("the fragment is well formed");
    let first = parsed
        .elements(parsed.root())
        .next()
        .expect("the fragment holds one element");
    copy_into(dst, context, &parsed, first)
}

/// Make sure the root of `doc` declares namespace class `ns`; returns the
/// prefix bound to it. With `ignorable`, a newly declared prefix is added
/// to `mc:Ignorable`, so older readers skip what they do not know.
pub(super) fn ensure_ns(
    doc: &mut XmlDoc,
    ns: u8,
    prefix: &str,
    uri: &str,
    ignorable: bool,
) -> String {
    let root = doc.root();
    if let Some(p) = doc.prefix_for(root, ns).filter(|p| !p.is_empty()) {
        return p;
    }
    doc.set_attr_q(root, &format!("xmlns:{prefix}"), NS_NONE, uri);
    if ignorable {
        let mc = match doc.prefix_for(root, MC).filter(|p| !p.is_empty()) {
            Some(p) => p,
            None => {
                doc.set_attr_q(root, "xmlns:mc", NS_NONE, URI_MC);
                "mc".to_string()
            }
        };
        let list = doc.attr(root, MC, "Ignorable").unwrap_or_default();
        if !list.split_whitespace().any(|p| p == prefix) {
            let joined = format!("{list} {prefix}");
            doc.set_attr_q(root, &format!("{mc}:Ignorable"), MC, joined.trim());
        }
    }
    prefix.to_string()
}

/// The first content position of a paragraph: the index after `w:pPr`.
pub(super) fn after_ppr(doc: &XmlDoc, p: NodeId) -> usize {
    doc.child(p, W, "pPr")
        .and_then(|x| doc.index_in_parent(x))
        .map_or(0, |i| i + 1)
}

/// Remove a run that holds nothing but formatting, and any inline wrapper
/// that is left empty by that.
pub(super) fn drop_empty_run(doc: &mut XmlDoc, run: NodeId) {
    if doc.elements(run).any(|c| !doc.is(c, W, "rPr")) {
        return;
    }
    let mut parent = doc.parent(run);
    doc.detach(run);
    while let Some(p) = parent {
        let wrapper = doc.ns(p) == W
            && matches!(
                doc.local(p),
                "hyperlink" | "ins" | "del" | "moveTo" | "moveFrom" | "smartTag"
            );
        if !wrapper || doc.elements(p).next().is_some() {
            break;
        }
        parent = doc.parent(p);
        doc.detach(p);
    }
}

// ---------------------------------------------------------------- package parts

impl DocxEngine {
    /// Parts that hold stories (document, headers, footers, notes, comments).
    pub(super) fn story_part_names(&self) -> Result<Vec<String>> {
        let mut parts: Vec<String> = self.stories()?.into_iter().map(|s| s.part).collect();
        for rel in ["footnotes", "endnotes", "comments"] {
            parts.extend(self.main_related(rel));
        }
        parts.sort();
        parts.dedup();
        Ok(parts)
    }

    /// Add a part next to the main document, with its content type and its
    /// relationship from the main document. Returns the part name.
    pub(super) fn new_main_part(
        &mut self,
        ctx: &mut OpCtx,
        stem: &str,
        rel_type: &str,
        content_type: &str,
        xml: String,
    ) -> Result<String> {
        let main = self.main_part().to_string();
        // new parts are written in the transitional namespaces
        let doc = self.doc(&main)?;
        let strict = doc.el(doc.root()).attrs.iter().any(|a| {
            a.name.starts_with("xmlns") && a.value().starts_with("http://purl.oclc.org/ooxml/")
        });
        drop(doc);
        if strict {
            return Err(crate::unsupported(format!(
                "this is a Strict Open XML document and it has no {stem} part yet; creating one is not supported. Save the document as a standard .docx in Word first"
            )));
        }
        let dir = main.rsplit_once('/').map_or("", |x| x.0);
        let mut n = 0usize;
        let (full, leaf) = loop {
            let leaf = if n == 0 {
                format!("{stem}.xml")
            } else {
                format!("{stem}{n}.xml")
            };
            let full = if dir.is_empty() {
                leaf.clone()
            } else {
                format!("{dir}/{leaf}")
            };
            if !self.pkg.has_part(&full) {
                break (full, leaf);
            }
            n += 1;
        };
        // the relationship and content-type parts are edited as text: write
        // pending tree edits first and forget their trees afterwards
        self.flush()?;
        self.pkg.add_part(&full, xml.into_bytes())?;
        lumeo_core::content_types::set_override(&mut self.pkg, &full, content_type)?;
        let rid = lumeo_core::rels::add_relationship(&mut self.pkg, &main, rel_type, &leaf)?;
        self.invalidate(&lumeo_core::rels::rels_part_for(&main));
        self.invalidate(lumeo_core::content_types::PART);
        ctx.side_effect(
            full.clone(),
            "part",
            None,
            Some(json!(format!(
                "created, with its content type and relationship {rid}"
            ))),
        );
        Ok(full)
    }

    /// The id of the style with this built-in name (or id), if the document
    /// has it.
    pub(super) fn style_id(&self, name: &str, kind: &str) -> Result<Option<String>> {
        Ok(self
            .styles()?
            .find(name)
            .filter(|s| s.kind == kind)
            .map(|s| s.id.clone()))
    }

    /// The id of a built-in style, added to the style sheet from `xml` when
    /// the document does not have it. `None`: there is no style sheet.
    /// `{base}` in `xml` is replaced by the default paragraph style's id.
    pub(super) fn ensure_style(
        &mut self,
        ctx: &mut OpCtx,
        name: &str,
        kind: &str,
        id: &str,
        xml: &str,
    ) -> Result<Option<String>> {
        if let Some(found) = self.style_id(name, kind)? {
            return Ok(Some(found));
        }
        let Some(part) = self.main_related("styles") else {
            return Ok(None);
        };
        let styles: Styles = self.styles()?;
        if styles.by_id.contains_key(id) {
            // the id is taken by a style of another kind: do without
            return Ok(None);
        }
        let base = styles
            .by_id
            .values()
            .find(|s| s.is_default && s.kind == "paragraph")
            .map_or("Normal", |s| s.id.as_str())
            .to_string();
        let doc = self.doc_mut(&part)?;
        let root = doc.root();
        // the id comes from the document: escape it for the attribute
        let base = lumeo_core::xml::escape_attr(&base);
        let node = graft(doc, root, &xml.replace("{base}", &base));
        doc.append(root, node);
        ctx.side_effect(
            part,
            "style",
            None,
            Some(json!(format!("{id} ({name}) added to the style sheet"))),
        );
        Ok(Some(id.to_string()))
    }

    /// The highest value `pick` returns over the elements of these parts.
    pub(super) fn max_id(
        &self,
        parts: &[String],
        pick: &dyn Fn(&XmlDoc, NodeId) -> Option<i64>,
    ) -> Result<Option<i64>> {
        let mut max: Option<i64> = None;
        for part in parts {
            let doc = self.doc(part)?;
            for n in live_descendants(&doc, doc.document()) {
                if let Some(v) = pick(&doc, n) {
                    max = Some(max.map_or(v, |m| m.max(v)));
                }
            }
        }
        Ok(max)
    }
}

/// An eight-digit hexadecimal id (`w14:paraId`, durable ids) above `max`,
/// kept below 0x7FFFFFFF as Word requires.
pub(super) fn hex_id(max: u32, taken: &dyn Fn(u32) -> bool) -> String {
    let mut next = max.wrapping_add(1);
    if next == 0 || next >= 0x7FFF_FFFF {
        next = 1;
    }
    while taken(next) {
        next += 1;
    }
    format!("{next:08X}")
}

// ---------------------------------------------------------------- settings

/// The children of `w:settings` in schema order.
const SETTINGS_ORDER: &[&str] = &[
    "writeProtection",
    "view",
    "zoom",
    "removePersonalInformation",
    "removeDateAndTime",
    "doNotDisplayPageBoundaries",
    "displayBackgroundShape",
    "printPostScriptOverText",
    "printFractionalCharacterWidth",
    "printFormsData",
    "embedTrueTypeFonts",
    "embedSystemFonts",
    "saveSubsetFonts",
    "saveFormsData",
    "mirrorMargins",
    "alignBordersAndEdges",
    "bordersDoNotSurroundHeader",
    "bordersDoNotSurroundFooter",
    "gutterAtTop",
    "hideSpellingErrors",
    "hideGrammaticalErrors",
    "activeWritingStyle",
    "proofState",
    "formsDesign",
    "attachedTemplate",
    "linkStyles",
    "stylePaneFormatFilter",
    "stylePaneSortMethod",
    "documentType",
    "mailMerge",
    "revisionView",
    "trackRevisions",
    "doNotTrackMoves",
    "doNotTrackFormatting",
    "documentProtection",
    "autoFormatOverride",
    "styleLockTheme",
    "styleLockQFSet",
    "defaultTabStop",
    "autoHyphenation",
    "consecutiveHyphenLimit",
    "hyphenationZone",
    "doNotHyphenateCaps",
    "showEnvelope",
    "summaryLength",
    "clickAndTypeStyle",
    "defaultTableStyle",
    "evenAndOddHeaders",
    "bookFoldRevPrinting",
    "bookFoldPrinting",
    "bookFoldPrintingSheets",
    "drawingGridHorizontalSpacing",
    "drawingGridVerticalSpacing",
    "displayHorizontalDrawingGridEvery",
    "displayVerticalDrawingGridEvery",
    "doNotUseMarginsForDrawingGridOrigin",
    "drawingGridHorizontalOrigin",
    "drawingGridVerticalOrigin",
    "doNotShadeFormData",
    "noPunctuationKerning",
    "characterSpacingControl",
    "printTwoOnOne",
    "strictFirstAndLastChars",
    "noLineBreaksAfter",
    "noLineBreaksBefore",
    "savePreviewPicture",
    "doNotValidateAgainstSchema",
    "saveInvalidXml",
    "ignoreMixedContent",
    "alwaysShowPlaceholderText",
    "doNotDemarcateInvalidXml",
    "saveXmlDataOnly",
    "useXSLTWhenSaving",
    "saveThroughXslt",
    "showXMLTags",
    "alwaysMergeEmptyNamespace",
    "updateFields",
    "hdrShapeDefaults",
    "footnotePr",
    "endnotePr",
    "compat",
    "docVars",
    "rsids",
    "mathPr",
    "attachedSchema",
    "themeFontLang",
    "clrSchemeMapping",
    "doNotIncludeSubdocsInStats",
    "doNotAutoCompressPictures",
    "forceUpgrade",
    "captions",
    "readModeInkLockDown",
    "smartTagType",
    "schemaLibrary",
    "shapeDefaults",
    "doNotEmbedSmartTags",
    "decimalSymbol",
    "listSeparator",
];

/// Put a new child of `w:settings` where the schema wants it.
pub(super) fn settings_put(doc: &mut XmlDoc, node: NodeId) {
    let rank = |l: &str| SETTINGS_ORDER.iter().position(|x| *x == l);
    let root = doc.root();
    let mine = rank(doc.local(node)).unwrap_or(usize::MAX);
    let before = doc
        .elements(root)
        .rfind(|&c| rank(doc.local(c)).is_some_and(|r| r < mine));
    match before {
        Some(b) => doc.insert_after(b, node),
        None => doc.insert(root, 0, node),
    }
}
