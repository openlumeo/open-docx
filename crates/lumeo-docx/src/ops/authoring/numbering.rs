//! List numbering for new content: a numbering instance (`w:num`) for each
//! new list, on the list definition the document already uses for lists of
//! that kind when it has one, else on a new definition.
//!
//! Only what authoring needs is here; restarting or continuing the
//! numbering of existing lists is an op of `ops/structure.rs`.

use super::notes::{ensure_part, side, Side};
use super::pkg::CT_W;
use super::xmlcopy::element;
use crate::blank::NS_W;
use crate::names::W;
use crate::DocxEngine;
use lumeo_core::xmltree::{NodeId, XmlDoc};
use lumeo_core::Result;
use std::collections::{BTreeMap, BTreeSet};

const XML: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>"#;

pub(super) fn numbering_part(engine: &mut DocxEngine, notes: &mut Vec<Side>) -> Result<String> {
    ensure_part(
        engine,
        "numbering",
        "numbering",
        &format!("{CT_W}.numbering+xml"),
        || format!(r#"{XML}<w:numbering xmlns:w="{NS_W}"></w:numbering>"#),
        notes,
    )
}

fn val(doc: &XmlDoc, n: NodeId, child: &str) -> Option<String> {
    doc.attr(doc.child(n, W, child)?, W, "val")
}

fn max_id(doc: &XmlDoc, local: &str, attr: &str) -> i64 {
    doc.elements(doc.root())
        .filter(|&n| doc.is(n, W, local))
        .filter_map(|n| doc.attr(n, W, attr).and_then(|v| v.parse::<i64>().ok()))
        .max()
        .unwrap_or(-1)
}

/// The next free `w:abstractNumId` and `w:numId`.
pub(super) fn next_ids(doc: &XmlDoc) -> (i64, i64) {
    (
        max_id(doc, "abstractNum", "abstractNumId") + 1,
        (max_id(doc, "num", "numId") + 1).max(1),
    )
}

/// Put a new `w:abstractNum` or `w:num` where the schema wants it: the
/// definitions first, the instances after them.
pub(super) fn place(doc: &mut XmlDoc, node: NodeId) {
    let root = doc.root();
    let is_abstract = doc.is(node, W, "abstractNum");
    let after = doc.elements(root).rfind(|&n| {
        doc.is(n, W, "numPicBullet")
            || doc.is(n, W, "abstractNum")
            || (!is_abstract && doc.is(n, W, "num"))
    });
    match after {
        Some(a) => doc.insert_after(a, node),
        None => doc.insert(root, 0, node),
    }
}

/// A `w:nsid` no definition of the part carries.
pub(super) fn fresh_nsid(doc: &XmlDoc, seed: i64) -> String {
    let used: BTreeSet<String> = doc
        .elements(doc.root())
        .filter(|&n| doc.is(n, W, "abstractNum"))
        .filter_map(|n| val(doc, n, "nsid"))
        .map(|v| v.to_ascii_uppercase())
        .collect();
    let mut n = 0x4C4D_0000u32.wrapping_add(seed as u32);
    loop {
        let s = format!("{n:08X}");
        if !used.contains(&s) {
            return s;
        }
        n = n.wrapping_add(1);
    }
}

fn number_level(i: u32) -> String {
    let (fmt, jc, hanging) = match i % 3 {
        0 => ("decimal", "left", 360),
        1 => ("lowerLetter", "left", 360),
        _ => ("lowerRoman", "right", 180),
    };
    format!(
        r#"<w:lvl w:ilvl="{i}"><w:start w:val="1"/><w:numFmt w:val="{fmt}"/><w:lvlText w:val="%{}."/><w:lvlJc w:val="{jc}"/><w:pPr><w:ind w:left="{}" w:hanging="{hanging}"/></w:pPr></w:lvl>"#,
        i + 1,
        720 * (i + 1)
    )
}

fn bullet_level(i: u32) -> String {
    // the three bullets Word cycles through: a disc, a circle, a square
    let (text, font) = match i % 3 {
        0 => ("\u{F0B7}", "Symbol"),
        1 => ("o", "Courier New"),
        _ => ("\u{F0A7}", "Wingdings"),
    };
    let cs = if font == "Courier New" {
        r#" w:cs="Courier New""#
    } else {
        ""
    };
    format!(
        r#"<w:lvl w:ilvl="{i}"><w:start w:val="1"/><w:numFmt w:val="bullet"/><w:lvlText w:val="{text}"/><w:lvlJc w:val="left"/><w:pPr><w:ind w:left="{}" w:hanging="360"/></w:pPr><w:rPr><w:rFonts w:ascii="{font}" w:hAnsi="{font}"{cs} w:hint="default"/></w:rPr></w:lvl>"#,
        720 * (i + 1)
    )
}

/// The numbering of one new list.
#[derive(Debug, Clone)]
pub(super) struct ListNum {
    pub num_id: String,
    /// Paragraph style the document's lists of this definition use.
    pub pstyle: Option<String>,
}

/// How the story's paragraphs use the numbering: instance id to `(count,
/// style of the first paragraph that uses it)`.
fn usage(doc: &XmlDoc) -> BTreeMap<String, (usize, Option<String>)> {
    let mut out: BTreeMap<String, (usize, Option<String>)> = BTreeMap::new();
    for n in crate::story::live_descendants(doc, doc.document()) {
        if !doc.is(n, W, "p") {
            continue;
        }
        if let Some((id, _)) = crate::model::para_numbering(doc, n) {
            let e = out
                .entry(id)
                .or_insert_with(|| (0, crate::model::para_style(doc, n)));
            e.0 += 1;
        }
    }
    out
}

fn level_is(doc: &XmlDoc, abs: NodeId, level: u32, number: bool) -> bool {
    doc.elements(abs)
        .find(|&l| doc.is(l, W, "lvl") && doc.attr(l, W, "ilvl") == Some(level.to_string()))
        .and_then(|l| val(doc, l, "numFmt"))
        .is_some_and(|f| match f.as_str() {
            "none" => false,
            "bullet" => !number,
            _ => number,
        })
}

/// A numbering instance for a new list that uses `levels`. `story_part` is
/// where the list goes: a definition its lists already use is preferred.
pub(super) fn new_list(
    engine: &mut DocxEngine,
    story_part: &str,
    number: bool,
    levels: &BTreeSet<u32>,
    list_style: Option<&str>,
    notes: &mut Vec<Side>,
) -> Result<ListNum> {
    let part = numbering_part(engine, notes)?;
    let used = usage(&*engine.doc(story_part)?);
    let doc = engine.doc(&part)?;
    let root = doc.root();
    // the definition the document's own lists of this kind use most
    let mut best: Option<(usize, String, Option<String>)> = None;
    for num in doc.elements(root).filter(|&n| doc.is(n, W, "num")) {
        let (Some(id), Some(abs_id)) = (doc.attr(num, W, "numId"), val(&doc, num, "abstractNumId"))
        else {
            continue;
        };
        let Some((count, style)) = used.get(&id) else {
            continue;
        };
        let Some(abs) = doc.elements(root).find(|&a| {
            doc.is(a, W, "abstractNum") && doc.attr(a, W, "abstractNumId").as_ref() == Some(&abs_id)
        }) else {
            continue;
        };
        if doc.child(abs, W, "numStyleLink").is_some()
            || !levels.iter().all(|&l| level_is(&doc, abs, l, number))
        {
            continue;
        }
        if best.as_ref().is_none_or(|(c, _, _)| count > c) {
            best = Some((*count, abs_id, style.clone()));
        }
    }
    let (next_abs, next_num) = next_ids(&doc);
    let kind = if number { "numbered" } else { "bulleted" };
    let lowest = levels.iter().next().copied().unwrap_or(0);
    let (abs_id, pstyle, new_abs) = match best {
        Some((_, abs_id, style)) => (abs_id, style, None),
        None => {
            let levels: String = (0..9)
                .map(|i| {
                    if number {
                        number_level(i)
                    } else {
                        bullet_level(i)
                    }
                })
                .collect();
            let xml = format!(
                r#"<w:abstractNum w:abstractNumId="{next_abs}"><w:nsid w:val="{}"/><w:multiLevelType w:val="multilevel"/>{levels}</w:abstractNum>"#,
                fresh_nsid(&doc, next_abs)
            );
            (
                next_abs.to_string(),
                list_style.map(str::to_string),
                Some(xml),
            )
        }
    };
    drop(doc);
    let doc = engine.doc_mut(&part)?;
    let root = doc.root();
    let reused = new_abs.is_none();
    if let Some(xml) = new_abs {
        let abs = element(doc, root, &xml)?;
        place(doc, abs);
    }
    // a second instance of a definition goes on counting where the first
    // stopped unless it says where to start
    let restart = if reused && number {
        format!(r#"<w:lvlOverride w:ilvl="{lowest}"><w:startOverride w:val="1"/></w:lvlOverride>"#)
    } else {
        String::new()
    };
    let num = element(
        doc,
        root,
        &format!(
            r#"<w:num w:numId="{next_num}"><w:abstractNumId w:val="{abs_id}"/>{restart}</w:num>"#
        ),
    )?;
    place(doc, num);
    side(
        notes,
        &part,
        "numbering",
        if reused {
            format!("list {next_num} added: a new {kind} list on the document's own list definition {abs_id}")
        } else {
            format!("list {next_num} added with a new {kind} list definition ({abs_id})")
        },
    );
    Ok(ListNum {
        num_id: next_num.to_string(),
        pstyle,
    })
}
