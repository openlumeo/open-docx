//! Building new blocks from their JSON description: headings, paragraphs
//! with formatted runs, lists, tables, page breaks.
//!
//! A block is described first ([`parse_blocks`], which refuses what it does
//! not understand before anything is written) and built second
//! ([`Builder::build`]) as detached nodes of the story's tree; the caller
//! places them.

use super::notes::{
    add_comment, add_note, built_in, ensure_style, side, CommentSpec, NoteKind, Side,
};
use super::numbering::{new_list, ListNum};
use super::pkg;
use super::slot::Slot;
use super::xmlcopy::{element, ensure_ns};
use crate::blank::NS_R;
use crate::edit::{dominant_run, new_run, IdAlloc};
use crate::model::{heading_level, para_mark_revision, para_numbering, para_style, rows, View};
use crate::names::{R, REL_HYPERLINK, W};
use crate::ops::paragraphs::{ensure_ppr, mark_paragraph, set_run_toggle};
use crate::story::StoryKind;
use crate::track::{new_revision, Track};
use crate::{invalid, refuse, DocxEngine};
use lumeo_core::xml::{escape_attr, escape_text};
use lumeo_core::xmltree::{NodeId, XmlDoc};
use lumeo_core::{FixOption, RefusalKind, Result};
use serde_json::{json, Map, Value};
use std::collections::{BTreeMap, BTreeSet};

// ---------------------------------------------------------------- description

#[derive(Debug, Clone, Default)]
pub(super) struct RunSpec {
    pub text: String,
    pub bold: Option<bool>,
    pub italic: Option<bool>,
    pub underline: Option<bool>,
    /// A web address, or `#bookmark`.
    pub link: Option<String>,
    pub footnote: Option<String>,
    pub endnote: Option<String>,
    pub comment: Option<CommentSpec>,
    /// A field instruction (`PAGE`, `NUMPAGES`, `DATE \@ "d MMMM yyyy"`).
    pub field: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ParaKind {
    Body,
    Heading(u8),
    Title,
}

#[derive(Debug, Clone)]
pub(super) struct ListSpec {
    pub number: bool,
    pub items: Vec<ItemSpec>,
}

#[derive(Debug, Clone)]
pub(super) struct ItemSpec {
    pub runs: Vec<RunSpec>,
    pub sub: Option<ListSpec>,
}

#[derive(Debug, Clone)]
pub(super) enum BlockSpec {
    Para {
        kind: ParaKind,
        runs: Vec<RunSpec>,
        style: Option<String>,
        align: Option<&'static str>,
    },
    List(ListSpec),
    Table {
        rows: Vec<Vec<Vec<RunSpec>>>,
        header: bool,
        style: Option<String>,
        widths: Option<Vec<u32>>,
    },
    PageBreak,
}

const RUN_FIELDS: &[&str] = &[
    "text",
    "bold",
    "italic",
    "underline",
    "link",
    "footnote",
    "endnote",
    "comment",
    "field",
];

fn unknown(m: &Map<String, Value>, known: &[&str], at: &str, what: &str) -> Result<()> {
    match m.keys().find(|k| !known.contains(&k.as_str())) {
        Some(k) => Err(invalid(format!(
            "unknown field '{k}' in {at}; {what} takes {}",
            known.join(", ")
        ))
        .at(format!("{at}.{k}"))),
        None => Ok(()),
    }
}

fn text_of(m: &Map<String, Value>, k: &str, at: &str) -> Result<Option<String>> {
    match m.get(k) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) => Ok(Some(s.clone())),
        Some(other) => {
            Err(invalid(format!("{at}.{k} must be a string, got {other}")).at(format!("{at}.{k}")))
        }
    }
}

fn valid_date(s: &str) -> bool {
    Track::parse(&json!({"track": {"author": "a", "date": s}})).is_ok()
}

fn parse_comment(v: &Value, at: &str) -> Result<CommentSpec> {
    let shape = || {
        invalid(format!(
            "{at} must be {{\"text\": \"...\", \"author\": \"Name\", \"initials\"?: \"NN\", \"date\"?: \"2026-07-13T09:00:00Z\"}}"
        ))
        .at(at.to_string())
    };
    let m = v.as_object().ok_or_else(shape)?;
    unknown(m, &["text", "author", "initials", "date"], at, "a comment")?;
    let need = |k: &str| -> Result<String> {
        text_of(m, k, at)?
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .ok_or_else(|| {
                invalid(format!("{at} needs \"{k}\"; a comment is {{\"text\": \"...\", \"author\": \"Name\"}} (initials and date are optional)"))
                    .at(format!("{at}.{k}"))
            })
    };
    let date = text_of(m, "date", at)?;
    if let Some(d) = &date {
        if !valid_date(d) {
            return Err(invalid(format!(
                "{at}.date must be a UTC time like \"2026-07-13T09:00:00Z\", got \"{d}\""
            ))
            .at(format!("{at}.date")));
        }
    }
    Ok(CommentSpec {
        text: need("text")?,
        author: need("author")?,
        initials: text_of(m, "initials", at)?,
        date,
    })
}

