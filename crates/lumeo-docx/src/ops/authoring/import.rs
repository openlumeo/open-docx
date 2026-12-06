//! Copying content from another document.
//!
//! [`Importer`] copies elements of a source part into a part of this
//! document and brings along what they depend on, renumbered so that
//! nothing collides with what is already here:
//!
//! | in the copy                     | what happens                              |
//! |---------------------------------|-------------------------------------------|
//! | `w:pStyle`, `w:rStyle`, `w:tblStyle` | mapped to this document's style, or the style is imported (with the styles it is based on) |
//! | `w:numId`                       | the list is imported as a new list        |
//! | `r:id`, `r:embed`, `r:link`...  | the relationship is recreated; pictures and other embedded parts are copied |
//! | footnote / endnote references   | the note is imported under a new id       |
//! | comment ranges and references   | the comment is imported under a new id    |
//! | bookmarks                       | new ids; renamed when the name is taken, and the fields and links of the copy follow |
//! | revisions, content controls, drawings | new ids                             |
//! | section breaks, data bindings   | left behind (reported)                    |
//!
//! Pending tracked changes are carried as they are: the copy says what the
//! source says, with the same authors and dates.

use super::build::Built;
use super::notes::{comments_part, next_child_id, notes_part, side, NoteKind, Side};
use super::numbering::{fresh_nsid, next_ids, numbering_part, place as place_numbering};
use super::pkg;
use super::slot;
use super::xmlcopy::{copy_tree, copy_tree_without, element};
use crate::anchor::{clip, parse_address, Anchor, Loaded, Resolved};
use crate::names::{R, W, W14, W15, WP};
use crate::normalize::same_folded;
use crate::story::StoryKind;
use crate::track::{is_revision, Track};
use crate::{invalid, refuse, unsupported, DocxEngine};
use lumeo_core::xmltree::{NodeId, XmlDoc};
use lumeo_core::{FixOption, Package, RefusalKind, Result};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum StyleMode {
    /// A style both documents define takes this document's definition.
    Target,
    /// A style the source defines differently is imported under a new name.
    Source,
}

/// Open the document an op names in `source`.
pub(super) fn open_source(engine: &DocxEngine, op: &Value) -> Result<(DocxEngine, String)> {
    let path = op["source"]
        .as_str()
        .filter(|p| !p.trim().is_empty())
        .ok_or_else(|| {
            invalid(format!(
                "\"source\" must be the path of a .docx file, got {}",
                op["source"]
            ))
            .at("source")
        })?;
    let pkg = Package::open_path_with(path, engine.pkg.limits())?;
    let src = DocxEngine::from_package(pkg).map_err(|r| {
        let mut r = r;
        r.why = format!(
            "the source {path} cannot be read as a Word document: {}",
            r.why
        );
        r
    })?;
    Ok((src, path.to_string()))
}

fn val(doc: &XmlDoc, n: NodeId, child: &str) -> Option<String> {
    doc.attr(doc.child(n, W, child)?, W, "val")
}

fn style_by_id(doc: &XmlDoc, id: &str) -> Option<NodeId> {
    doc.elements(doc.root())
        .find(|&s| doc.is(s, W, "style") && doc.attr(s, W, "styleId").as_deref() == Some(id))
}

/// What a style is, without what it is called or linked to: enough to say
/// whether two definitions look the same.
fn canon(doc: &XmlDoc, node: NodeId, top: bool, out: &mut String) {
    let e = doc.el(node);
    out.push('<');
    out.push_str(e.local());
    out.push(' ');
    out.push_str(&e.ns.to_string());
    let mut attrs: Vec<(String, String)> = e
        .attrs
        .iter()
        .filter(|a| !a.name.starts_with("xmlns") && !a.local().starts_with("rsid"))
        .filter(|a| !(top && matches!(a.local(), "styleId" | "default" | "customStyle")))
        .map(|a| (format!("{}:{}", a.ns, a.local()), a.value()))
        .collect();
    attrs.sort();
    for (k, v) in attrs {
        out.push_str(&format!(" {k}={v:?}"));
    }
    out.push('>');
    let kids: Vec<NodeId> = doc.elements(node).collect();
    if kids.is_empty() {
        out.push_str(&doc.own_text(node));
    }
    for k in kids {
        if top
            && doc.ns(k) == W
            && matches!(
                doc.local(k),
                "name"
                    | "aliases"
                    | "basedOn"
                    | "next"
                    | "link"
                    | "rsid"
                    | "uiPriority"
                    | "semiHidden"
                    | "unhideWhenUsed"
                    | "qFormat"
                    | "locked"
                    | "hidden"
                    | "autoRedefine"
                    | "personal"
                    | "personalCompose"
                    | "personalReply"
            )
        {
            continue;
        }
        if doc.is(k, W, "numId") {
            continue;
        }
        canon(doc, k, false, out);
    }
    out.push_str("</>");
}

fn same_style(src: &XmlDoc, s: NodeId, dst: &XmlDoc, d: NodeId, depth: usize) -> bool {
    if src.attr(s, W, "type") != dst.attr(d, W, "type") {
        return false;
    }
    let (mut a, mut b) = (String::new(), String::new());
    canon(src, s, true, &mut a);
    canon(dst, d, true, &mut b);
    if a != b {
        return false;
    }
    match (val(src, s, "basedOn"), val(dst, d, "basedOn")) {
        (None, None) => true,
        (Some(x), Some(y)) if depth < 12 => match (style_by_id(src, &x), style_by_id(dst, &y)) {
            (Some(ps), Some(pd)) => same_style(src, ps, dst, pd, depth + 1),
            (None, None) => x == y,
            _ => false,
        },
        _ => false,
    }
}

/// Field kinds whose instruction names a bookmark.
const BOOKMARK_FIELDS: &[&str] = &[
    "REF",
    "PAGEREF",
    "NOTEREF",
    "HYPERLINK",
    "GOTOBUTTON",
    "TOC",
];

/// Rename bookmarks in a field instruction. `map` is old name (lower case)
/// to new name.
fn rename_in_instruction(instr: &str, map: &BTreeMap<String, String>) -> String {
    let trimmed = instr.trim_start();
    let formula = trimmed.starts_with('=');
    let kind = trimmed
        .split(|c: char| c.is_whitespace() || c == '\\')
        .next()
        .unwrap_or("")
        .to_ascii_uppercase();
    let implicit = map.contains_key(&kind.to_lowercase());
    if !(formula || implicit || BOOKMARK_FIELDS.contains(&kind.as_str())) {
        return instr.to_string();
    }
    let word = |c: char| c.is_alphanumeric() || c == '_';
    let chars: Vec<char> = instr.chars().collect();
    let mut out = String::with_capacity(instr.len() + 8);
    let mut i = 0;
    let mut first = !formula && !implicit;
    while i < chars.len() {
        let c = chars[i];
        if c == '"' {
            // a quoted argument that is exactly a bookmark name
            let end = chars[i + 1..]
                .iter()
                .position(|&x| x == '"')
                .map(|e| i + 1 + e);
            let Some(end) = end else {
                out.extend(&chars[i..]);
                break;
            };
            let inner: String = chars[i + 1..end].iter().collect();
            out.push('"');
            out.push_str(map.get(&inner.to_lowercase()).unwrap_or(&inner));
            out.push('"');
            i = end + 1;
        } else if c == '\\' {
            // a switch: the backslash and its letter
            out.push(c);
            i += 1;
            while i < chars.len() && !chars[i].is_whitespace() && chars[i] != '"' {
                out.push(chars[i]);
                i += 1;
            }
        } else if word(c) {
            let start = i;
            while i < chars.len() && word(chars[i]) {
                i += 1;
            }
            let token: String = chars[start..i].iter().collect();
            if first {
                // the field's own name
                first = false;
                out.push_str(&token);
            } else {
                out.push_str(map.get(&token.to_lowercase()).unwrap_or(&token));
            }
        } else {
            out.push(c);
            i += 1;
        }
    }
    out
}

