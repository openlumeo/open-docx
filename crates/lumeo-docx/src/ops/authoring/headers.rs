//! Headers and footers: the parts, and the references that tie them to
//! sections.
//!
//! A section (`w:sectPr`) names up to three headers and three footers
//! (`default`, `first`, `even`) by relationship id. A kind it does not name
//! it takes from the section before it. `first` shows only when the section
//! has `w:titlePg`; `even` only when the settings have
//! `w:evenAndOddHeaders`. The ops here work on what every section *shows*
//! ([`Layout`]) and then write the fewest references that give that result,
//! so sections an op does not name keep showing what they showed.

use super::build::{parse_blocks, parse_content, BlockSpec, Builder, ParaKind};
use super::import::{open_source, Importer, StyleMode};
use super::notes::{ensure_part, ensure_style, side, Side};
use super::pkg::{self, CT_W, REL_BASE};
use super::xmlcopy::ensure_ns;
use crate::anchor::clip;
use crate::blank::{NS_R, NS_W};
use crate::names::{MC, R, W};
use crate::ops::OpCtx;
use crate::story::StoryKind;
use crate::{invalid, refuse, DocxEngine};
use lumeo_core::xmltree::{NodeId, XmlDoc};
use lumeo_core::{FixOption, RefusalKind, Result};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};

const KINDS: [&str; 2] = ["header", "footer"];
const TYPES: [&str; 3] = ["default", "first", "even"];
const XML: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>"#;

/// What one section shows: `[kind][type]` is a relationship id.
type Shown = [[Option<String>; 3]; 2];

struct Layout {
    sects: Vec<NodeId>,
    shown: Vec<Shown>,
}

fn sections(doc: &XmlDoc) -> Vec<NodeId> {
    let Some(body) = doc.child(doc.root(), W, "body") else {
        return vec![];
    };
    doc.descendants(body)
        .into_iter()
        .filter(|&n| {
            doc.is(n, W, "sectPr")
                && doc
                    .parent(n)
                    .is_some_and(|p| p == body || doc.is(p, W, "pPr"))
        })
        .collect()
}

fn reference(doc: &XmlDoc, sect: NodeId, kind: usize, ty: usize) -> Option<(NodeId, String)> {
    let local = format!("{}Reference", KINDS[kind]);
    doc.elements(sect).find_map(|r| {
        if !doc.is(r, W, &local) {
            return None;
        }
        let t = doc.attr(r, W, "type").unwrap_or_else(|| "default".into());
        (t == TYPES[ty]).then(|| (r, doc.attr(r, R, "id").unwrap_or_default()))
    })
}

fn layout_of(doc: &XmlDoc) -> Layout {
    let sects = sections(doc);
    let mut shown: Vec<Shown> = vec![];
    for (i, &s) in sects.iter().enumerate() {
        let mut row: Shown = Default::default();
        for (k, kinds) in row.iter_mut().enumerate() {
            for (t, slot) in kinds.iter_mut().enumerate() {
                *slot = reference(doc, s, k, t)
                    .map(|(_, rid)| rid)
                    .or_else(|| i.checked_sub(1).and_then(|p| shown[p][k][t].clone()));
            }
        }
        shown.push(row);
    }
    Layout { sects, shown }
}

/// The sections of this document; a body without section properties gets
/// them (Word's defaults), since references need somewhere to live.
fn layout(engine: &mut DocxEngine) -> Result<Layout> {
    let main = engine.main_part().to_string();
    if sections(&*engine.doc(&main)?).is_empty() {
        let doc = engine.doc_mut(&main)?;
        let body = doc
            .child(doc.root(), W, "body")
            .expect("checked when the document was opened");
        let sect = doc.new_element(body, W, "sectPr", "w");
        doc.append(body, sect);
    }
    Ok(layout_of(&*engine.doc(&main)?))
}

fn on(doc: &XmlDoc, n: Option<NodeId>) -> bool {
    n.is_some_and(|n| {
        !matches!(
            doc.attr(n, W, "val").as_deref(),
            Some("0" | "false" | "off")
        )
    })
}

fn title_pg(doc: &XmlDoc, sect: NodeId) -> bool {
    on(doc, doc.child(sect, W, "titlePg"))
}