fn parse_run(v: &Value, at: &str) -> Result<RunSpec> {
    if let Some(s) = v.as_str() {
        return Ok(RunSpec {
            text: s.to_string(),
            ..RunSpec::default()
        });
    }
    let m = v.as_object().ok_or_else(|| {
        invalid(format!(
            "{at} must be a string or {{\"text\": \"...\", \"bold\"?: true, ...}}; a run takes {}",
            RUN_FIELDS.join(", ")
        ))
        .at(at.to_string())
    })?;
    unknown(m, RUN_FIELDS, at, "a run")?;
    let flag = |k: &str| -> Result<Option<bool>> {
        match m.get(k) {
            None | Some(Value::Null) => Ok(None),
            Some(Value::Bool(b)) => Ok(Some(*b)),
            Some(other) => Err(
                invalid(format!("{at}.{k} must be true or false, got {other}"))
                    .at(format!("{at}.{k}")),
            ),
        }
    };
    let non_empty = |k: &str| -> Result<Option<String>> {
        match text_of(m, k, at)? {
            Some(s) if s.trim().is_empty() => {
                Err(invalid(format!("{at}.{k} is empty")).at(format!("{at}.{k}")))
            }
            other => Ok(other),
        }
    };
    let field = non_empty("field")?.map(|f| f.trim().to_string());
    if let Some(f) = &field {
        if f.chars().any(char::is_control) || f.contains(['{', '}']) {
            return Err(invalid(format!(
                "{at}.field must be a field instruction such as \"PAGE\" or \"NUMPAGES\" (no braces), got \"{f}\""
            ))
            .at(format!("{at}.field")));
        }
    }
    let text = text_of(m, "text", at)?;
    if text.is_none() && field.is_none() {
        return Err(invalid(format!(
            "{at} needs \"text\" (or \"field\": \"PAGE\" for a field)"
        ))
        .at(at.to_string()));
    }
    let run = RunSpec {
        text: text.unwrap_or_default(),
        bold: flag("bold")?,
        italic: flag("italic")?,
        underline: flag("underline")?,
        link: non_empty("link")?.map(|l| l.trim().to_string()),
        footnote: non_empty("footnote")?,
        endnote: non_empty("endnote")?,
        comment: match m.get("comment") {
            None | Some(Value::Null) => None,
            Some(c) => Some(parse_comment(c, &format!("{at}.comment"))?),
        },
        field,
    };
    if run.field.is_some()
        && (run.link.is_some()
            || run.footnote.is_some()
            || run.endnote.is_some()
            || run.comment.is_some())
    {
        return Err(invalid(format!(
            "{at}: a field run takes only formatting; put link, footnote, endnote or comment on a text run"
        ))
        .at(at.to_string()));
    }
    if (run.comment.is_some() || run.link.is_some()) && run.text.is_empty() {
        return Err(invalid(format!(
            "{at}: a link or a comment needs the text it sits on"
        ))
        .at(format!("{at}.text")));
    }
    if let Some(l) = &run.link {
        let bookmark = l.strip_prefix('#');
        let ok = match bookmark {
            Some(b) => !b.is_empty() && b.chars().all(|c| c.is_alphanumeric() || c == '_'),
            None => {
                !l.chars().any(|c| c.is_whitespace() || c.is_control())
                    && l.split_once(':').is_some_and(|(scheme, rest)| {
                        !rest.is_empty()
                            && scheme
                                .chars()
                                .all(|c| c.is_ascii_alphanumeric() || "+-.".contains(c))
                            && scheme.starts_with(|c: char| c.is_ascii_alphabetic())
                    })
            }
        };
        if !ok {
            return Err(invalid(format!(
                "{at}.link must be an address with its scheme (\"https://example.org/page\", \"mailto:name@example.org\") or \"#BookmarkName\" for a place in this document; got \"{l}\""
            ))
            .at(format!("{at}.link")));
        }
    }
    Ok(run)
}

/// The content of a paragraph, item or cell: `"text"` or `"runs"`.
pub(super) fn parse_content(m: &Map<String, Value>, at: &str) -> Result<Vec<RunSpec>> {
    match (m.get("text"), m.get("runs")) {
        (Some(Value::String(t)), None) => Ok(vec![RunSpec {
            text: t.clone(),
            ..RunSpec::default()
        }]),
        (None, Some(Value::Array(items))) => items
            .iter()
            .enumerate()
            .map(|(i, r)| parse_run(r, &format!("{at}.runs[{i}]")))
            .collect(),
        (Some(_), Some(_)) => {
            Err(invalid(format!("{at}: give \"text\" or \"runs\", not both")).at(format!("{at}.runs")))
        }
        (Some(other), None) => {
            Err(invalid(format!("{at}.text must be a string, got {other}")).at(format!("{at}.text")))
        }
        (None, Some(other)) => Err(invalid(format!(
            "{at}.runs must be a list like [{{\"text\": \"Label: \", \"bold\": true}}, \"plain text\"], got {other}"
        ))
        .at(format!("{at}.runs"))),
        (None, None) => Err(invalid(format!(
            "{at} needs \"text\": \"...\" or \"runs\": [{{\"text\": \"...\", \"bold\": true}}, ...]"
        ))
        .at(format!("{at}.text"))),
    }
}

fn parse_kind(v: Option<&Value>, at: &str, default: Option<bool>) -> Result<bool> {
    match v.and_then(Value::as_str) {
        Some("number" | "numbered" | "ordered" | "decimal") => Ok(true),
        Some("bullet" | "bulleted" | "unordered" | "bullets") => Ok(false),
        None if v.is_none_or(Value::is_null) && default.is_some() => Ok(default.expect("checked")),
        _ => Err(invalid(format!(
            "{at}.kind must be \"number\" or \"bullet\"{}",
            match v {
                Some(x) if !x.is_null() => format!(", got {x}"),
                _ => String::new(),
            }
        ))
        .at(format!("{at}.kind"))),
    }
}

fn parse_list(
    m: &Map<String, Value>,
    at: &str,
    parent: Option<bool>,
    depth: u32,
) -> Result<ListSpec> {
    if depth > 8 {
        return Err(
            invalid(format!("{at}: Word lists have nine levels at most")).at(at.to_string()),
        );
    }
    let number = parse_kind(m.get("kind"), at, parent)?;
    let items = match m.get("items") {
        Some(Value::Array(a)) if !a.is_empty() => a,
        _ => {
            return Err(invalid(format!(
                "{at} needs \"items\": a list of strings or {{\"text\": \"...\", \"sublist\": {{\"kind\": \"bullet\", \"items\": [...]}}}}"
            ))
            .at(format!("{at}.items")))
        }
    };
    let mut out = vec![];
    for (i, item) in items.iter().enumerate() {
        let at = format!("{at}.items[{i}]");
        match item {
            Value::String(s) => out.push(ItemSpec {
                runs: vec![RunSpec {
                    text: s.clone(),
                    ..RunSpec::default()
                }],
                sub: None,
            }),
            Value::Object(o) => {
                unknown(o, &["text", "runs", "sublist"], &at, "a list item")?;
                let sub = match o.get("sublist") {
                    None | Some(Value::Null) => None,
                    Some(Value::Object(s)) => {
                        let at = format!("{at}.sublist");
                        unknown(s, &["kind", "items"], &at, "a sublist")?;
                        Some(parse_list(s, &at, Some(number), depth + 1)?)
                    }
                    Some(other) => {
                        return Err(invalid(format!(
                            "{at}.sublist must be {{\"kind\"?: \"bullet\", \"items\": [...]}}, got {other}"
                        ))
                        .at(format!("{at}.sublist")))
                    }
                };
                out.push(ItemSpec {
                    runs: parse_content(o, &at)?,
                    sub,
                });
            }
            other => {
                return Err(invalid(format!(
                    "{at} must be a string or {{\"text\": \"...\"}}, got {other}"
                ))
                .at(at))
            }
        }
    }
    Ok(ListSpec { number, items: out })
}