/// The bookmark a REF, PAGEREF or NOTEREF field (or a HYPERLINK field with
/// `\l`) points at.
fn referenced_bookmark(instr: &str) -> impl Iterator<Item = String> {
    let mut words = instr.split_whitespace();
    let kind = words.next().unwrap_or("").to_ascii_uppercase();
    let name = match kind.as_str() {
        "REF" | "PAGEREF" | "NOTEREF" => words.find(|w| !w.starts_with('\\')),
        "HYPERLINK" => {
            let mut rest = words.skip_while(|w| !w.eq_ignore_ascii_case("\\l"));
            rest.next();
            rest.next()
        }
        _ => None,
    };
    name.map(|n| n.trim_matches('"').to_string())
        .filter(|n| !n.is_empty())
        .into_iter()
}

fn text_of(doc: &XmlDoc, node: NodeId) -> String {
    let mut s = String::new();
    for n in doc.descendants(node) {
        if doc.is(n, W, "t") {
            s.push_str(&doc.own_text(n));
        } else if doc.is(n, W, "tab") {
            s.push('\t');
        }
    }
    s
}

pub(super) struct Importer<'a> {
    src: &'a DocxEngine,
    mode: StyleMode,
    style_map: BTreeMap<String, String>,
    styles_added: BTreeSet<String>,
    /// Styles both documents define, differently, where this document's won.
    conflicts: BTreeSet<String>,
    num_map: BTreeMap<String, String>,
    abs_map: BTreeMap<String, String>,
    /// Copied parts: source part to part here.
    part_map: BTreeMap<String, String>,
    rel_map: BTreeMap<(String, String, String), String>,
    /// Bookmarks renamed: old name in lower case to new name.
    renamed: BTreeMap<String, String>,
    /// Bookmark names in use here, lower case.
    names: Option<BTreeSet<String>>,
    /// Names (as the source has them, lower case) of the bookmarks copied.
    copied_bookmarks: BTreeSet<String>,
    next_bookmark: Option<i64>,
    sdt_ids: Option<BTreeSet<String>>,
    next_docpr: Option<i64>,
    comment_map: BTreeMap<String, Option<String>>,
    note_map: BTreeMap<(bool, String), Option<String>>,
    /// Everything imported so far: part here and the copied nodes.
    fragments: Vec<(String, Vec<NodeId>)>,
    revisions: usize,
    authors: BTreeSet<String>,
    sections_dropped: usize,
    bindings_dropped: usize,
    comments: usize,
    pub notes: Vec<Side>,
    pub warnings: Vec<String>,
}