fn set_title_pg(doc: &mut XmlDoc, sect: NodeId, want: bool) -> bool {
    if title_pg(doc, sect) == want {
        return false;
    }
    if let Some(old) = doc.child(sect, W, "titlePg") {
        doc.detach(old);
    }
    if want {
        let n = doc.new_element(sect, W, "titlePg", "w");
        let later = doc.elements(sect).find(|&c| {
            doc.ns(c) == W
                && matches!(
                    doc.local(c),
                    "textDirection"
                        | "bidi"
                        | "rtlGutter"
                        | "docGrid"
                        | "printerSettings"
                        | "sectPrChange"
                )
        });
        match later {
            Some(l) => doc.insert_before(l, n),
            None => doc.append(sect, n),
        }
    }
    true
}

/// Children of `w:settings` that come before `w:evenAndOddHeaders`.
const BEFORE_EVEN_ODD: &[&str] = &[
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
];

fn even_odd(engine: &DocxEngine) -> Result<bool> {
    let main = engine.main_part().to_string();
    let Some(part) = pkg::related(engine, &main, "settings")? else {
        return Ok(false);
    };
    let doc = engine.doc(&part)?;
    Ok(on(&doc, doc.child(doc.root(), W, "evenAndOddHeaders")))
}

fn set_even_odd(engine: &mut DocxEngine, want: bool, notes: &mut Vec<Side>) -> Result<()> {
    if even_odd(engine)? == want {
        return Ok(());
    }
    let part = ensure_part(
        engine,
        "settings",
        "settings",
        &format!("{CT_W}.settings+xml"),
        || format!(r#"{XML}<w:settings xmlns:w="{NS_W}"></w:settings>"#),
        notes,
    )?;
    let doc = engine.doc_mut(&part)?;
    let root = doc.root();
    if let Some(old) = doc.child(root, W, "evenAndOddHeaders") {
        doc.detach(old);
    }
    if want {
        let n = doc.new_element(root, W, "evenAndOddHeaders", "w");
        let last = doc
            .elements(root)
            .rfind(|&c| doc.ns(c) == W && BEFORE_EVEN_ODD.contains(&doc.local(c)));
        match last {
            Some(b) => doc.insert_after(b, n),
            None => doc.insert(root, 0, n),
        }
    }
    side(
        notes,
        "settings/evenAndOddHeaders",
        "different_odd_and_even_pages",
        if want {
            "switched on for the whole document: even pages show the even header and footer of their section".to_string()
        } else {
            "switched off: every page shows the default header and footer".to_string()
        },
    );
    Ok(())
}

/// A new header or footer part related to the main document. `root` is its
/// root start tag (without the angle brackets) and `inner` what it holds.
fn new_part(
    engine: &mut DocxEngine,
    kind: usize,
    root: &str,
    inner: &str,
) -> Result<(String, String)> {
    let main = engine.main_part().to_string();
    let dir = main.rsplit_once('/').map_or("", |x| x.0);
    let name = pkg::free_name(engine, dir, KINDS[kind], "xml");
    let tag = root.split_whitespace().next().unwrap_or("w:hdr");
    let xml = format!("{XML}<{root}>{inner}</{tag}>");
    pkg::add_part(
        engine,
        &name,
        xml.into_bytes(),
        &format!("{CT_W}.{}+xml", KINDS[kind]),
    )?;
    let rid = pkg::add_rel(
        engine,
        &main,
        &format!("{REL_BASE}/{}", KINDS[kind]),
        &pkg::relative_target(&main, &name),
        false,
    )?;
    Ok((name, rid))
}

fn plain_root(kind: usize) -> String {
    format!(
        r#"w:{} xmlns:w="{NS_W}" xmlns:r="{NS_R}""#,
        if kind == 0 { "hdr" } else { "ftr" }
    )
}

/// `header3` for `word/header3.xml`: the story name the part will have.
fn story_name(part: &str) -> String {
    part.rsplit('/')
        .next()
        .unwrap_or(part)
        .trim_end_matches(".xml")
        .to_string()
}

fn part_of(engine: &DocxEngine, rid: &str) -> Result<Option<String>> {
    let main = engine.main_part().to_string();
    Ok(pkg::rels_of(engine, &main)?
        .into_iter()
        .find(|r| r.id == rid)
        .and_then(|r| r.target_part))
}

fn part_text(engine: &DocxEngine, rid: Option<&String>) -> Result<Option<String>> {
    let Some(part) = rid.map(|r| part_of(engine, r)).transpose()?.flatten() else {
        return Ok(None);
    };
    if !engine.pkg.has_part(&part) {
        return Ok(None);
    }
    let doc = engine.doc(&part)?;
    let mut s = String::new();
    for n in doc.descendants(doc.root()) {
        if doc.is(n, W, "t") {
            s.push_str(&doc.own_text(n));
        } else if doc.is(n, W, "p") && !s.is_empty() && !s.ends_with('\n') {
            s.push('\n');
        }
    }
    Ok(Some(clip(s.trim(), 120)))
}

/// Write the references that make every section show `want`. A reference a
/// section already has stays when it is still right; one it does not need
/// is not added (it takes that kind from the section before).
fn write_refs(
    engine: &mut DocxEngine,
    before: &Layout,
    want: &[Shown],
    notes: &mut Vec<Side>,
) -> Result<()> {
    let main = engine.main_part().to_string();
    let mut empty: [Option<String>; 2] = [None, None];
    for (i, &sect) in before.sects.iter().enumerate() {
        for k in 0..2 {
            for t in 0..3 {
                let w = want[i][k][t].clone();
                let inherited = i.checked_sub(1).and_then(|p| want[p][k][t].clone());
                let current = reference(&*engine.doc(&main)?, sect, k, t);
                if let Some((node, rid)) = &current {
                    if Some(rid) == w.as_ref() {
                        continue;
                    }
                    engine.doc_mut(&main)?.detach(*node);
                }
                if w == inherited {
                    continue;
                }
                let rid = match w {
                    Some(r) => r,
                    None => match &empty[k] {
                        Some(r) => r.clone(),
                        None => {
                            // nothing to show where the section before shows something
                            let (part, rid) = new_part(engine, k, &plain_root(k), "<w:p/>")?;
                            side(
                                notes,
                                &part,
                                "part",
                                format!("an empty {} for the sections that show none", KINDS[k]),
                            );
                            empty[k] = Some(rid.clone());
                            rid
                        }
                    },
                };
                let doc = engine.doc_mut(&main)?;
                let prefix = ensure_ns(doc, NS_R, "r");
                let r = doc.new_element(sect, W, &format!("{}Reference", KINDS[k]), "w");
                doc.set_attr(r, W, "type", "w", TYPES[t]);
                doc.set_attr_q(r, &format!("{prefix}:id"), R, &rid);
                let last = doc
                    .elements(sect)
                    .rfind(|&c| doc.is(c, W, "headerReference") || doc.is(c, W, "footerReference"));
                match last {
                    Some(l) => doc.insert_after(l, r),
                    None => doc.insert(sect, 0, r),
                }
            }
        }
    }
    Ok(())
}

/// Remove the header and footer parts no section names any more, and the
/// pictures only they used.
fn remove_unused(engine: &mut DocxEngine, notes: &mut Vec<Side>) -> Result<()> {
    let main = engine.main_part().to_string();
    let used: BTreeSet<String> = {
        let doc = engine.doc(&main)?;
        sections(&doc)
            .into_iter()
            .flat_map(|s| doc.elements(s).collect::<Vec<_>>())
            .filter(|&r| doc.is(r, W, "headerReference") || doc.is(r, W, "footerReference"))
            .filter_map(|r| doc.attr(r, R, "id"))
            .collect()
    };
    let rels = pkg::rels_of(engine, &main)?;
    let is_story = |r: &lumeo_core::rels::Relationship| {
        !r.external && matches!(r.short_type(), "header" | "footer")
    };
    let kept: BTreeSet<String> = rels
        .iter()
        .filter(|r| is_story(r) && used.contains(&r.id))
        .filter_map(|r| r.target_part.clone())
        .collect();
    let gone: Vec<(String, String)> = rels
        .iter()
        .filter(|r| is_story(r) && !used.contains(&r.id))
        .filter_map(|r| Some((r.id.clone(), r.target_part.clone()?)))
        .collect();
    if gone.is_empty() {
        return Ok(());
    }
    {
        let doc = engine.doc_mut(&lumeo_core::rels::rels_part_for(&main))?;
        let root = doc.root();
        for n in doc.elements(root).collect::<Vec<_>>() {
            if doc
                .attr(n, crate::names::NS_NONE, "Id")
                .is_some_and(|id| gone.iter().any(|(g, _)| *g == id))
            {
                doc.detach(n);
            }
        }
    }
    let mut maybe_orphans: BTreeSet<String> = BTreeSet::new();
    let mut removed: BTreeSet<String> = BTreeSet::new();
    for (_, part) in gone {
        if kept.contains(&part) || !engine.pkg.has_part(&part) || !removed.insert(part.clone()) {
            continue;
        }
        for r in pkg::rels_of(engine, &part)? {
            if let Some(t) = r.target_part.filter(|_| !r.external) {
                maybe_orphans.insert(t);
            }
        }
        pkg::remove_part(engine, &part)?;
        side(
            notes,
            &part,
            "part",
            "removed: no section uses it any more".to_string(),
        );
    }
    // a picture nothing points at any more goes with its header
    engine.flush()?;
    let graph = lumeo_core::rels::part_graph(&engine.pkg)?;
    for part in maybe_orphans {
        let pointed = graph.iter().any(|e| {
            e.rel
                .target_part
                .as_deref()
                .is_some_and(|t| t.eq_ignore_ascii_case(&part))
        });
        if !pointed && engine.pkg.has_part(&part) {
            pkg::remove_part(engine, &part)?;
            side(
                notes,
                &part,
                "part",
                "removed with the header or footer that used it".to_string(),
            );
        }
    }
    Ok(())
}

fn section_number(op: &Value, field: &str, count: usize, whose: &str) -> Result<Option<usize>> {
    match op.get(field) {
        None | Some(Value::Null) => Ok(None),
        Some(v) => match v.as_u64().filter(|n| *n >= 1 && *n as usize <= count) {
            Some(n) => Ok(Some(n as usize - 1)),
            None => Err(invalid(format!(
                "\"{field}\" must be a section number of {whose}, 1 to {count}; got {v}"
            ))
            .at(field.to_string())
            .with_option(FixOption::call(
                "List the sections",
                json!({"tool": "read", "target": "sections"}),
            ))),
        },
    }
}

fn set_story(engine: &mut DocxEngine, op: &Value, ctx: &mut OpCtx, kind: usize) -> Result<()> {
    let name = if kind == 0 {
        "set_header"
    } else {
        "set_footer"
    };
    let m = op.as_object().expect("checked by the dispatcher");
    let given = |k: &str| op.get(k).is_some_and(|v| !v.is_null());
    let align = match op.get("align").and_then(Value::as_str) {
        None if !given("align") => None,
        Some("left") => Some("left"),
        Some("center" | "centre") => Some("center"),
        Some("right") => Some("right"),
        _ => {
            return Err(invalid(format!(
                "\"align\" must be left, center or right, got {}",
                op["align"]
            ))
            .at("align"))
        }
    };
    let specs = if given("blocks") {
        if given("text") || given("runs") || align.is_some() {
            return Err(invalid(format!(
                "{name}: give \"blocks\", or \"text\" / \"runs\" with \"align\"; inside blocks each paragraph has its own \"align\""
            ))
            .at("blocks"));
        }
        parse_blocks(&op["blocks"], "blocks")?
    } else {
        vec![BlockSpec::Para {
            kind: ParaKind::Body,
            runs: parse_content(m, name)?,
            style: None,
            align,
        }]
    };
    let ty = match op.get("type").and_then(Value::as_str) {
        None if !given("type") => 0,
        Some(t) if TYPES.contains(&t) => TYPES.iter().position(|x| *x == t).expect("contained"),
        _ => {
            return Err(invalid(format!(
                "\"type\" must be default (every page), first (the first page of the section) or even (even pages), got {}",
                op["type"]
            ))
            .at("type"))
        }
    };
    let before = layout(engine)?;
    let section = section_number(op, "section", before.sects.len(), "this document")?;
    let mut notes: Vec<Side> = vec![];
    let (part, rid) = new_part(engine, kind, &plain_root(kind), "")?;
    engine.flush()?;
    let style = ensure_style(
        engine,
        if kind == 0 { "Header" } else { "Footer" },
        &mut notes,
    )?;
    let mut b = Builder::for_part(
        &part,
        if kind == 0 {
            StoryKind::Header
        } else {
            StoryKind::Footer
        },
    )
    .with_body_style(style);
    let root = engine.doc(&part)?.root();
    let built = b.build(engine, root, &specs, "blocks")?;
    {
        let doc = engine.doc_mut(&part)?;
        for x in &built {
            doc.append(root, x.node);
        }
        // a header ends with a paragraph
        if built.last().is_some_and(|x| doc.is(x.node, W, "tbl")) {
            let p = doc.new_element(root, W, "p", "w");
            doc.append(root, p);
        }
    }
    notes.append(&mut b.notes);
    let targets: Vec<usize> = match section {
        Some(i) => vec![i],
        None => (0..before.sects.len()).collect(),
    };
    let mut want = before.shown.clone();
    for &i in &targets {
        want[i][kind][ty] = Some(rid.clone());
    }
    let old = part_text(engine, before.shown[targets[0]][kind][ty].as_ref())?;
    write_refs(engine, &before, &want, &mut notes)?;
    let main = engine.main_part().to_string();
    if ty == 1 {
        // "different first page" is the section's own switch
        let doc = engine.doc_mut(&main)?;
        if set_title_pg(doc, before.sects[targets[0]], true) {
            side(
                &mut notes,
                &format!("section {}", targets[0] + 1),
                "different_first_page",
                "switched on: the first page of the section shows the first-page header and footer"
                    .to_string(),
            );
        }
    }
    if ty == 2 {
        set_even_odd(engine, true, &mut notes)?;
    }
    remove_unused(engine, &mut notes)?;
    let text: String = built
        .iter()
        .map(|x| x.text.as_str())
        .collect::<Vec<_>>()
        .join("\n");
    ctx.requested(
        story_name(&part),
        KINDS[kind],
        old.map(Value::from),
        Some(json!({
            "text": clip(&text, 120),
            "type": TYPES[ty],
            "sections": match section {
                Some(i) => json!(i + 1),
                None => json!("all"),
            },
        })),
    );
    for s in notes {
        ctx.side_effect(s.location, s.what, None, Some(json!(s.detail)));
    }
    if ty == 2 {
        ctx.warn("different odd and even pages is a setting of the whole document: a section without an even header or footer shows none on its even pages");
    }
    Ok(())
}

pub(super) fn set_header(engine: &mut DocxEngine, op: &Value, ctx: &mut OpCtx) -> Result<()> {
    set_story(engine, op, ctx, 0)
}

pub(super) fn set_footer(engine: &mut DocxEngine, op: &Value, ctx: &mut OpCtx) -> Result<()> {
    set_story(engine, op, ctx, 1)
}

pub(super) fn copy_headers_footers(
    engine: &mut DocxEngine,
    op: &Value,
    ctx: &mut OpCtx,
) -> Result<()> {
    let (source, path) = open_source(engine, op)?;
    let src_main = source.main_part().to_string();
    let sdoc = source.doc(&src_main)?;
    let src = layout_of(&sdoc);
    if src.sects.is_empty() {
        return Err(refuse(
            RefusalKind::TargetNotFound,
            format!("the source {path} has no section properties, so it has no headers or footers to take"),
        )
        .at("source"));
    }
    let from = section_number(op, "section", src.sects.len(), "the source")?.unwrap_or(0);
    let shown = &src.shown[from];
    if shown.iter().flatten().all(Option::is_none) {
        let with: Vec<String> = src
            .shown
            .iter()
            .enumerate()
            .filter(|(_, s)| s.iter().flatten().any(Option::is_some))
            .map(|(i, _)| (i + 1).to_string())
            .collect();
        let mut r = refuse(
            RefusalKind::TargetNotFound,
            format!(
                "section {} of the source has no header and no footer{}",
                from + 1,
                if with.is_empty() {
                    "; the source has none at all".to_string()
                } else {
                    format!("; sections with one: {}", with.join(", "))
                }
            ),
        )
        .at("section");
        for n in with.iter().take(4) {
            let mut fixed = op.clone();
            fixed["section"] = json!(n.parse::<u64>().unwrap_or(1));
            r = r.with_option(FixOption::ops(
                format!("Take section {n} of the source"),
                vec![fixed],
            ));
        }
        return Err(r);
    }
    let before = layout(engine)?;
    let to = section_number(op, "to", before.sects.len(), "this document")?;
    let targets: Vec<usize> = match to {
        Some(i) => vec![i],
        None => (0..before.sects.len()).collect(),
    };
    let src_rels = lumeo_core::rels::relationships(&source.pkg, &src_main)?;
    let mut imp = Importer::new(&source, StyleMode::Source);
    let mut notes: Vec<Side> = vec![];
    let mut imported: BTreeMap<String, String> = BTreeMap::new();
    let mut new: Shown = Default::default();
    let mut items: Vec<(String, usize, usize)> = vec![];
    for k in 0..2 {
        for t in 0..3 {
            let Some(src_rid) = &shown[k][t] else {
                continue;
            };
            let Some(src_part) = src_rels
                .iter()
                .find(|r| &r.id == src_rid)
                .and_then(|r| r.target_part.clone())
                .filter(|p| source.pkg.has_part(p))
            else {
                continue;
            };
            let rid = match imported.get(&src_part) {
                Some(r) => r.clone(),
                None => {
                    let story = source.doc(&src_part)?;
                    let sroot = story.root();
                    // the new part declares what the source part declares
                    let mut root = story.el(sroot).name.clone();
                    for a in &story.el(sroot).attrs {
                        if a.name.starts_with("xmlns") || (a.ns == MC && a.local() == "Ignorable") {
                            root.push_str(&format!(
                                r#" {}="{}""#,
                                a.name,
                                lumeo_core::xml::escape_attr(&a.value())
                            ));
                        }
                    }
                    let (part, rid) = new_part(engine, k, &root, "")?;
                    engine.flush()?;
                    let droot = engine.doc(&part)?.root();
                    let nodes: Vec<NodeId> = story.elements(sroot).collect();
                    let copies = imp.import(engine, &src_part, &nodes, &part, droot)?;
                    let doc = engine.doc_mut(&part)?;
                    for c in copies {
                        doc.append(droot, c);
                    }
                    imported.insert(src_part.clone(), rid.clone());
                    items.push((part, k, t));
                    rid
                }
            };
            new[k][t] = Some(rid);
        }
    }
    imp.finish(engine)?;
    notes.append(&mut imp.notes);
    // even pages: a setting of the whole document
    let src_even = {
        match source.main_related("settings") {
            Some(part) => {
                let d = source.doc(&part)?;
                on(&d, d.child(d.root(), W, "evenAndOddHeaders"))
            }
            None => false,
        }
    };
    let had_even = even_odd(engine)?;
    let even_after = if to.is_none() {
        src_even
    } else {
        had_even || src_even
    };
    let mut want = before.shown.clone();
    for &i in &targets {
        want[i] = new.clone();
        if even_after && !src_even {
            // the source does not tell odd from even: both show its default
            for row in want[i].iter_mut() {
                row[2] = row[0].clone();
            }
        }
    }
    if even_after && !had_even {
        // sections that never told odd from even go on showing one header
        for (i, row) in want.iter_mut().enumerate() {
            if targets.contains(&i) {
                continue;
            }
            for kinds in row.iter_mut() {
                if kinds[2].is_none() {
                    kinds[2] = kinds[0].clone();
                }
            }
        }
    }
    let old: Vec<Option<String>> = {
        let mut v = vec![];
        for slot in before.shown[targets[0]].iter().take(2) {
            v.push(part_text(engine, slot[0].as_ref())?);
        }
        v
    };
    write_refs(engine, &before, &want, &mut notes)?;
    set_even_odd(engine, even_after, &mut notes)?;
    let src_first = title_pg(&sdoc, src.sects[from]);
    let main = engine.main_part().to_string();
    {
        let doc = engine.doc_mut(&main)?;
        for (n, &i) in targets.iter().enumerate() {
            // the first page of the whole document, or of the one section named
            let want_first = src_first && (n == 0 || title_pg(doc, before.sects[i]));
            if set_title_pg(doc, before.sects[i], want_first) {
                side(
                    &mut notes,
                    &format!("section {}", i + 1),
                    "different_first_page",
                    if want_first {
                        "switched on, as in the source: the first page shows the first-page header and footer".to_string()
                    } else {
                        "switched off: the source has no first-page header or footer".to_string()
                    },
                );
            }
        }
    }
    remove_unused(engine, &mut notes)?;
    for (part, k, t) in &items {
        let text = {
            let doc = engine.doc(part)?;
            let mut s = String::new();
            for n in doc.descendants(doc.root()) {
                if doc.is(n, W, "t") {
                    s.push_str(&doc.own_text(n));
                }
            }
            s
        };
        ctx.requested(
            story_name(part),
            KINDS[*k],
            if *t == 0 {
                old[*k].clone().map(Value::from)
            } else {
                None
            },
            Some(json!({
                "text": clip(text.trim(), 120),
                "type": TYPES[*t],
                "from": format!("section {} of the source", from + 1),
                "sections": match to {
                    Some(i) => json!(i + 1),
                    None => json!("all"),
                },
            })),
        );
    }
    ctx.side_effect(
        "source",
        "copied_from",
        None,
        Some(json!({"source": path, "section": from + 1})),
    );
    for s in notes {
        ctx.side_effect(s.location, s.what, None, Some(json!(s.detail)));
    }
    for w in &imp.warnings {
        ctx.warn(w.clone());
    }
    Ok(())
}