fn parse_block(v: &Value, at: &str) -> Result<BlockSpec> {
    if let Some(s) = v.as_str() {
        return Ok(BlockSpec::Para {
            kind: ParaKind::Body,
            runs: vec![RunSpec {
                text: s.to_string(),
                ..RunSpec::default()
            }],
            style: None,
            align: None,
        });
    }
    const TYPES: &str = "heading, title, paragraph, list, table, page_break";
    let m = v.as_object().ok_or_else(|| {
        invalid(format!(
            "{at} must be a string (a paragraph) or a block {{\"type\": ...}}; types: {TYPES}"
        ))
        .at(at.to_string())
    })?;
    let ty = match m.get("type") {
        None | Some(Value::Null) => "paragraph",
        Some(Value::String(s)) => s.as_str(),
        Some(other) => {
            return Err(
                invalid(format!("{at}.type must be one of {TYPES}, got {other}"))
                    .at(format!("{at}.type")),
            )
        }
    };
    let align = |m: &Map<String, Value>| -> Result<Option<&'static str>> {
        Ok(match text_of(m, "align", at)?.as_deref() {
            None => None,
            Some("left") => Some("left"),
            Some("center" | "centre") => Some("center"),
            Some("right") => Some("right"),
            Some("justify" | "justified" | "both") => Some("both"),
            Some(other) => {
                return Err(invalid(format!(
                    "{at}.align must be left, center, right or justify, got \"{other}\""
                ))
                .at(format!("{at}.align")))
            }
        })
    };
    match ty {
        "paragraph" => {
            unknown(
                m,
                &["type", "text", "runs", "style", "align"],
                at,
                "a paragraph",
            )?;
            Ok(BlockSpec::Para {
                kind: ParaKind::Body,
                runs: parse_content(m, at)?,
                style: text_of(m, "style", at)?.filter(|s| !s.trim().is_empty()),
                align: align(m)?,
            })
        }
        "heading" => {
            unknown(
                m,
                &["type", "level", "text", "runs", "align"],
                at,
                "a heading",
            )?;
            let level = match m.get("level") {
                None | Some(Value::Null) => 1,
                Some(l) => l.as_u64().filter(|l| (1..=9).contains(l)).ok_or_else(|| {
                    invalid(format!("{at}.level must be 1 to 9, got {l}")).at(format!("{at}.level"))
                })?,
            };
            Ok(BlockSpec::Para {
                kind: ParaKind::Heading(level as u8),
                runs: parse_content(m, at)?,
                style: None,
                align: align(m)?,
            })
        }
        "title" => {
            unknown(m, &["type", "text", "runs", "align"], at, "a title")?;
            Ok(BlockSpec::Para {
                kind: ParaKind::Title,
                runs: parse_content(m, at)?,
                style: None,
                align: align(m)?,
            })
        }
        "list" => {
            unknown(m, &["type", "kind", "items"], at, "a list")?;
            Ok(BlockSpec::List(parse_list(m, at, None, 0)?))
        }
        "table" => {
            unknown(
                m,
                &["type", "rows", "header", "style", "widths"],
                at,
                "a table",
            )?;
            let shape = || {
                invalid(format!(
                    "{at} needs \"rows\": a list of rows, each a list of cells (a string or {{\"text\"|\"runs\"}}), e.g. [[\"Owner\", \"Status\"], [\"Legal\", \"Pending\"]]"
                ))
                .at(format!("{at}.rows"))
            };
            let raw = m
                .get("rows")
                .and_then(Value::as_array)
                .filter(|r| !r.is_empty())
                .ok_or_else(shape)?;
            let mut out: Vec<Vec<Vec<RunSpec>>> = vec![];
            for (r, row) in raw.iter().enumerate() {
                let cells = row.as_array().filter(|c| !c.is_empty()).ok_or_else(shape)?;
                let mut line = vec![];
                for (c, cell) in cells.iter().enumerate() {
                    let at = format!("{at}.rows[{r}][{c}]");
                    line.push(match cell {
                        Value::String(s) => vec![RunSpec {
                            text: s.clone(),
                            ..RunSpec::default()
                        }],
                        Value::Number(_) | Value::Bool(_) => vec![RunSpec {
                            text: cell.to_string(),
                            ..RunSpec::default()
                        }],
                        Value::Null => vec![],
                        Value::Object(o) => {
                            unknown(o, &["text", "runs"], &at, "a cell")?;
                            parse_content(o, &at)?
                        }
                        other => {
                            return Err(invalid(format!(
                                "{at} must be a string or {{\"text\"|\"runs\"}}, got {other}"
                            ))
                            .at(at))
                        }
                    });
                }
                if let Some(first) = out.first() {
                    if first.len() != line.len() {
                        return Err(invalid(format!(
                            "{at}.rows[{r}] has {} cell(s) but the first row has {}; every row of a new table has the same number of cells (use \"\" for an empty cell)",
                            line.len(),
                            first.len()
                        ))
                        .at(format!("{at}.rows[{r}]")));
                    }
                }
                out.push(line);
            }
            let columns = out[0].len();
            if columns > 63 {
                return Err(
                    invalid(format!("{at}: a Word table has 63 columns at most"))
                        .at(at.to_string()),
                );
            }
            let widths = match m.get("widths") {
                None | Some(Value::Null) => None,
                Some(Value::Array(w))
                    if w.len() == columns && w.iter().all(|x| x.as_u64().is_some_and(|n| (1..=31680).contains(&n))) =>
                {
                    Some(w.iter().map(|x| x.as_u64().expect("checked") as u32).collect())
                }
                Some(other) => {
                    return Err(invalid(format!(
                        "{at}.widths must list one width per column ({columns}) in twentieths of a point (1440 = one inch), got {other}"
                    ))
                    .at(format!("{at}.widths")))
                }
            };
            let header = match m.get("header") {
                None | Some(Value::Null) => false,
                Some(Value::Bool(b)) => *b,
                Some(other) => {
                    return Err(
                        invalid(format!("{at}.header must be true or false, got {other}"))
                            .at(format!("{at}.header")),
                    )
                }
            };
            Ok(BlockSpec::Table {
                rows: out,
                header,
                style: text_of(m, "style", at)?.filter(|s| !s.trim().is_empty()),
                widths,
            })
        }
        "page_break" => {
            unknown(m, &["type"], at, "a page break")?;
            Ok(BlockSpec::PageBreak)
        }
        other => Err(invalid(format!(
            "{at}.type \"{other}\" is not a block type; types: {TYPES}"
        ))
        .at(format!("{at}.type"))),
    }
}