impl<'a> Importer<'a> {
    pub fn new(src: &'a DocxEngine, mode: StyleMode) -> Importer<'a> {
        Importer {
            src,
            mode,
            style_map: BTreeMap::new(),
            styles_added: BTreeSet::new(),
            conflicts: BTreeSet::new(),
            num_map: BTreeMap::new(),
            abs_map: BTreeMap::new(),
            part_map: BTreeMap::new(),
            rel_map: BTreeMap::new(),
            renamed: BTreeMap::new(),
            names: None,
            copied_bookmarks: BTreeSet::new(),
            next_bookmark: None,
            sdt_ids: None,
            next_docpr: None,
            comment_map: BTreeMap::new(),
            note_map: BTreeMap::new(),
            fragments: vec![],
            revisions: 0,
            authors: BTreeSet::new(),
            sections_dropped: 0,
            bindings_dropped: 0,
            comments: 0,
            notes: vec![],
            warnings: vec![],
        }
    }

    fn warn(&mut self, w: String) {
        if !self.warnings.contains(&w) {
            self.warnings.push(w);
        }
    }

    fn src_related(&self, short: &str) -> Result<Option<(String, Arc<XmlDoc>)>> {
        match self.src.main_related(short) {
            Some(part) => {
                let doc = self.src.doc(&part)?;
                Ok(Some((part, doc)))
            }
            None => Ok(None),
        }
    }

    // ------------------------------------------------------------ ids in use here

    /// Scan the story parts of this document once for the ids new content
    /// must not repeat.
    fn scan(&mut self, engine: &DocxEngine) -> Result<()> {
        if self.names.is_some() {
            return Ok(());
        }
        let mut names = BTreeSet::new();
        let mut sdt = BTreeSet::new();
        let (mut bookmark, mut docpr) = (0i64, 0i64);
        let mut parts: Vec<String> = engine.stories()?.into_iter().map(|s| s.part).collect();
        parts.sort();
        parts.dedup();
        for part in parts {
            let doc = engine.doc(&part)?;
            for n in doc.descendants(doc.document()) {
                let num = |ns: u8, a: &str| doc.attr(n, ns, a).and_then(|v| v.parse::<i64>().ok());
                if doc.is(n, W, "bookmarkStart") {
                    if let Some(name) = doc.attr(n, W, "name") {
                        names.insert(name.to_lowercase());
                    }
                    bookmark = bookmark.max(num(W, "id").unwrap_or(0));
                } else if doc.is(n, W, "bookmarkEnd") {
                    bookmark = bookmark.max(num(W, "id").unwrap_or(0));
                } else if doc.is(n, WP, "docPr") {
                    docpr = docpr.max(
                        doc.attr_q(n, "id")
                            .and_then(|v| v.parse().ok())
                            .unwrap_or(0),
                    );
                } else if doc.is(n, W, "id") && doc.parent(n).is_some_and(|p| doc.is(p, W, "sdtPr"))
                {
                    if let Some(v) = doc.attr(n, W, "val") {
                        sdt.insert(v);
                    }
                }
            }
        }
        self.names = Some(names);
        self.sdt_ids = Some(sdt);
        self.next_bookmark = Some(bookmark + 1);
        self.next_docpr = Some(docpr + 1);
        Ok(())
    }

    // ------------------------------------------------------------ styles

    /// The style here that stands for a style of the source, imported when
    /// this document has none that will do.
    fn map_style(&mut self, engine: &mut DocxEngine, id: &str) -> Result<String> {
        if let Some(m) = self.style_map.get(id) {
            return Ok(m.clone());
        }
        let Some((_, sdoc)) = self.src_related("styles")? else {
            return Ok(id.to_string());
        };
        let Some(s) = style_by_id(&sdoc, id) else {
            // the source names a style it does not define: Word ignores it
            return Ok(id.to_string());
        };
        let kind = sdoc.attr(s, W, "type").unwrap_or_default();
        let name = val(&sdoc, s, "name").unwrap_or_else(|| id.to_string());
        let part = super::notes::styles_part(engine, &mut self.notes)?;
        let tdoc = engine.doc(&part)?;
        let of_kind: Vec<NodeId> = tdoc
            .elements(tdoc.root())
            .filter(|&t| {
                tdoc.is(t, W, "style") && tdoc.attr(t, W, "type").as_deref() == Some(kind.as_str())
            })
            .collect();
        let name_of = |t: NodeId| val(&tdoc, t, "name").unwrap_or_default();
        let existing = of_kind
            .iter()
            .copied()
            .find(|&t| tdoc.attr(t, W, "styleId").as_deref() == Some(id))
            .or_else(|| {
                of_kind
                    .iter()
                    .copied()
                    .find(|&t| name_of(t).eq_ignore_ascii_case(&name))
            });
        if let Some(t) = existing {
            let same = same_style(&sdoc, s, &tdoc, t, 0);
            if same || self.mode == StyleMode::Target {
                if !same {
                    self.conflicts.insert(name.clone());
                }
                let to = tdoc.attr(t, W, "styleId").unwrap_or_else(|| id.to_string());
                self.style_map.insert(id.to_string(), to.clone());
                return Ok(to);
            }
            // an earlier import of the same definition will do
            let imported = format!("{} (imported", name.to_lowercase());
            if let Some(t) = of_kind.iter().copied().find(|&t| {
                name_of(t).to_lowercase().starts_with(&imported)
                    && same_style(&sdoc, s, &tdoc, t, 0)
            }) {
                let to = tdoc.attr(t, W, "styleId").unwrap_or_default();
                self.style_map.insert(id.to_string(), to.clone());
                return Ok(to);
            }
        }
        let all: Vec<NodeId> = tdoc
            .elements(tdoc.root())
            .filter(|&t| tdoc.is(t, W, "style"))
            .collect();
        let id_taken = |x: &str| {
            all.iter()
                .any(|&t| tdoc.attr(t, W, "styleId").as_deref() == Some(x))
        };
        let name_taken = |x: &str| all.iter().any(|&t| name_of(t).eq_ignore_ascii_case(x));
        let mut new_id = id.to_string();
        let mut n = 1;
        while id_taken(&new_id) {
            new_id = if n == 1 {
                format!("{id}Imported")
            } else {
                format!("{id}Imported{n}")
            };
            n += 1;
        }
        let mut new_name = name.clone();
        let mut n = 1;
        while name_taken(&new_name) {
            new_name = if n == 1 {
                format!("{name} (imported)")
            } else {
                format!("{name} (imported {n})")
            };
            n += 1;
        }
        drop(tdoc);
        self.style_map.insert(id.to_string(), new_id.clone());
        self.styles_added.insert(new_id.clone());
        let tdoc = engine.doc_mut(&part)?;
        let root = tdoc.root();
        let copy = copy_tree(tdoc, root, &sdoc, s)?;
        tdoc.set_attr(copy, W, "styleId", "w", &new_id);
        tdoc.remove_attr(copy, W, "default");
        match tdoc.child(copy, W, "name") {
            Some(n) => tdoc.set_attr(n, W, "val", "w", &new_name),
            None => {
                let n = tdoc.new_element(copy, W, "name", "w");
                tdoc.set_attr(n, W, "val", "w", &new_name);
                tdoc.insert(copy, 0, n);
            }
        }
        let last = tdoc.elements(root).rfind(|&x| tdoc.is(x, W, "style"));
        match last {
            Some(l) => tdoc.insert_after(l, copy),
            None => tdoc.append(root, copy),
        }
        // what the style itself leans on
        for link in ["basedOn", "next", "link"] {
            let tdoc = engine.doc(&part)?;
            let Some(n) = tdoc.child(copy, W, link) else {
                continue;
            };
            let old = tdoc.attr(n, W, "val").unwrap_or_default();
            drop(tdoc);
            let new = self.map_style(engine, &old)?;
            engine.doc_mut(&part)?.set_attr(n, W, "val", "w", &new);
        }
        let numbered: Vec<(NodeId, String)> = {
            let tdoc = engine.doc(&part)?;
            tdoc.descendants(copy)
                .into_iter()
                .filter(|&n| tdoc.is(n, W, "numId"))
                .filter_map(|n| Some((n, tdoc.attr(n, W, "val")?)))
                .collect()
        };
        for (n, old) in numbered {
            let new = self.map_num(engine, &old)?;
            engine.doc_mut(&part)?.set_attr(n, W, "val", "w", &new);
        }
        side(
            &mut self.notes,
            &part,
            "style",
            if new_id == id && new_name == name {
                format!("{name} imported from the source")
            } else {
                format!("{name} imported from the source as {new_name} ({new_id}): this document defines {name} differently")
            },
        );
        Ok(new_id)
    }

    // ------------------------------------------------------------ numbering

    /// A new list here for a list of the source.
    fn map_num(&mut self, engine: &mut DocxEngine, id: &str) -> Result<String> {
        if id == "0" {
            return Ok(id.to_string());
        }
        if let Some(m) = self.num_map.get(id) {
            return Ok(m.clone());
        }
        let found = match self.src_related("numbering")? {
            Some((_, sdoc)) => {
                let num = sdoc.elements(sdoc.root()).find(|&n| {
                    sdoc.is(n, W, "num") && sdoc.attr(n, W, "numId").as_deref() == Some(id)
                });
                num.and_then(|num| {
                    let abs_id = val(&sdoc, num, "abstractNumId")?;
                    let abs = sdoc.elements(sdoc.root()).find(|&a| {
                        sdoc.is(a, W, "abstractNum")
                            && sdoc.attr(a, W, "abstractNumId").as_ref() == Some(&abs_id)
                    })?;
                    Some((sdoc.clone(), num, abs_id, abs))
                })
            }
            None => None,
        };
        let Some((sdoc, num, abs_id, abs)) = found else {
            self.warn(format!(
                "the source uses list {id} but does not define it; those paragraphs are copied without numbering"
            ));
            self.num_map.insert(id.to_string(), "0".to_string());
            return Ok("0".to_string());
        };
        let part = numbering_part(engine, &mut self.notes)?;
        let new_abs = match self.abs_map.get(&abs_id) {
            Some(a) => a.clone(),
            None => {
                let tdoc = engine.doc_mut(&part)?;
                let (next_abs, _) = next_ids(tdoc);
                let root = tdoc.root();
                let copy = copy_tree(tdoc, root, &sdoc, abs)?;
                tdoc.set_attr(copy, W, "abstractNumId", "w", &next_abs.to_string());
                // two definitions with one nsid are one list to Word
                if let Some(nsid) = tdoc.child(copy, W, "nsid") {
                    let mine = tdoc.attr(nsid, W, "val").unwrap_or_default();
                    let clash = tdoc.elements(root).any(|a| {
                        tdoc.is(a, W, "abstractNum")
                            && val(tdoc, a, "nsid").is_some_and(|v| v.eq_ignore_ascii_case(&mine))
                    });
                    if clash {
                        let fresh = fresh_nsid(tdoc, next_abs);
                        tdoc.set_attr(nsid, W, "val", "w", &fresh);
                    }
                }
                let mut picture_bullets = false;
                for n in tdoc.descendants(copy) {
                    if tdoc.is(n, W, "lvlPicBulletId") {
                        tdoc.detach(n);
                        picture_bullets = true;
                    }
                }
                place_numbering(tdoc, copy);
                if picture_bullets {
                    self.warn(
                        "a picture bullet of the source list was not carried: those levels use the list's text bullet".to_string(),
                    );
                }
                let new = next_abs.to_string();
                self.abs_map.insert(abs_id.clone(), new.clone());
                for link in ["styleLink", "numStyleLink"] {
                    let tdoc = engine.doc(&part)?;
                    let Some(n) = tdoc.child(copy, W, link) else {
                        continue;
                    };
                    let old = tdoc.attr(n, W, "val").unwrap_or_default();
                    drop(tdoc);
                    let mapped = self.map_style(engine, &old)?;
                    engine.doc_mut(&part)?.set_attr(n, W, "val", "w", &mapped);
                }
                new
            }
        };
        let tdoc = engine.doc_mut(&part)?;
        let (_, next_num) = next_ids(tdoc);
        let root = tdoc.root();
        let copy = copy_tree(tdoc, root, &sdoc, num)?;
        tdoc.set_attr(copy, W, "numId", "w", &next_num.to_string());
        if let Some(a) = tdoc.child(copy, W, "abstractNumId") {
            tdoc.set_attr(a, W, "val", "w", &new_abs);
        }
        place_numbering(tdoc, copy);
        let new = next_num.to_string();
        self.num_map.insert(id.to_string(), new.clone());
        side(
            &mut self.notes,
            &part,
            "numbering",
            format!("list {new} added for the source's list {id} (its definition was copied)"),
        );
        Ok(new)
    }

    // ------------------------------------------------------------ relationships

    /// Copy a part of the source, with the parts it needs, and return its
    /// name here. A part with the same bytes that is already here is used.
    fn copy_part(&mut self, engine: &mut DocxEngine, src_part: &str) -> Result<String> {
        if let Some(p) = self.part_map.get(src_part) {
            return Ok(p.clone());
        }
        let bytes = self.src.pkg.part(src_part)?;
        let rels = lumeo_core::rels::relationships(&self.src.pkg, src_part)?;
        let (dir, file) = src_part.rsplit_once('/').unwrap_or(("", src_part));
        let (stem, ext) = file.rsplit_once('.').unwrap_or((file, "bin"));
        let stem = stem.trim_end_matches(|c: char| c.is_ascii_digit());
        // parts of the main document's folder go to this document's folder
        let src_main_dir = self.src.main_part().rsplit_once('/').map_or("", |x| x.0);
        let main_dir = engine
            .main_part()
            .rsplit_once('/')
            .map_or("", |x| x.0)
            .to_string();
        let dir = match dir.strip_prefix(src_main_dir) {
            Some(rest) if !src_main_dir.is_empty() => format!("{main_dir}{rest}"),
            _ => dir.to_string(),
        };
        if rels.is_empty() {
            let twin = engine.pkg.part_names().into_iter().find(|n| {
                n.rsplit_once('/').map_or("", |x| x.0) == dir
                    && n.rsplit('.')
                        .next()
                        .is_some_and(|e| e.eq_ignore_ascii_case(ext))
                    && engine.pkg.part(n).is_ok_and(|b| b == bytes)
            });
            if let Some(t) = twin {
                self.part_map.insert(src_part.to_string(), t.clone());
                return Ok(t);
            }
        }
        let name = pkg::free_name(
            engine,
            &dir,
            if stem.is_empty() { "part" } else { stem },
            ext,
        );
        let content_type = lumeo_core::content_types::ContentTypes::load(&self.src.pkg)?
            .type_of(src_part)
            .map(str::to_string)
            .ok_or_else(|| {
                unsupported(format!(
                    "the source part {src_part} has no content type, so it cannot be copied"
                ))
            })?;
        pkg::add_part(engine, &name, bytes.as_ref().clone(), &content_type)?;
        self.part_map.insert(src_part.to_string(), name.clone());
        side(
            &mut self.notes,
            &name,
            "part",
            format!("copied from the source ({src_part})"),
        );
        if !rels.is_empty() {
            // the copy keeps the relationship ids its content uses
            let esc = lumeo_core::xml::escape_attr;
            let mut xml = String::from("<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n<Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\">");
            for r in rels {
                let (target, mode) = if r.external {
                    (r.target.clone(), " TargetMode=\"External\"")
                } else {
                    let Some(target) = r.target_part.filter(|p| self.src.pkg.has_part(p)) else {
                        continue;
                    };
                    let copied = self.copy_part(engine, &target)?;
                    (pkg::relative_target(&name, &copied), "")
                };
                xml.push_str(&format!(
                    "<Relationship Id=\"{}\" Type=\"{}\" Target=\"{}\"{mode}/>",
                    esc(&r.id),
                    esc(&r.rel_type),
                    esc(&target)
                ));
            }
            xml.push_str("</Relationships>");
            let rels_part = lumeo_core::rels::rels_part_for(&name);
            engine.pkg.add_part(&rels_part, xml.into_bytes())?;
            engine.invalidate(&rels_part);
        }
        Ok(name)
    }

    /// The relationship of `dst_part` that stands for relationship `rid` of
    /// the source part.
    fn map_rel(
        &mut self,
        engine: &mut DocxEngine,
        src_part: &str,
        dst_part: &str,
        rid: &str,
    ) -> Result<String> {
        let key = (src_part.to_string(), dst_part.to_string(), rid.to_string());
        if let Some(r) = self.rel_map.get(&key) {
            return Ok(r.clone());
        }
        let rel = lumeo_core::rels::relationships(&self.src.pkg, src_part)?
            .into_iter()
            .find(|r| r.id == rid)
            .ok_or_else(|| {
                unsupported(format!(
                    "the source content uses relationship {rid}, which {src_part} does not define; the source file is damaged there"
                ))
                .at("source")
            })?;
        let new = if rel.external {
            pkg::external_rel(engine, dst_part, &rel.rel_type, &rel.target)?
        } else {
            let short = rel.short_type().to_string();
            const NOT_CARRIED: &[&str] = &[
                "header",
                "footer",
                "footnotes",
                "endnotes",
                "comments",
                "styles",
                "numbering",
                "settings",
                "customXml",
                "glossaryDocument",
                "officeDocument",
                "subDocument",
                "aFChunk",
                "attachedTemplate",
            ];
            let target = rel.target_part.clone().unwrap_or_default();
            if NOT_CARRIED.contains(&short.as_str()) || !self.src.pkg.has_part(&target) {
                return Err(unsupported(format!(
                    "the copied content embeds a part of kind '{short}' ({}), which cannot be carried into another document; leave that content out of the range",
                    rel.target
                ))
                .at("range"));
            }
            let part = self.copy_part(engine, &target)?;
            pkg::internal_rel(engine, dst_part, &rel.rel_type, &part)?
        };
        self.rel_map.insert(key, new.clone());
        Ok(new)
    }

    // ------------------------------------------------------------ comments and notes

    fn map_comment(&mut self, engine: &mut DocxEngine, id: &str) -> Result<Option<String>> {
        if let Some(m) = self.comment_map.get(id) {
            return Ok(m.clone());
        }
        let found = self.src_related("comments")?.and_then(|(part, doc)| {
            let c = doc.elements(doc.root()).find(|&c| {
                doc.is(c, W, "comment") && doc.attr(c, W, "id").as_deref() == Some(id)
            })?;
            Some((part, c))
        });
        let Some((src_part, node)) = found else {
            self.comment_map.insert(id.to_string(), None);
            return Ok(None);
        };
        let part = comments_part(engine, &mut self.notes)?;
        let new = {
            let doc = engine.doc(&part)?;
            next_child_id(&doc, "comment", 0).to_string()
        };
        self.comment_map.insert(id.to_string(), Some(new.clone()));
        let root = engine.doc(&part)?.root();
        let copies = self.import(engine, &src_part, &[node], &part, root)?;
        let doc = engine.doc_mut(&part)?;
        for c in copies {
            doc.set_attr(c, W, "id", "w", &new);
            doc.append(root, c);
        }
        self.comments += 1;
        Ok(Some(new))
    }

    fn map_note(
        &mut self,
        engine: &mut DocxEngine,
        kind: NoteKind,
        id: &str,
    ) -> Result<Option<String>> {
        let key = (kind == NoteKind::Footnote, id.to_string());
        if let Some(m) = self.note_map.get(&key) {
            return Ok(m.clone());
        }
        let w = kind.word();
        let found = self.src_related(&format!("{w}s"))?.and_then(|(part, doc)| {
            let n = doc.elements(doc.root()).find(|&n| {
                doc.is(n, W, w)
                    && doc.attr(n, W, "id").as_deref() == Some(id)
                    && !matches!(doc.attr(n, W, "type").as_deref(), Some(t) if t != "normal")
            })?;
            Some((part, n))
        });
        let Some((src_part, node)) = found else {
            self.note_map.insert(key, None);
            return Ok(None);
        };
        let part = notes_part(engine, kind, &mut self.notes)?;
        let new = {
            let doc = engine.doc(&part)?;
            next_child_id(&doc, w, 1).to_string()
        };
        self.note_map.insert(key, Some(new.clone()));
        let root = engine.doc(&part)?.root();
        let copies = self.import(engine, &src_part, &[node], &part, root)?;
        let doc = engine.doc_mut(&part)?;
        for c in copies {
            doc.set_attr(c, W, "id", "w", &new);
            doc.append(root, c);
        }
        Ok(Some(new))
    }

    // ------------------------------------------------------------ the copy

    /// Copy elements of a source part into `dst_part`, detached, for
    /// insertion under `ctx`, and bring along what they depend on.
    pub fn import(
        &mut self,
        engine: &mut DocxEngine,
        src_part: &str,
        nodes: &[NodeId],
        dst_part: &str,
        ctx: NodeId,
    ) -> Result<Vec<NodeId>> {
        self.scan(engine)?;
        let sdoc = self.src.doc(src_part)?;
        let mut copies = vec![];
        {
            let dst = engine.doc_mut(dst_part)?;
            for &n in nodes {
                if sdoc.is_element(n) {
                    // paragraph ids are unique in a document: Word gives new ones
                    copies.push(copy_tree_without(dst, ctx, &sdoc, n, |ns, local| {
                        ns == W14 && matches!(local, "paraId" | "textId")
                    })?);
                }
            }
        }
        self.rewrite(engine, src_part, dst_part, &copies)?;
        self.fragments.push((dst_part.to_string(), copies.clone()));
        Ok(copies)
    }

    fn rewrite(
        &mut self,
        engine: &mut DocxEngine,
        src_part: &str,
        dst_part: &str,
        copies: &[NodeId],
    ) -> Result<()> {
        let all = |doc: &XmlDoc| -> Vec<NodeId> {
            let mut v = vec![];
            for &c in copies {
                v.push(c);
                v.extend(doc.descendants(c));
            }
            v
        };
        // 1. what is left behind, and the bookmarks that survive whole
        let mut bookmark_ids: BTreeMap<String, String> = BTreeMap::new();
        {
            let doc = engine.doc_mut(dst_part)?;
            let nodes = all(doc);
            let ids = |local: &str| -> BTreeSet<String> {
                nodes
                    .iter()
                    .filter(|&&n| doc.is(n, W, local))
                    .filter_map(|&n| doc.attr(n, W, "id"))
                    .collect()
            };
            let (starts, ends) = (ids("bookmarkStart"), ids("bookmarkEnd"));
            let referenced = ids("commentReference");
            for &n in &nodes {
                if doc.ns(n) == W
                    && doc.local(n) == "sectPr"
                    && doc.parent(n).is_some_and(|p| doc.is(p, W, "pPr"))
                {
                    doc.detach(n);
                    self.sections_dropped += 1;
                } else if doc.local(n) == "dataBinding" && matches!(doc.ns(n), W | W15) {
                    doc.detach(n);
                    self.bindings_dropped += 1;
                } else if doc.is(n, W, "bookmarkStart") || doc.is(n, W, "bookmarkEnd") {
                    let id = doc.attr(n, W, "id").unwrap_or_default();
                    let whole = starts.contains(&id) && ends.contains(&id);
                    let go_back = doc.attr(n, W, "name").as_deref() == Some("_GoBack");
                    if !whole || go_back {
                        doc.detach(n);
                    }
                } else if (doc.is(n, W, "commentRangeStart") || doc.is(n, W, "commentRangeEnd"))
                    && !doc
                        .attr(n, W, "id")
                        .is_some_and(|id| referenced.contains(&id))
                {
                    // half a comment: its reference is outside the copy
                    doc.detach(n);
                } else if doc.is(n, W, "altChunk") {
                    return Err(unsupported(
                        "the range holds an embedded document (w:altChunk), which cannot be carried into another document",
                    )
                    .at("range"));
                }
            }
            // a detached bookmark start takes its end with it
            let kept: BTreeSet<String> = all(doc)
                .into_iter()
                .filter(|&n| doc.is(n, W, "bookmarkStart"))
                .filter_map(|n| doc.attr(n, W, "id"))
                .collect();
            for n in all(doc) {
                if doc.is(n, W, "bookmarkEnd")
                    && !doc.attr(n, W, "id").is_some_and(|i| kept.contains(&i))
                {
                    doc.detach(n);
                }
            }
        }
        // 2. everything that names something outside the copy
        let nodes = all(&*engine.doc(dst_part)?);
        let mut range_ids: BTreeMap<String, String> = BTreeMap::new();
        for n in nodes {
            let doc = engine.doc(dst_part)?;
            let (ns, local) = (doc.ns(n), doc.local(n).to_string());
            let attr = |a: &str| doc.attr(n, W, a);
            let rel_attrs: Vec<(String, String)> = doc
                .el(n)
                .attrs
                .iter()
                .filter(|a| a.ns == R && !a.name.starts_with("xmlns"))
                .map(|a| (a.name.clone(), a.value()))
                .filter(|(_, v)| !v.is_empty())
                .collect();
            let parent = doc.parent(n);
            let parent_is = |l: &str| parent.is_some_and(|p| doc.is(p, W, l));
            enum Do {
                Nothing,
                Style(String),
                Num(String),
                BookmarkStart(String, String),
                BookmarkEnd(String),
                Comment(String),
                Note(NoteKind, String),
                Revision,
                RangeEnd(String),
                Sdt(String),
                DocPr,
            }
            let todo = if ns == W {
                match local.as_str() {
                    "pStyle" | "rStyle" | "tblStyle" => attr("val").map_or(Do::Nothing, Do::Style),
                    "numId" if parent_is("numPr") => attr("val").map_or(Do::Nothing, Do::Num),
                    "bookmarkStart" => Do::BookmarkStart(
                        attr("id").unwrap_or_default(),
                        attr("name").unwrap_or_default(),
                    ),
                    "bookmarkEnd" => Do::BookmarkEnd(attr("id").unwrap_or_default()),
                    "commentRangeStart" | "commentRangeEnd" | "commentReference" => {
                        Do::Comment(attr("id").unwrap_or_default())
                    }
                    "footnoteReference" => {
                        Do::Note(NoteKind::Footnote, attr("id").unwrap_or_default())
                    }
                    "endnoteReference" => {
                        Do::Note(NoteKind::Endnote, attr("id").unwrap_or_default())
                    }
                    "id" if parent_is("sdtPr") => attr("val").map_or(Do::Nothing, Do::Sdt),
                    l if l.ends_with("RangeEnd") && !l.starts_with("comment") => {
                        Do::RangeEnd(attr("id").unwrap_or_default())
                    }
                    _ if is_revision(&doc, n) => Do::Revision,
                    _ => Do::Nothing,
                }
            } else if ns == WP && local == "docPr" {
                Do::DocPr
            } else {
                Do::Nothing
            };
            let author = doc.attr(n, W, "author");
            drop(doc);
            match todo {
                Do::Nothing => {}
                Do::Style(old) => {
                    let new = self.map_style(engine, &old)?;
                    if new != old {
                        engine.doc_mut(dst_part)?.set_attr(n, W, "val", "w", &new);
                    }
                }
                Do::Num(old) => {
                    let new = self.map_num(engine, &old)?;
                    if new != old {
                        engine.doc_mut(dst_part)?.set_attr(n, W, "val", "w", &new);
                    }
                }
                Do::BookmarkStart(old_id, name) => {
                    let new_id = self.next_bookmark.expect("scanned");
                    self.next_bookmark = Some(new_id + 1);
                    bookmark_ids.insert(old_id, new_id.to_string());
                    let names = self.names.as_mut().expect("scanned");
                    let mut new_name = name.clone();
                    let mut k = 1;
                    while names.contains(&new_name.to_lowercase()) {
                        // Word allows 40 characters
                        let base: String = name.chars().take(36).collect();
                        new_name = format!("{base}_{k}");
                        k += 1;
                    }
                    names.insert(new_name.to_lowercase());
                    self.copied_bookmarks.insert(name.to_lowercase());
                    let doc = engine.doc_mut(dst_part)?;
                    doc.set_attr(n, W, "id", "w", &new_id.to_string());
                    if new_name != name {
                        doc.set_attr(n, W, "name", "w", &new_name);
                        self.renamed.insert(name.to_lowercase(), new_name.clone());
                        side(
                            &mut self.notes,
                            dst_part,
                            "bookmark",
                            format!("{name} copied as {new_name}: this document already has a bookmark {name}; references inside the copy follow"),
                        );
                    }
                }
                Do::BookmarkEnd(old_id) => {
                    let doc = engine.doc_mut(dst_part)?;
                    match bookmark_ids.get(&old_id) {
                        Some(new) => doc.set_attr(n, W, "id", "w", new),
                        None => doc.detach(n),
                    }
                }
                Do::Comment(old) => match self.map_comment(engine, &old)? {
                    Some(new) => engine.doc_mut(dst_part)?.set_attr(n, W, "id", "w", &new),
                    None => engine.doc_mut(dst_part)?.detach(n),
                },
                Do::Note(kind, old) => match self.map_note(engine, kind, &old)? {
                    Some(new) => engine.doc_mut(dst_part)?.set_attr(n, W, "id", "w", &new),
                    None => {
                        engine.doc_mut(dst_part)?.detach(n);
                        self.warn(format!(
                            "a {} reference of the source points at a note the source does not hold; it was not copied",
                            kind.word()
                        ));
                    }
                },
                Do::Revision => {
                    // one id at a time: a note or comment copied on the way takes its own
                    let new = engine.next_revision_id()?.to_string();
                    let doc = engine.doc_mut(dst_part)?;
                    if local.ends_with("RangeStart") {
                        if let Some(old) = doc.attr(n, W, "id") {
                            range_ids.insert(old, new.clone());
                        }
                    }
                    doc.set_attr(n, W, "id", "w", &new);
                    self.revisions += 1;
                    if let Some(a) = author {
                        self.authors.insert(a);
                    }
                }
                Do::RangeEnd(old) => {
                    if let Some(new) = range_ids.get(&old) {
                        engine.doc_mut(dst_part)?.set_attr(n, W, "id", "w", new);
                    }
                }
                Do::Sdt(old) => {
                    let used = self.sdt_ids.as_mut().expect("scanned");
                    if used.contains(&old) {
                        let mut k: i64 = old.parse::<i64>().unwrap_or(1000).max(1);
                        while used.contains(&k.to_string()) {
                            k += 1;
                        }
                        used.insert(k.to_string());
                        engine
                            .doc_mut(dst_part)?
                            .set_attr(n, W, "val", "w", &k.to_string());
                    } else {
                        used.insert(old);
                    }
                }
                Do::DocPr => {
                    let new = self.next_docpr.expect("scanned");
                    self.next_docpr = Some(new + 1);
                    engine.doc_mut(dst_part)?.set_attr_q(
                        n,
                        "id",
                        crate::names::NS_NONE,
                        &new.to_string(),
                    );
                }
            }
            for (name, rid) in rel_attrs {
                let new = self.map_rel(engine, src_part, dst_part, &rid)?;
                if new != rid {
                    engine.doc_mut(dst_part)?.set_attr_q(n, &name, R, &new);
                }
            }
        }
        Ok(())
    }

    /// After everything is imported: let fields and links follow renamed
    /// bookmarks, settle the imported lists, and say what was left behind.
    pub fn finish(&mut self, engine: &mut DocxEngine) -> Result<()> {
        // fields and links follow a renamed bookmark; one that points at a
        // bookmark outside the copy is reported
        let mut outside: BTreeSet<String> = BTreeSet::new();
        for (part, roots) in self.fragments.clone() {
            let doc = engine.doc_mut(&part)?;
            let mut open: Vec<(Vec<NodeId>, bool)> = vec![];
            for root in roots {
                let mut nodes = vec![root];
                nodes.extend(doc.descendants(root));
                for n in nodes {
                    if doc.is(n, W, "hyperlink") {
                        let Some(anchor) = doc.attr(n, W, "anchor") else {
                            continue;
                        };
                        if !self.copied_bookmarks.contains(&anchor.to_lowercase()) {
                            outside.insert(anchor);
                        } else if let Some(new) = self.renamed.get(&anchor.to_lowercase()) {
                            doc.set_attr(n, W, "anchor", "w", new);
                        }
                    } else if doc.is(n, W, "fldSimple") {
                        if let Some(i) = doc.attr(n, W, "instr") {
                            outside
                                .extend(referenced_bookmark(&i).filter(|b| {
                                    !self.copied_bookmarks.contains(&b.to_lowercase())
                                }));
                            let new = rename_in_instruction(&i, &self.renamed);
                            if new != i {
                                doc.set_attr(n, W, "instr", "w", &new);
                            }
                        }
                    } else if doc.is(n, W, "fldChar") {
                        match doc.attr(n, W, "fldCharType").as_deref() {
                            Some("begin") => open.push((vec![], false)),
                            Some("separate") => {
                                if let Some(f) = open.last_mut() {
                                    f.1 = true;
                                }
                            }
                            Some("end") => {
                                let Some((parts, _)) = open.pop() else {
                                    continue;
                                };
                                let whole: String =
                                    parts.iter().map(|&p| doc.own_text(p)).collect();
                                outside.extend(referenced_bookmark(&whole).filter(|b| {
                                    !self.copied_bookmarks.contains(&b.to_lowercase())
                                }));
                                let new = rename_in_instruction(&whole, &self.renamed);
                                if new == whole {
                                    continue;
                                }
                                // the instruction is rewritten into its first piece;
                                // the pieces after it go, with the runs that held
                                // nothing else
                                for (i, &p) in parts.iter().enumerate() {
                                    if i == 0 {
                                        doc.set_text(p, &new);
                                        doc.set_attr_q(
                                            p,
                                            "xml:space",
                                            crate::names::NS_XML,
                                            "preserve",
                                        );
                                        continue;
                                    }
                                    let run = doc.parent(p);
                                    doc.detach(p);
                                    if let Some(run) = run.filter(|&r| {
                                        doc.is(r, W, "r")
                                            && doc.elements(r).all(|c| doc.is(c, W, "rPr"))
                                    }) {
                                        doc.detach(run);
                                    }
                                }
                            }
                            _ => {}
                        }
                    } else if doc.is(n, W, "instrText") {
                        if let Some(f) = open.last_mut().filter(|f| !f.1) {
                            f.0.push(n);
                        }
                    }
                }
            }
        }
        if !outside.is_empty() {
            let here = self.names.clone().unwrap_or_default();
            let (found, missing): (Vec<String>, Vec<String>) = outside
                .into_iter()
                .partition(|b| here.contains(&b.to_lowercase()));
            if !missing.is_empty() {
                self.warn(format!(
                    "the copy holds cross-references or links to bookmark(s) that were not in the copied range and do not exist in this document ({}); Word will show them as broken until the bookmark is added or the reference removed",
                    missing.join(", ")
                ));
            }
            if !found.is_empty() {
                self.warn(format!(
                    "the copy holds cross-references or links to bookmark(s) that were not in the copied range ({}); they now point at this document's own bookmark of that name",
                    found.join(", ")
                ));
            }
        }
        // a level stays linked to a style only when that style came along
        if !self.abs_map.is_empty() {
            if let Some(part) = pkg::related(engine, engine.main_part(), "numbering")? {
                let added: BTreeSet<String> = self.abs_map.values().cloned().collect();
                let doc = engine.doc_mut(&part)?;
                let root = doc.root();
                for abs in doc.elements(root).collect::<Vec<_>>() {
                    if !doc.is(abs, W, "abstractNum")
                        || !doc
                            .attr(abs, W, "abstractNumId")
                            .is_some_and(|i| added.contains(&i))
                    {
                        continue;
                    }
                    for n in doc.descendants(abs) {
                        if !doc.is(n, W, "pStyle") {
                            continue;
                        }
                        let old = doc.attr(n, W, "val").unwrap_or_default();
                        match self
                            .style_map
                            .get(&old)
                            .filter(|m| self.styles_added.contains(*m))
                        {
                            Some(new) => doc.set_attr(n, W, "val", "w", new),
                            None => doc.detach(n),
                        }
                    }
                }
            }
        }
        if !self.conflicts.is_empty() {
            let names: Vec<String> = self.conflicts.iter().take(12).cloned().collect();
            self.warn(format!(
                "{} style(s) are defined differently in the source and in this document ({}); the copied content takes this document's definition. Send \"styles\": \"source\" to import the source's definitions under new names and keep the look of the copy",
                self.conflicts.len(),
                names.join(", ")
            ));
        }
        if self.mode == StyleMode::Source && !self.fragments.is_empty() {
            // text without a style of its own follows the document it is in
            let own = |e: &DocxEngine| -> Result<String> {
                let Some(part) = e.main_related("styles") else {
                    return Ok(String::new());
                };
                let doc = e.doc(&part)?;
                let mut out = String::new();
                for n in doc.elements(doc.root()) {
                    let default_paragraph = doc.is(n, W, "style")
                        && doc.attr(n, W, "type").as_deref() == Some("paragraph")
                        && matches!(
                            doc.attr(n, W, "default").as_deref(),
                            Some("1" | "true" | "on")
                        );
                    if doc.is(n, W, "docDefaults") || default_paragraph {
                        canon(&doc, n, true, &mut out);
                    }
                }
                Ok(out)
            };
            if own(self.src)? != own(engine)? {
                self.warn(
                    "the two documents have different defaults (the font, size or spacing of text that has no style of its own): copied text without a style follows this document's defaults".to_string(),
                );
            }
        }
        if self.revisions > 0 {
            let authors: Vec<String> = self.authors.iter().cloned().collect();
            self.warn(format!(
                "the copied content holds {} pending tracked change(s) (by {}); they were carried as they are and can be accepted or rejected in this document",
                self.revisions,
                if authors.is_empty() { "unnamed authors".to_string() } else { authors.join(", ") }
            ));
        }
        if self.sections_dropped > 0 {
            self.warn(format!(
                "{} section break(s) of the source were not carried: the copied content takes the page setup, headers and footers of the section it lands in (copy_headers_footers brings headers and footers over)",
                self.sections_dropped
            ));
        }
        if self.bindings_dropped > 0 {
            self.warn(format!(
                "{} content control(s) were bound to custom XML data of the source; the binding was not carried, the controls keep the text they showed",
                self.bindings_dropped
            ));
        }
        if self.comments > 0 {
            self.warn(format!(
                "{} comment(s) came along with the copied text; reply threads and resolved marks were not carried, each comment stands on its own",
                self.comments
            ));
        }
        Ok(())
    }
}

// ---------------------------------------------------------------- what to copy

fn range_shape() -> &'static str {
    "\"range\" is an address in the source (\"p3-p9\", \"p4\", \"t2\", \"header1\"), {\"from\": anchor, \"to\": anchor, \"inclusive\": true|false}, or {\"section\": \"Heading text\"}; leave it out to copy the whole body"
}

/// Children of the deepest container that holds both paragraphs, from the
/// one holding `a` to the one holding `b`.
fn between(doc: &XmlDoc, a: NodeId, b: NodeId, inclusive: bool, what: &str) -> Result<Vec<NodeId>> {
    let mut container = None;
    let mut cur = doc.parent(a);
    while let Some(c) = cur {
        if doc.is_ancestor_or_self(c, b) {
            container = Some(c);
            break;
        }
        cur = doc.parent(c);
    }
    let c = container
        .ok_or_else(|| invalid(format!("{what}: the two ends are not in one story")).at("range"))?;
    if doc.is(c, W, "tbl") || doc.is(c, W, "tr") {
        return Err(invalid(format!(
            "{what}: the two ends are in different cells of one table; copy the whole table by its address (\"range\": \"t2\") or a range inside one cell"
        ))
        .at("range"));
    }
    let kids: Vec<NodeId> = doc.elements(c).collect();
    let pos = |n: NodeId| kids.iter().position(|&k| doc.is_ancestor_or_self(k, n));
    let (Some(ia), Some(ib)) = (pos(a), pos(b)) else {
        return Err(invalid(format!("{what}: the range could not be located")).at("range"));
    };
    if ib < ia {
        return Err(invalid(format!(
            "{what}: \"to\" comes before \"from\" in the source"
        ))
        .at("range.to"));
    }
    if inclusive && ia != ib {
        // an end inside a table stands for the table only when it is the
        // table's own first or last paragraph
        for (edge, end, first) in [(kids[ia], a, true), (kids[ib], b, false)] {
            if !doc.is(edge, W, "tbl") {
                continue;
            }
            let paras: Vec<NodeId> = doc
                .descendants(edge)
                .into_iter()
                .filter(|&n| doc.is(n, W, "p") && doc.ancestor(n, W, "txbxContent").is_none())
                .collect();
            let whole = if first {
                paras.first() == Some(&end)
            } else {
                paras.last() == Some(&end)
            };
            if !whole {
                return Err(invalid(format!(
                    "{what}: the range {} part-way through a table; a table is copied whole. Let the range {} the table's {} paragraph, or copy the table by its address (\"range\": \"t2\")",
                    if first { "starts" } else { "ends" },
                    if first { "start at" } else { "end at" },
                    if first { "first" } else { "last" },
                ))
                .at("range"));
            }
        }
    }
    let picked: Vec<NodeId> = if inclusive {
        kids[ia..=ib].to_vec()
    } else if ib > ia {
        kids[ia + 1..ib].to_vec()
    } else {
        vec![]
    };
    Ok(picked
        .into_iter()
        .filter(|&k| !doc.is(k, W, "sectPr"))
        .collect())
}