/// The `blocks` of an op.
pub(super) fn parse_blocks(v: &Value, at: &str) -> Result<Vec<BlockSpec>> {
    let items = v.as_array().filter(|a| !a.is_empty()).ok_or_else(|| {
        invalid(format!(
            "\"{at}\" must be a non-empty list of blocks, e.g. [{{\"type\": \"heading\", \"level\": 2, \"text\": \"Scope\"}}, \"A paragraph.\", {{\"type\": \"list\", \"kind\": \"bullet\", \"items\": [\"One\", \"Two\"]}}]"
        ))
        .at(at.to_string())
    })?;
    items
        .iter()
        .enumerate()
        .map(|(i, b)| parse_block(b, &format!("{at}[{i}]")))
        .collect()
}

fn plain(runs: &[RunSpec]) -> String {
    runs.iter().map(|r| r.text.as_str()).collect()
}

// ---------------------------------------------------------------- building

const PPR_ORDER: &[&str] = &[
    "pStyle",
    "keepNext",
    "keepLines",
    "pageBreakBefore",
    "framePr",
    "widowControl",
    "numPr",
    "suppressLineNumbers",
    "pBdr",
    "shd",
    "tabs",
    "suppressAutoHyphens",
    "kinsoku",
    "wordWrap",
    "overflowPunct",
    "topLinePunct",
    "autoSpaceDE",
    "autoSpaceDN",
    "bidi",
    "adjustRightInd",
    "snapToGrid",
    "spacing",
    "ind",
    "contextualSpacing",
    "mirrorIndents",
    "suppressOverlap",
    "jc",
    "textDirection",
    "textAlignment",
    "textboxTightWrap",
    "outlineLvl",
    "divId",
    "cnfStyle",
    "rPr",
    "sectPr",
    "pPrChange",
];

/// Put a property into `w:pPr` at its place in the schema's order,
/// replacing one of the same name.
pub(super) fn put_ppr(doc: &mut XmlDoc, p: NodeId, prop: NodeId) {
    let ppr = ensure_ppr(doc, p);
    let local = doc.local(prop).to_string();
    if let Some(old) = doc.child(ppr, W, &local) {
        doc.detach(old);
    }
    let rank = |l: &str| PPR_ORDER.iter().position(|x| *x == l).unwrap_or(usize::MAX);
    let later = doc
        .elements(ppr)
        .find(|&c| doc.ns(c) == W && rank(doc.local(c)) > rank(&local));
    match later {
        Some(l) => doc.insert_before(l, prop),
        None => doc.append(ppr, prop),
    }
}

/// One block that was built, for the receipt.
pub(super) struct Built {
    pub node: NodeId,
    pub what: &'static str,
    pub text: String,
}

pub(super) struct Builder {
    /// The part of the story the blocks are for.
    pub part: String,
    kind: StoryKind,
    /// A run of the story whose formatting new body text copies.
    base_run: Option<NodeId>,
    /// A `w:pPr` of the story that plain paragraphs copy.
    base_ppr: Option<NodeId>,
    /// The paragraph style of plain paragraphs (after a heading).
    body_style: Option<String>,
    /// Where the formatting of plain text was taken from.
    pub like: Option<String>,
    /// Width for new tables, in twentieths of a point.
    width: u32,
    styles: BTreeMap<&'static str, String>,
    pub notes: Vec<Side>,
}

/// Text width of the section a position of the body is in.
fn text_width(doc: &XmlDoc, from: Option<NodeId>) -> Option<u32> {
    let body = doc.child(doc.root(), W, "body")?;
    let kids: Vec<NodeId> = doc.elements(body).collect();
    let start = from
        .and_then(|n| kids.iter().position(|&k| doc.is_ancestor_or_self(k, n)))
        .unwrap_or(kids.len());
    let sect = kids[start.min(kids.len())..]
        .iter()
        .find_map(|&k| {
            if doc.is(k, W, "sectPr") {
                Some(k)
            } else {
                doc.path(k, W, &["pPr", "sectPr"])
            }
        })
        .or_else(|| doc.child(body, W, "sectPr"))?;
    let num = |n: Option<NodeId>, a: &str| -> Option<u32> { doc.attr(n?, W, a)?.parse().ok() };
    let size = doc.child(sect, W, "pgSz");
    let margins = doc.child(sect, W, "pgMar");
    let w = num(size, "w")?;
    Some(w.saturating_sub(
        num(margins, "left").unwrap_or(1440) + num(margins, "right").unwrap_or(1440),
    ))
}

impl Builder {
    /// A builder for content that goes to `slot`. New body text looks like
    /// the paragraph the slot was named by when that is body text; after a
    /// heading it takes the style the heading's style names as next.
    pub fn for_slot(engine: &DocxEngine, slot: &Slot) -> Result<Builder> {
        let doc = engine.doc(&slot.story.part)?;
        let mut b = Builder {
            part: slot.story.part.clone(),
            kind: slot.story.kind,
            base_run: None,
            base_ppr: None,
            body_style: None,
            like: None,
            width: 0,
            styles: BTreeMap::new(),
            notes: vec![],
        };
        let cell = doc
            .is(slot.parent, W, "tc")
            .then(|| doc.path(slot.parent, W, &["tcPr", "tcW"]))
            .flatten()
            .filter(|&w| doc.attr(w, W, "type").as_deref() == Some("dxa"))
            .and_then(|w| doc.attr(w, W, "w")?.parse::<u32>().ok());
        b.width = match cell {
            Some(w) => w.saturating_sub(216).max(720),
            None => {
                let at = match slot.insert {
                    super::slot::Insert::After(n) | super::slot::Insert::Before(n) => Some(n),
                    super::slot::Insert::Append(_) => None,
                };
                let main = engine.doc(engine.main_part())?;
                let in_body = slot.story.kind == StoryKind::Body;
                text_width(&main, at.filter(|_| in_body))
                    .filter(|w| *w >= 720)
                    .unwrap_or(9360)
            }
        };
        let Some((loaded, pi)) = &slot.anchor else {
            return Ok(b);
        };
        let styles = engine.styles()?;
        let pm = &loaded.model.paras[*pi];
        let node = pm.node;
        if heading_level(&doc, &styles, node).is_some() {
            if slot.after {
                let own = para_style(&doc, node);
                b.body_style = own
                    .as_ref()
                    .and_then(|id| styles.by_id.get(id))
                    .and_then(|s| s.next.clone())
                    .filter(|next| Some(next) != own.as_ref() && styles.by_id.contains_key(next))
                    .filter(|next| !styles.by_id[next].is_default);
            }
        } else if para_numbering(&doc, node).is_none() && !pm.text(View::Current).trim().is_empty()
        {
            b.base_ppr = doc.child(node, W, "pPr");
            b.base_run = dominant_run(pm);
            if b.base_ppr.is_some() || b.base_run.is_some_and(|r| doc.child(r, W, "rPr").is_some())
            {
                b.like = Some(loaded.address(*pi));
            }
        }
        Ok(b)
    }