/// The elements of the source an op's `range` names: `(part, story kind,
/// nodes, words for the receipt)`.
fn select(src: &DocxEngine, op: &Value) -> Result<(String, Vec<NodeId>, String)> {
    let styles = src.styles()?;
    let whole = |story: &str| -> Result<(String, Vec<NodeId>, String)> {
        let s = src.story(story)?;
        let doc = src.doc(&s.part)?;
        let nodes = doc
            .elements(s.root)
            .filter(|&k| !doc.is(k, W, "sectPr"))
            .collect();
        Ok((s.part.clone(), nodes, format!("the whole {}", s.name)))
    };
    let in_source = |r: lumeo_core::Refusal| {
        let mut r = r;
        r.why = format!("in the source document: {}", r.why);
        // the fixes of a refusal about the source are ops for this document
        for o in &mut r.options {
            for x in &mut o.ops {
                let mut full = op.clone();
                full["range"] = x.clone();
                *x = full;
            }
            o.call = None;
        }
        r.options.retain(|o| !o.ops.is_empty());
        r
    };
    match op.get("range") {
        None | Some(Value::Null) => whole("body"),
        Some(Value::String(s)) => {
            let addr = parse_address(s).ok_or_else(|| {
                invalid(format!(
                    "\"range\": \"{s}\" is not an address. {}",
                    range_shape()
                ))
                .at("range")
            })?;
            let story_name = addr.story.as_deref().unwrap_or("body");
            let Some(place) = &addr.place else {
                return whole(story_name);
            };
            let story = src.story(story_name).map_err(in_source)?;
            let loaded = src.load_story(&story, &styles)?;
            let doc = &*loaded.doc;
            let nodes = match loaded.resolve(place, "range").map_err(in_source)? {
                Resolved::Paras(set) => {
                    let (Some(&a), Some(&b)) = (set.first(), set.last()) else {
                        return Err(invalid("\"range\" names no paragraph of the source").at("range"));
                    };
                    between(doc, loaded.model.paras[a].node, loaded.model.paras[b].node, true, s)?
                }
                Resolved::Table(t) => vec![t],
                Resolved::Cell(c) => doc.elements(c).filter(|&k| !doc.is(k, W, "tcPr")).collect(),
                Resolved::Row(..) => {
                    return Err(invalid(format!(
                        "\"range\": \"{s}\" names a table row; a row is copied with its table (\"t2\") or cell by cell (\"t2/r1/c1\")"
                    ))
                    .at("range"))
                }
            };
            Ok((story.part.clone(), nodes, format!("{s} of the source")))
        }
        Some(Value::Object(m)) => {
            if let Some(k) = m
                .keys()
                .find(|k| !matches!(k.as_str(), "from" | "to" | "inclusive" | "section"))
            {
                return Err(invalid(format!(
                    "unknown field '{k}' in \"range\". {}",
                    range_shape()
                ))
                .at(format!("range.{k}")));
            }
            if let Some(h) = m.get("section") {
                let text = h.as_str().filter(|t| !t.trim().is_empty()).ok_or_else(|| {
                    invalid(format!(
                        "range.section must be the text of a heading of the source, got {h}"
                    ))
                    .at("range.section")
                })?;
                if m.len() > 1 {
                    return Err(invalid("range.section stands alone; from / to / inclusive name another kind of range").at("range"));
                }
                let story = src.story("body")?;
                let loaded = src.load_story(&story, &styles)?;
                let hits: Vec<&crate::anchor::Heading> = loaded
                    .headings
                    .iter()
                    .filter(|x| same_folded(&x.text, text))
                    .collect();
                let heading = match hits.as_slice() {
                    [one] => *one,
                    [] => {
                        let names: Vec<String> = loaded
                            .headings
                            .iter()
                            .take(30)
                            .map(|x| clip(&x.text, 50))
                            .collect();
                        return Err(refuse(
                            RefusalKind::TargetNotFound,
                            format!(
                                "the source has no heading '{text}'. Its headings: {}",
                                names.join(" | ")
                            ),
                        )
                        .at("range.section"));
                    }
                    many => {
                        let mut r = refuse(
                            RefusalKind::AmbiguousTarget,
                            format!(
                                "the source has {} headings '{text}'; name the paragraphs instead",
                                many.len()
                            ),
                        )
                        .at("range.section");
                        for x in many.iter().take(8) {
                            let span = loaded.section(x);
                            let mut fixed = op.clone();
                            fixed["range"] = json!(format!("p{}-p{}", span.start + 1, span.end));
                            r = r.with_option(FixOption::ops(
                                format!("the section that starts at {}", loaded.address(x.para)),
                                vec![fixed],
                            ));
                        }
                        return Err(r);
                    }
                };
                let span = loaded.section(heading);
                let nodes = between(
                    &loaded.doc,
                    loaded.model.paras[span.start].node,
                    loaded.model.paras[span.end - 1].node,
                    true,
                    "range.section",
                )?;
                return Ok((
                    story.part.clone(),
                    nodes,
                    format!("the section '{}' of the source", clip(text, 60)),
                ));
            }
            let (Some(from), Some(to)) = (m.get("from"), m.get("to")) else {
                return Err(invalid(format!(
                    "\"range\" needs \"from\" and \"to\" (or \"section\"). {}",
                    range_shape()
                ))
                .at("range"));
            };
            let as_op = Value::Object(m.clone());
            let resolve = |v: &Value, field: &str| -> Result<(Loaded, usize)> {
                let a = Anchor::parse(v, field).map_err(|mut r| {
                    r.location = Some(format!("range.{field}"));
                    r
                })?;
                src.resolve_paragraph(&a, &as_op, field).map_err(|r| {
                    let mut r = in_source(r);
                    r.location = Some(format!("range.{field}"));
                    r
                })
            };
            let (l1, a) = resolve(from, "from")?;
            let (l2, b) = resolve(to, "to")?;
            if l1.story.name != l2.story.name {
                return Err(invalid(format!(
                    "range.from is in {} and range.to is in {} of the source; a range lies in one story",
                    l1.story.name, l2.story.name
                ))
                .at("range.to"));
            }
            let inclusive = match m.get("inclusive") {
                Some(Value::Bool(b)) => *b,
                None | Some(Value::Null) => {
                    let with = |v: bool| {
                        let mut o = op.clone();
                        o["range"]["inclusive"] = json!(v);
                        o
                    };
                    return Err(invalid(format!(
                        "say whether the range includes its two end paragraphs ({} and {} of the source): \"inclusive\": true copies them too, false copies only what lies between them",
                        l1.address(a),
                        l1.address(b)
                    ))
                    .at("range.inclusive")
                    .with_option(FixOption::ops("Copy only what lies between the two paragraphs", vec![with(false)]))
                    .with_option(FixOption::ops("Copy the two paragraphs and everything between them", vec![with(true)])));
                }
                Some(other) => {
                    return Err(invalid(format!(
                        "range.inclusive must be true or false, got {other}"
                    ))
                    .at("range.inclusive"))
                }
            };
            let nodes = between(
                &l1.doc,
                l1.model.paras[a].node,
                l1.model.paras[b].node,
                inclusive,
                "range",
            )?;
            if nodes.is_empty() {
                return Err(invalid(format!(
                    "there is nothing between {} and {} of the source",
                    l1.address(a),
                    l1.address(b)
                ))
                .at("range.inclusive"));
            }
            Ok((
                l1.story.part.clone(),
                nodes,
                format!(
                    "{} to {} of the source{}",
                    l1.address(a),
                    l1.address(b),
                    if inclusive {
                        ""
                    } else {
                        " (the two ends left out)"
                    }
                ),
            ))
        }
        Some(other) => {
            Err(invalid(format!("\"range\" cannot be {other}. {}", range_shape())).at("range"))
        }
    }
}

/// Refuse a range that cuts through a field: half a field does not work.
fn whole_fields(doc: &XmlDoc, nodes: &[NodeId]) -> Result<()> {
    let mut depth = 0i64;
    for &root in nodes {
        for n in doc.descendants(root) {
            if doc.is(n, W, "fldChar") {
                match doc.attr(n, W, "fldCharType").as_deref() {
                    Some("begin") => depth += 1,
                    Some("end") => depth -= 1,
                    _ => {}
                }
                if depth < 0 {
                    break;
                }
            }
        }
    }
    if depth != 0 {
        return Err(unsupported(
            "the range cuts through a field (for example a table of contents that spans several paragraphs): it holds the field's start without its end, or the reverse. Widen the range to hold the whole field or leave the field out",
        )
        .at("range"));
    }
    Ok(())
}

pub(super) fn insert_from(
    engine: &mut DocxEngine,
    op: &Value,
    ctx: &mut super::OpCtx,
) -> Result<()> {
    let track = Track::parse(op)?;
    let mode = match op.get("styles").filter(|v| !v.is_null()) {
        None => StyleMode::Target,
        Some(v) => match v.as_str() {
            Some("target") => StyleMode::Target,
            Some("source") => StyleMode::Source,
            _ => {
                return Err(invalid(format!(
                    "\"styles\" must be \"target\" (styles both documents define take this document's definition) or \"source\" (the source's definitions are imported under new names), got {v}"
                ))
                .at("styles"))
            }
        },
    };
    let page_break = match op.get("break").filter(|v| !v.is_null()) {
        None => false,
        Some(v) => match v.as_str() {
            Some("page") => true,
            Some("none") => false,
            _ => {
                return Err(invalid(format!(
                "\"break\" must be \"page\" (the copy starts on a new page) or \"none\", got {v}"
            ))
                .at("break"))
            }
        },
    };
    let (source, path) = open_source(engine, op)?;
    let (src_part, nodes, words) = select(&source, op)?;
    let sdoc = source.doc(&src_part)?;
    whole_fields(&sdoc, &nodes)?;
    let slot = slot::resolve(engine, op, "insert_from")?;
    if slot.story.kind != StoryKind::Body {
        let anchored = nodes.iter().any(|&root| {
            sdoc.descendants(root).into_iter().any(|n| {
                sdoc.ns(n) == W
                    && matches!(
                        sdoc.local(n),
                        "footnoteReference" | "endnoteReference" | "commentReference"
                    )
            })
        });
        if anchored {
            return Err(unsupported(format!(
                "the copied content holds footnotes, endnotes or comments, which Word allows in the body only, and the place named is in {}",
                slot.story.name
            ))
            .at("range"));
        }
    }
    let before = super::counts(engine, &slot)?;
    let part = slot.story.part.clone();
    let mut imp = Importer::new(&source, mode);
    let copies = imp.import(engine, &src_part, &nodes, &part, slot.parent)?;
    imp.finish(engine)?;
    let mut built: Vec<Built> = vec![];
    let mut placed_nodes: Vec<NodeId> = vec![];
    if page_break {
        let doc = engine.doc_mut(&part)?;
        let p = element(
            doc,
            slot.parent,
            r#"<w:p><w:r><w:br w:type="page"/></w:r></w:p>"#,
        )?;
        placed_nodes.push(p);
        built.push(Built {
            node: p,
            what: "page_break",
            text: String::new(),
        });
    }
    {
        let doc = engine.doc(&part)?;
        for &c in &copies {
            let what = if doc.is(c, W, "p") {
                "paragraph"
            } else if doc.is(c, W, "tbl") {
                "table"
            } else if doc.is(c, W, "sdt") {
                "content_control"
            } else {
                "block"
            };
            built.push(Built {
                node: c,
                what,
                text: text_of(&doc, c),
            });
        }
    }
    placed_nodes.extend(&copies);
    let revisions = super::track_blocks(engine, &part, &placed_nodes, &track)?;
    let placed = slot::place(engine.doc_mut(&part)?, &slot, &placed_nodes);
    ctx.requested(
        slot.story.name.clone(),
        "copied_from",
        None,
        Some(json!({"source": path, "range": words, "blocks": copies.len()})),
    );
    super::report(
        engine, ctx, &slot, &built, &placed, &revisions, &imp.notes, before,
    )?;
    for w in &imp.warnings {
        ctx.warn(w.clone());
    }
    Ok(())
}