    /// A builder for a story part that has no content to take after.
    pub fn for_part(part: &str, kind: StoryKind) -> Builder {
        Builder {
            part: part.to_string(),
            kind,
            base_run: None,
            base_ppr: None,
            body_style: None,
            like: None,
            width: 9360,
            styles: BTreeMap::new(),
            notes: vec![],
        }
    }

    /// Plain paragraphs take this paragraph style.
    pub fn with_body_style(mut self, id: String) -> Builder {
        self.body_style = Some(id);
        self
    }

    fn style(&mut self, engine: &mut DocxEngine, id: &'static str) -> Result<String> {
        if let Some(s) = self.styles.get(id) {
            return Ok(s.clone());
        }
        let found = ensure_style(engine, id, &mut self.notes)?;
        self.styles.insert(id, found.clone());
        Ok(found)
    }

    /// A paragraph style by name or id; a built-in one the document does
    /// not define yet is added.
    fn named_style(
        &mut self,
        engine: &mut DocxEngine,
        name: &str,
        kind: &str,
        at: &str,
    ) -> Result<String> {
        let styles = engine.styles()?;
        if let Some(s) = styles.find(name).filter(|s| s.kind == kind) {
            return Ok(s.id.clone());
        }
        if let Some(id) = built_in(name).filter(|id| {
            crate::blank::BUILT_IN
                .iter()
                .any(|(i, _, k)| i == id && *k == kind)
        }) {
            return self.style(engine, id);
        }
        let names: Vec<String> = styles
            .by_id
            .values()
            .filter(|s| s.kind == kind)
            .map(|s| s.name.clone())
            .take(40)
            .collect();
        Err(refuse(
            RefusalKind::TargetNotFound,
            format!(
                "no {kind} style named '{name}'. {} styles: {}",
                if kind == "table" {
                    "Table"
                } else {
                    "Paragraph"
                },
                names.join(", ")
            ),
        )
        .at(at.to_string())
        .with_option(FixOption::call(
            "List the styles",
            json!({"tool": "read", "target": "styles"}),
        )))
    }

    fn only_in_body(&self, what: &str, at: &str) -> Result<()> {
        if self.kind == StoryKind::Body {
            return Ok(());
        }
        Err(invalid(format!(
            "a {what} can only be attached to text of the body, not of a {}",
            self.kind.as_str()
        ))
        .at(at.to_string()))
    }

    fn format(doc: &mut XmlDoc, run: NodeId, spec: &RunSpec, rstyle: Option<&str>) {
        for (local, on, val) in [
            ("b", spec.bold, None),
            ("i", spec.italic, None),
            ("u", spec.underline, Some("single")),
        ] {
            if let Some(on) = on {
                set_run_toggle(doc, run, local, on, val);
            }
        }
        if let Some(s) = rstyle {
            set_run_toggle(doc, run, "rStyle", true, Some(s));
        }
    }

    fn mark_run(
        &mut self,
        engine: &mut DocxEngine,
        ctx: NodeId,
        style: &'static str,
        child: &str,
        id: &str,
    ) -> Result<NodeId> {
        let style = self.style(engine, style)?;
        let doc = engine.doc_mut(&self.part)?;
        element(
            doc,
            ctx,
            &format!(
                r#"<w:r><w:rPr><w:rStyle w:val="{}"/></w:rPr><w:{child} w:id="{id}"/></w:r>"#,
                escape_attr(&style)
            ),
        )
    }

    /// Append runs to a paragraph.
    fn inline(
        &mut self,
        engine: &mut DocxEngine,
        p: NodeId,
        runs: &[RunSpec],
        like: Option<NodeId>,
        bold: bool,
        at: &str,
    ) -> Result<()> {
        let mut open: Option<(String, NodeId)> = None;
        for spec in runs {
            let container = match &spec.link {
                None => {
                    open = None;
                    p
                }
                Some(url) => match &open {
                    Some((u, n)) if u == url => *n,
                    _ => {
                        let n = self.hyperlink(engine, p, url)?;
                        open = Some((url.clone(), n));
                        n
                    }
                },
            };
            let link_style = match spec.link {
                Some(_) => Some(self.style(engine, "Hyperlink")?),
                None => None,
            };
            let comment = match &spec.comment {
                Some(c) => {
                    self.only_in_body("comment", at)?;
                    let id = add_comment(engine, c, &mut self.notes)?;
                    let doc = engine.doc_mut(&self.part)?;
                    let start = doc.new_element(p, W, "commentRangeStart", "w");
                    doc.set_attr(start, W, "id", "w", &id);
                    doc.append(container, start);
                    Some(id)
                }
                None => None,
            };
            let doc = engine.doc_mut(&self.part)?;
            let mut shaped = spec.clone();
            if bold && shaped.bold.is_none() {
                shaped.bold = Some(true);
            }
            if let Some(instr) = &spec.field {
                let word = instr
                    .split_whitespace()
                    .next()
                    .unwrap_or("")
                    .to_ascii_uppercase();
                // a page number is laid out by Word; other results are
                // computed when the document is opened
                let paged = matches!(word.as_str(), "PAGE" | "NUMPAGES" | "SECTIONPAGES");
                let result = if !spec.text.is_empty() {
                    spec.text.clone()
                } else if paged {
                    "1".to_string()
                } else {
                    String::new()
                };
                let dirty = if paged { "" } else { r#" w:dirty="true""# };
                let pieces = [
                    format!(r#"<w:fldChar w:fldCharType="begin"{dirty}/>"#),
                    format!(
                        r#"<w:instrText xml:space="preserve"> {} </w:instrText>"#,
                        escape_text(instr)
                    ),
                    r#"<w:fldChar w:fldCharType="separate"/>"#.to_string(),
                    String::new(),
                    r#"<w:fldChar w:fldCharType="end"/>"#.to_string(),
                ];
                for (i, piece) in pieces.iter().enumerate() {
                    if i == 3 && result.is_empty() {
                        continue;
                    }
                    let run = new_run(doc, p, like, if i == 3 { &result } else { "" });
                    if i != 3 {
                        let child = element(doc, p, piece)?;
                        doc.append(run, child);
                    }
                    Self::format(doc, run, &shaped, None);
                    doc.append(container, run);
                }
            } else if !spec.text.is_empty() {
                let run = new_run(doc, p, like, &spec.text);
                Self::format(doc, run, &shaped, link_style.as_deref());
                doc.append(container, run);
            }
            if let Some(id) = comment {
                let doc = engine.doc_mut(&self.part)?;
                let end = doc.new_element(p, W, "commentRangeEnd", "w");
                doc.set_attr(end, W, "id", "w", &id);
                doc.append(container, end);
                let mark = self.mark_run(engine, p, "CommentReference", "commentReference", &id)?;
                engine.doc_mut(&self.part)?.append(container, mark);
            }
            for (text, kind) in [
                (&spec.footnote, NoteKind::Footnote),
                (&spec.endnote, NoteKind::Endnote),
            ] {
                let Some(text) = text else { continue };
                self.only_in_body(kind.word(), at)?;
                let (_, id, _) = add_note(engine, kind, text, &mut self.notes)?;
                let (style, child) = match kind {
                    NoteKind::Footnote => ("FootnoteReference", "footnoteReference"),
                    NoteKind::Endnote => ("EndnoteReference", "endnoteReference"),
                };
                let mark = self.mark_run(engine, p, style, child, &id)?;
                engine.doc_mut(&self.part)?.append(container, mark);
            }
        }
        Ok(())
    }

    fn hyperlink(&mut self, engine: &mut DocxEngine, p: NodeId, url: &str) -> Result<NodeId> {
        if let Some(bookmark) = url.strip_prefix('#') {
            let doc = engine.doc_mut(&self.part)?;
            let h = doc.new_element(p, W, "hyperlink", "w");
            doc.set_attr(h, W, "anchor", "w", bookmark);
            doc.set_attr(h, W, "history", "w", "1");
            doc.append(p, h);
            return Ok(h);
        }
        let rid = pkg::external_rel(engine, &self.part, REL_HYPERLINK, url)?;
        let doc = engine.doc_mut(&self.part)?;
        let prefix = ensure_ns(doc, NS_R, "r");
        let h = doc.new_element(p, W, "hyperlink", "w");
        doc.set_attr_q(h, &format!("{prefix}:id"), R, &rid);
        doc.set_attr(h, W, "history", "w", "1");
        doc.append(p, h);
        Ok(h)
    }

    /// A new paragraph. With `copy` it takes the paragraph formatting of
    /// the anchor paragraph; `like` is the run its text is formatted like.
    #[allow(clippy::too_many_arguments)]
    fn paragraph(
        &mut self,
        engine: &mut DocxEngine,
        ctx: NodeId,
        style: Option<&str>,
        copy: bool,
        like: Option<NodeId>,
        runs: &[RunSpec],
        bold: bool,
        at: &str,
    ) -> Result<NodeId> {
        let doc = engine.doc_mut(&self.part)?;
        let p = doc.new_element(ctx, W, "p", "w");
        if let Some(src) = self.base_ppr.filter(|_| copy) {
            let ppr = doc.deep_clone(src);
            for c in doc.elements(ppr).collect::<Vec<_>>() {
                if doc.ns(c) == W
                    && matches!(
                        doc.local(c),
                        "sectPr"
                            | "pPrChange"
                            | "numPr"
                            | "pageBreakBefore"
                            | "framePr"
                            | "cnfStyle"
                            | "divId"
                            | "rPr"
                    )
                {
                    doc.detach(c);
                }
            }
            if doc.elements(ppr).next().is_some() {
                doc.append(p, ppr);
            }
        }
        if let Some(id) = style {
            let s = doc.new_element(p, W, "pStyle", "w");
            doc.set_attr(s, W, "val", "w", id);
            put_ppr(doc, p, s);
        }
        self.inline(engine, p, runs, like, bold, at)?;
        Ok(p)
    }

    fn list(
        &mut self,
        engine: &mut DocxEngine,
        ctx: NodeId,
        list: &ListSpec,
        at: &str,
    ) -> Result<Vec<(NodeId, bool)>> {
        let list_style = engine
            .styles()?
            .find("List Paragraph")
            .filter(|s| s.kind == "paragraph")
            .map(|s| s.id.clone());
        let mut out = vec![];
        self.list_level(
            engine,
            ctx,
            list,
            0,
            None,
            None,
            list_style.as_deref(),
            &mut out,
            at,
        )?;
        Ok(out)
    }

    /// The items of one list level. Nested lists of the same kind share the
    /// numbering instance of their parent (one multilevel list); a nested
    /// list of the other kind gets its own.
    #[allow(clippy::too_many_arguments)]
    fn list_level(
        &mut self,
        engine: &mut DocxEngine,
        ctx: NodeId,
        list: &ListSpec,
        level: u32,
        inherited: Option<&ListNum>,
        parent_style: Option<&Option<String>>,
        list_style: Option<&str>,
        out: &mut Vec<(NodeId, bool)>,
        at: &str,
    ) -> Result<()> {
        let mut own;
        let num = match inherited {
            Some(n) => n,
            None => {
                let mut used = BTreeSet::new();
                list_levels(list, level, &mut used);
                let part = self.part.clone();
                own = new_list(
                    engine,
                    &part,
                    list.number,
                    &used,
                    list_style,
                    &mut self.notes,
                )?;
                // a sublist looks like the list it is in
                if let Some(style) = parent_style {
                    own.pstyle = style.clone();
                }
                &own
            }
        };
        for (i, item) in list.items.iter().enumerate() {
            let at = format!("{at}.items[{i}]");
            let like = self.base_run;
            let p = self.paragraph(
                engine,
                ctx,
                num.pstyle.as_deref(),
                false,
                like,
                &item.runs,
                false,
                &at,
            )?;
            let doc = engine.doc_mut(&self.part)?;
            let numpr = element(
                doc,
                ctx,
                &format!(
                    r#"<w:numPr><w:ilvl w:val="{level}"/><w:numId w:val="{}"/></w:numPr>"#,
                    escape_attr(&num.num_id)
                ),
            )?;
            put_ppr(doc, p, numpr);
            out.push((p, list.number));
            if let Some(sub) = &item.sub {
                let same = (sub.number == list.number).then_some(num);
                self.list_level(
                    engine,
                    ctx,
                    sub,
                    level + 1,
                    same,
                    Some(&num.pstyle),
                    list_style,
                    out,
                    &format!("{at}.sublist"),
                )?;
            }
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn table(
        &mut self,
        engine: &mut DocxEngine,
        ctx: NodeId,
        cells: &[Vec<Vec<RunSpec>>],
        header: bool,
        style: Option<&str>,
        widths: Option<&[u32]>,
        at: &str,
    ) -> Result<NodeId> {
        let columns = cells[0].len();
        let style_id = match style {
            Some(name) => self.named_style(engine, name, "table", &format!("{at}.style"))?,
            None => {
                // the style the document's own tables use most, else Table Grid
                let doc = engine.doc(&self.part)?;
                let mut used: BTreeMap<String, usize> = BTreeMap::new();
                for n in crate::story::live_descendants(&doc, doc.document()) {
                    if doc.is(n, W, "tblStyle") {
                        if let Some(v) = doc.attr(n, W, "val") {
                            *used.entry(v).or_default() += 1;
                        }
                    }
                }
                drop(doc);
                let styles = engine.styles()?;
                let best = used
                    .into_iter()
                    .filter(|(id, _)| styles.by_id.get(id).is_some_and(|s| s.kind == "table"))
                    .max_by(|a, b| a.1.cmp(&b.1).then(b.0.cmp(&a.0)))
                    .map(|(id, _)| id);
                match best {
                    Some(id) => id,
                    None => self.style(engine, "TableGrid")?,
                }
            }
        };
        // does the style itself set the first row apart?
        let styled_header = {
            let part = engine.main_related("styles");
            match part {
                Some(part) => {
                    let doc = engine.doc(&part)?;
                    let found = doc.elements(doc.root()).any(|s| {
                        doc.attr(s, W, "styleId").as_deref() == Some(style_id.as_str())
                            && doc.elements(s).any(|c| {
                                doc.is(c, W, "tblStylePr")
                                    && doc.attr(c, W, "type").as_deref() == Some("firstRow")
                            })
                    });
                    found
                }
                None => false,
            }
        };
        let widths: Vec<u32> = match widths {
            Some(w) => w.to_vec(),
            None => vec![(self.width / columns as u32).max(1); columns],
        };
        let mut xml = format!(
            r#"<w:tbl><w:tblPr><w:tblStyle w:val="{}"/><w:tblW w:w="0" w:type="auto"/><w:tblLook w:val="04A0" w:firstRow="1" w:lastRow="0" w:firstColumn="1" w:lastColumn="0" w:noHBand="0" w:noVBand="1"/></w:tblPr><w:tblGrid>"#,
            escape_attr(&style_id)
        );
        for w in &widths {
            xml.push_str(&format!(r#"<w:gridCol w:w="{w}"/>"#));
        }
        xml.push_str("</w:tblGrid>");
        for r in 0..cells.len() {
            xml.push_str("<w:tr>");
            if header && r == 0 {
                xml.push_str("<w:trPr><w:tblHeader/></w:trPr>");
            }
            for w in &widths {
                xml.push_str(&format!(
                    r#"<w:tc><w:tcPr><w:tcW w:w="{w}" w:type="dxa"/></w:tcPr></w:tc>"#
                ));
            }
            xml.push_str("</w:tr>");
        }
        xml.push_str("</w:tbl>");
        let tbl = element(engine.doc_mut(&self.part)?, ctx, &xml)?;
        let grid: Vec<Vec<NodeId>> = {
            let doc = engine.doc(&self.part)?;
            rows(&doc, tbl)
                .into_iter()
                .map(|r| crate::model::cells(&doc, r))
                .collect()
        };
        for (r, line) in cells.iter().enumerate() {
            for (c, runs) in line.iter().enumerate() {
                let bold = header && r == 0 && !styled_header;
                let at = format!("{at}.rows[{r}][{c}]");
                let like = self.base_run;
                let p = self.paragraph(engine, tbl, None, false, like, runs, bold, &at)?;
                engine.doc_mut(&self.part)?.append(grid[r][c], p);
            }
        }
        Ok(tbl)
    }

    /// Build the blocks as detached nodes of the story's tree. `ctx` is the
    /// element they will be children of.
    pub fn build(
        &mut self,
        engine: &mut DocxEngine,
        ctx: NodeId,
        blocks: &[BlockSpec],
        at: &str,
    ) -> Result<Vec<Built>> {
        let mut out = vec![];
        for (i, block) in blocks.iter().enumerate() {
            let at = format!("{at}[{i}]");
            match block {
                BlockSpec::Para {
                    kind,
                    runs,
                    style,
                    align,
                } => {
                    const HEADINGS: [&str; 9] = [
                        "Heading1", "Heading2", "Heading3", "Heading4", "Heading5", "Heading6",
                        "Heading7", "Heading8", "Heading9",
                    ];
                    let (style_id, copy, like, what) = match (kind, style) {
                        (ParaKind::Heading(n), _) => (
                            Some(self.style(engine, HEADINGS[*n as usize - 1])?),
                            false,
                            None,
                            "heading",
                        ),
                        (ParaKind::Title, _) => {
                            (Some(self.style(engine, "Title")?), false, None, "title")
                        }
                        // a style asked for by name is taken as it is
                        (ParaKind::Body, Some(name)) => {
                            let id = self.named_style(
                                engine,
                                name,
                                "paragraph",
                                &format!("{at}.style"),
                            )?;
                            let default = engine
                                .styles()?
                                .by_id
                                .get(&id)
                                .is_some_and(|s| s.is_default);
                            ((!default).then_some(id), false, None, "paragraph")
                        }
                        (ParaKind::Body, None) => {
                            (self.body_style.clone(), true, self.base_run, "paragraph")
                        }
                    };
                    let p = self.paragraph(
                        engine,
                        ctx,
                        style_id.as_deref(),
                        copy,
                        like,
                        runs,
                        false,
                        &at,
                    )?;
                    if let Some(a) = align {
                        let doc = engine.doc_mut(&self.part)?;
                        let jc = doc.new_element(p, W, "jc", "w");
                        doc.set_attr(jc, W, "val", "w", a);
                        put_ppr(doc, p, jc);
                    }
                    out.push(Built {
                        node: p,
                        what,
                        text: plain(runs),
                    });
                }
                BlockSpec::List(list) => {
                    let items = self.list(engine, ctx, list, &at)?;
                    let mut texts = vec![];
                    fn collect(l: &ListSpec, out: &mut Vec<String>) {
                        for i in &l.items {
                            out.push(plain(&i.runs));
                            if let Some(s) = &i.sub {
                                collect(s, out);
                            }
                        }
                    }
                    collect(list, &mut texts);
                    for ((node, number), text) in items.into_iter().zip(texts) {
                        out.push(Built {
                            node,
                            what: if number {
                                "numbered_item"
                            } else {
                                "bullet_item"
                            },
                            text,
                        });
                    }
                }
                BlockSpec::Table {
                    rows,
                    header,
                    style,
                    widths,
                } => {
                    let tbl = self.table(
                        engine,
                        ctx,
                        rows,
                        *header,
                        style.as_deref(),
                        widths.as_deref(),
                        &at,
                    )?;
                    let text = rows
                        .iter()
                        .map(|r| r.iter().map(|c| plain(c)).collect::<Vec<_>>().join(" | "))
                        .collect::<Vec<_>>()
                        .join(" / ");
                    out.push(Built {
                        node: tbl,
                        what: "table",
                        text,
                    });
                }
                BlockSpec::PageBreak => {
                    let doc = engine.doc_mut(&self.part)?;
                    let p = element(doc, ctx, r#"<w:p><w:r><w:br w:type="page"/></w:r></w:p>"#)?;
                    out.push(Built {
                        node: p,
                        what: "page_break",
                        text: String::new(),
                    });
                }
            }
        }
        if let Some(like) = &self.like {
            if out
                .iter()
                .any(|b| b.what != "heading" && b.what != "title" && b.what != "page_break")
            {
                side(
                    &mut self.notes,
                    like,
                    "formatting",
                    "new body text copies the formatting of this paragraph (give a paragraph a \"style\" to choose another)".to_string(),
                );
            }
        }
        Ok(out)
    }
}

/// The levels a list uses with one numbering instance: its own and those
/// of nested lists of the same kind.
fn list_levels(list: &ListSpec, level: u32, out: &mut BTreeSet<u32>) {
    out.insert(level);
    for i in &list.items {
        if let Some(s) = i.sub.as_ref().filter(|s| s.number == list.number) {
            list_levels(s, level + 1, out);
        }
    }
}

// ---------------------------------------------------------------- tracking

fn wrap_runs(
    doc: &mut XmlDoc,
    container: NodeId,
    t: &Track,
    ids: &mut IdAlloc,
    revisions: &mut Vec<u64>,
) {
    let kids: Vec<NodeId> = doc.elements(container).collect();
    let mut group: Vec<NodeId> = vec![];
    let flush =
        |doc: &mut XmlDoc, group: &mut Vec<NodeId>, ids: &mut IdAlloc, revisions: &mut Vec<u64>| {
            if let (Some(&first), Some(&last)) = (group.first(), group.last()) {
                let id = ids.take();
                revisions.push(id);
                let ins = new_revision(doc, container, "ins", id, t);
                doc.wrap(first, last, ins);
            }
            group.clear();
        };
    for k in kids {
        // a pending deletion in copied content is part of the insertion too:
        // w:ins > w:del, as Word writes it, so rejecting the insertion
        // removes the deleted text with the rest
        if doc.is(k, W, "r") || doc.is(k, W, "del") || doc.is(k, W, "moveFrom") {
            group.push(k);
            continue;
        }
        flush(doc, &mut group, ids, revisions);
        if doc.ns(k) == W && matches!(doc.local(k), "hyperlink" | "smartTag" | "fldSimple") {
            wrap_runs(doc, k, t, ids, revisions);
        } else if doc.is(k, W, "sdt") {
            if let Some(content) = doc.child(k, W, "sdtContent") {
                wrap_runs(doc, content, t, ids, revisions);
            }
        }
    }
    flush(doc, &mut group, ids, revisions);
}

/// Record a new block as a tracked insertion: every run in a `w:ins`, every
/// paragraph mark and table row marked inserted. Runs that already sit in an
/// insertion are left as they are; pending deletions (of text, a paragraph
/// mark or a row) get the insertion around or next to them.
pub(super) fn mark_inserted(
    doc: &mut XmlDoc,
    block: NodeId,
    t: &Track,
    ids: &mut IdAlloc,
    revisions: &mut Vec<u64>,
) {
    if doc.is(block, W, "p") {
        if !matches!(para_mark_revision(doc, block), Some(("ins" | "moveTo", _))) {
            let id = ids.take();
            revisions.push(id);
            mark_paragraph(doc, block, "ins", id, t);
        }
        wrap_runs(doc, block, t, ids, revisions);
    } else if doc.is(block, W, "tbl") {
        for row in rows(doc, block) {
            let trpr = match doc.child(row, W, "trPr") {
                Some(n) => n,
                None => {
                    let n = doc.new_element(row, W, "trPr", "w");
                    let at = doc
                        .elements(row)
                        .find(|&c| !doc.is(c, W, "tblPrEx"))
                        .and_then(|c| doc.index_in_parent(c))
                        .unwrap_or(0);
                    doc.insert(row, at, n);
                    n
                }
            };
            if !doc.elements(trpr).any(|c| doc.is(c, W, "ins")) {
                let id = ids.take();
                revisions.push(id);
                let ins = new_revision(doc, trpr, "ins", id, t);
                // w:ins comes before w:del and w:trPrChange
                let next = doc
                    .elements(trpr)
                    .find(|&c| doc.is(c, W, "del") || doc.is(c, W, "trPrChange"));
                match next {
                    Some(b) => doc.insert_before(b, ins),
                    None => doc.append(trpr, ins),
                }
            }
            for cell in crate::model::cells(doc, row) {
                for b in doc.elements(cell).collect::<Vec<_>>() {
                    mark_inserted(doc, b, t, ids, revisions);
                }
            }
        }
    } else if doc.is(block, W, "sdt") {
        if let Some(content) = doc.child(block, W, "sdtContent") {
            for b in doc.elements(content).collect::<Vec<_>>() {
                mark_inserted(doc, b, t, ids, revisions);
            }
        }
    }
}
