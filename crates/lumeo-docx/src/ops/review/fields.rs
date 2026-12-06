//! Fields: insert one, set a stored result, ask Word to update on open.
//!
//! A field is written the way Word writes it: a run with `w:fldChar` begin,
//! a run with the instruction (`w:instrText`), a separator, the stored
//! result and an end mark. The engine cannot compute what Word computes
//! (page numbers, today's date, a table of contents), so a new field gets
//! the best stored result that is known without Word and is marked
//! `w:dirty`, which makes Word recompute it when the document is opened.

use super::parts::{child, el, flag, given, required_text, settings_put, text_field};
use super::place::Spot;
use crate::anchor::{clip, parse_address, Loaded, Place};
use crate::edit::{new_run, replace_range, IdAlloc};
use crate::model::{Field, ItemKind, Mark, View};
use crate::names::{NS_XML, W};
use crate::ops::paragraphs::mark_paragraph;
use crate::ops::OpCtx;
use crate::read::review::{bookmark_facts, field_id, field_target, BookmarkFacts};
use crate::track::{author_of, new_revision, Track};
use crate::{invalid, refuse, unsupported, DocxEngine};
use lumeo_core::xmltree::{NodeId, XmlDoc};
use lumeo_core::{FixOption, RefusalKind, Result};
use serde_json::{json, Value};

/// Field names Word knows. An instruction that starts with anything else
/// is read by Word as a reference to a bookmark of that name.
const KNOWN: &[&str] = &[
    "ADDRESSBLOCK",
    "ASK",
    "AUTHOR",
    "AUTONUM",
    "AUTONUMLGL",
    "AUTONUMOUT",
    "AUTOTEXT",
    "BIBLIOGRAPHY",
    "CITATION",
    "COMMENTS",
    "COMPARE",
    "CREATEDATE",
    "DATABASE",
    "DATE",
    "DOCPROPERTY",
    "DOCVARIABLE",
    "EDITTIME",
    "EQ",
    "FILENAME",
    "FILESIZE",
    "FILLIN",
    "GOTOBUTTON",
    "GREETINGLINE",
    "HYPERLINK",
    "IF",
    "INCLUDEPICTURE",
    "INCLUDETEXT",
    "INDEX",
    "INFO",
    "KEYWORDS",
    "LASTSAVEDBY",
    "LINK",
    "LISTNUM",
    "MACROBUTTON",
    "MERGEFIELD",
    "MERGEREC",
    "MERGESEQ",
    "NEXT",
    "NEXTIF",
    "NOTEREF",
    "NUMCHARS",
    "NUMPAGES",
    "NUMWORDS",
    "PAGE",
    "PAGEREF",
    "PRINT",
    "PRINTDATE",
    "PRIVATE",
    "QUOTE",
    "RD",
    "REF",
    "REVNUM",
    "SAVEDATE",
    "SECTION",
    "SECTIONPAGES",
    "SEQ",
    "SET",
    "SKIPIF",
    "STYLEREF",
    "SUBJECT",
    "SYMBOL",
    "TA",
    "TC",
    "TEMPLATE",
    "TIME",
    "TITLE",
    "TOA",
    "TOC",
    "USERADDRESS",
    "USERINITIALS",
    "USERNAME",
    "XE",
];

const DATE_KINDS: &[&str] = &["DATE", "TIME", "CREATEDATE", "SAVEDATE", "PRINTDATE"];
const TOC_PLACEHOLDER: &str = "Update this field to build the table of contents.";

// ---------------------------------------------------------------- building

/// The runs of a complex field, detached, in order. The begin mark is
/// flagged `w:dirty` so Word recomputes the result.
pub(super) fn field_runs(
    doc: &mut XmlDoc,
    context: NodeId,
    like: Option<NodeId>,
    instr: &str,
    result: &str,
) -> Vec<NodeId> {
    let mut out = vec![];
    let char_run = |doc: &mut XmlDoc, ty: &str, dirty: bool| {
        let run = new_run(doc, context, like, "");
        let c = child(doc, run, "fldChar");
        doc.set_attr(c, W, "fldCharType", "w", ty);
        if dirty {
            doc.set_attr(c, W, "dirty", "w", "true");
        }
        run
    };
    out.push(char_run(doc, "begin", true));
    let code = new_run(doc, context, like, "");
    let t = child(doc, code, "instrText");
    doc.set_text(t, &format!(" {} ", instr.trim()));
    doc.set_attr_q(t, "xml:space", NS_XML, "preserve");
    out.push(code);
    out.push(char_run(doc, "separate", false));
    if !result.is_empty() {
        out.push(new_run(doc, context, like, result));
    }
    out.push(char_run(doc, "end", false));
    out
}

/// A bookmark by name (Word compares bookmark names without case).
pub(super) fn find_bookmark<'a>(
    marks: &'a [BookmarkFacts],
    name: &str,
) -> Option<&'a BookmarkFacts> {
    marks.iter().find(|b| b.name.eq_ignore_ascii_case(name))
}

/// The refusal for a field that points at a bookmark the document lacks.
pub(super) fn no_bookmark(
    marks: &[BookmarkFacts],
    name: &str,
    op: &Value,
    field: &str,
    fix: &dyn Fn(&Value, &str) -> Value,
) -> lumeo_core::Refusal {
    let visible: Vec<&str> = marks
        .iter()
        .filter(|b| !b.name.starts_with('_'))
        .map(|b| b.name.as_str())
        .collect();
    let mut r = refuse(
        RefusalKind::TargetNotFound,
        format!(
            "there is no bookmark named '{name}'; the field would show an error in Word. Bookmarks: {}",
            if visible.is_empty() {
                "none".to_string()
            } else {
                visible
                    .iter()
                    .take(30)
                    .copied()
                    .collect::<Vec<_>>()
                    .join(", ")
            }
        ),
    )
    .at(field.to_string())
    .with_option(FixOption::call(
        "List the bookmarks",
        json!({"tool": "read", "target": "bookmarks"}),
    ));
    for b in visible.iter().take(6) {
        r = r.with_option(FixOption::ops(format!("Point at {b}"), vec![fix(op, b)]));
    }
    r
}

struct Built {
    /// First word of the instruction, upper-cased.
    kind: String,
    instr: String,
    result: String,
}

/// `Pages` of the extended properties: what Word last counted.
fn stored_pages(engine: &DocxEngine) -> Option<String> {
    let rels = lumeo_core::rels::relationships(&engine.pkg, "").ok()?;
    let part = rels
        .into_iter()
        .find(|r| r.short_type() == "extended-properties")?
        .target_part?;
    let xml = engine.pkg.part_str(&part).ok()?;
    let rest = &xml[xml.find("<Pages>")? + 7..];
    let n = rest[..rest.find('<')?].trim();
    (!n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()) && n != "0").then(|| n.to_string())
}

fn build(engine: &DocxEngine, op: &Value, stories: &[Loaded]) -> Result<Built> {
    let raw = required_text(op, "field")?.trim().to_string();
    let first = raw.split_whitespace().next().unwrap_or_default();
    let kind = first.trim_start_matches('\\').to_ascii_uppercase();
    let formula = raw.starts_with('=');
    if !formula && !KNOWN.contains(&kind.as_str()) {
        return Err(invalid(format!(
            "'{first}' is not a Word field. \"field\" is a field name (PAGE, NUMPAGES, DATE, REF, PAGEREF, TOC, SEQ, STYLEREF, AUTHOR, TITLE, FILENAME, ...) or a whole field instruction such as \"DATE \\@ \\\"d MMMM yyyy\\\"\""
        ))
        .at("field"));
    }
    let whole = formula || raw.split_whitespace().count() > 1;
    let marks = bookmark_facts(stories);
    let mut instr = if formula { raw.clone() } else { kind.clone() };
    if whole {
        for k in ["bookmark", "format", "levels"] {
            if given(op, k) {
                return Err(invalid(format!(
                    "\"field\" is already a whole instruction ('{}'); \"{k}\" only goes with a bare field name. Put the switch in the instruction, or give the name alone",
                    clip(&raw, 60)
                ))
                .at(k.to_string()));
            }
        }
        instr = if formula {
            raw.clone()
        } else {
            format!("{kind}{}", &raw[first.len()..])
        };
    } else {
        let bookmark = text_field(op, "bookmark")?;
        let format = text_field(op, "format")?;
        let levels = text_field(op, "levels")?;
        let takes_bookmark = matches!(kind.as_str(), "REF" | "PAGEREF" | "NOTEREF");
        match bookmark {
            Some(b) if takes_bookmark => {
                let b = b.trim();
                let Some(found) = find_bookmark(&marks, b) else {
                    return Err(no_bookmark(&marks, b, op, "bookmark", &|op, name| {
                        let mut o = op.clone();
                        o["bookmark"] = json!(name);
                        o
                    }));
                };
                instr = format!("{kind} {}", found.name);
            }
            Some(_) => {
                return Err(invalid(format!(
                    "\"bookmark\" goes with REF, PAGEREF and NOTEREF, not with {kind}"
                ))
                .at("bookmark"))
            }
            None if takes_bookmark => {
                return Err(invalid(format!(
                    "a {kind} field points at a bookmark: add \"bookmark\": \"Name\" (read bookmarks lists them)"
                ))
                .at("bookmark"))
            }
            None => {}
        }
        match format {
            Some(f) if DATE_KINDS.contains(&kind.as_str()) => {
                if f.contains('"') || f.trim().is_empty() {
                    return Err(invalid(
                        "\"format\" is a date picture such as MMMM d, yyyy (no quotation marks)",
                    )
                    .at("format"));
                }
                instr = format!("{kind} \\@ \"{}\"", f.trim());
            }
            Some(_) => {
                return Err(invalid(format!(
                    "\"format\" is a date picture and goes with {}; for {kind} put the switch in \"field\" as a whole instruction",
                    DATE_KINDS.join(", ")
                ))
                .at("format"))
            }
            None => {}
        }
        match levels {
            Some(l) if kind == "TOC" => {
                let ok = l.split_once('-').is_some_and(|(a, b)| {
                    let n = |s: &str| s.trim().parse::<u8>().ok().filter(|n| (1..=9).contains(n));
                    matches!((n(a), n(b)), (Some(a), Some(b)) if a <= b)
                });
                if !ok {
                    return Err(invalid(format!(
                        "\"levels\" is a range of heading levels such as \"1-3\", got \"{l}\""
                    ))
                    .at("levels"));
                }
                instr = format!("TOC \\o \"{}\" \\h \\z \\u", l.replace(' ', ""));
            }
            Some(_) => {
                return Err(
                    invalid(format!("\"levels\" goes with TOC, not with {kind}")).at("levels"),
                )
            }
            None if kind == "TOC" => instr = "TOC \\o \"1-3\" \\h \\z \\u".to_string(),
            None => {}
        }
    }
    // a whole instruction that points at a bookmark is checked too
    let probe = Field {
        instr: instr.clone(),
        ..Field::default()
    };
    let target = field_target(&probe);
    if let Some(t) = &target {
        if find_bookmark(&marks, t).is_none() {
            return Err(no_bookmark(&marks, t, op, "field", &|op, name| {
                let mut o = op.clone();
                o["field"] = json!(instr.replacen(t.as_str(), name, 1));
                o
            }));
        }
    }
    let result = match text_field(op, "result")? {
        Some(r) => r.to_string(),
        None => match kind.as_str() {
            "PAGE" | "SECTION" | "SECTIONPAGES" | "PAGEREF" => "1".to_string(),
            "NUMPAGES" => stored_pages(engine).unwrap_or_else(|| "1".to_string()),
            "REF" => target
                .as_deref()
                .and_then(|t| find_bookmark(&marks, t))
                .map(|b| b.text.clone())
                .unwrap_or_default(),
            "TOC" => TOC_PLACEHOLDER.to_string(),
            _ => String::new(),
        },
    };
    Ok(Built {
        kind,
        instr,
        result,
    })
}

// ---------------------------------------------------------------- insert_field

/// Put a field at a spot of a paragraph. Returns the revision id when the
/// insertion was recorded as a tracked change.
pub(super) fn put_inline(
    engine: &mut DocxEngine,
    spot: &Spot,
    text_before: Option<&str>,
    instr: &str,
    result: &str,
    track: &Option<Track>,
) -> Result<Option<u64>> {
    let part = spot.loaded.story.part.clone();
    let mut ids = match track {
        Some(_) => Some(IdAlloc::start(engine)?),
        None => None,
    };
    let doc = engine.doc_mut(&part)?;
    let (mut cursor, like) = spot.cursor(doc, "a field").map_err(|r| r.at(spot.field))?;
    let mut nodes = vec![];
    if let Some(t) = text_before.filter(|t| !t.is_empty()) {
        nodes.push(new_run(doc, cursor.context(), like, t));
    }
    nodes.extend(field_runs(doc, cursor.context(), like, instr, result));
    for &n in &nodes {
        cursor.put(doc, n);
    }
    let mut revision = None;
    if let (Some(t), Some(ids)) = (track, ids.as_mut()) {
        let (first, last) = (nodes[0], *nodes.last().expect("a field has runs"));
        // inside the same author's pending insertion it is part of that one
        let own = doc
            .parent(first)
            .filter(|&p| doc.is(p, W, "ins") && author_of(doc, p) == t.author);
        if own.is_none() {
            let id = ids.take();
            revision = Some(id);
            let ins = new_revision(doc, first, "ins", id, t);
            doc.wrap(first, last, ins);
        }
    }
    if let Some(i) = ids {
        i.finish(engine);
    }
    Ok(revision)
}

pub(super) fn insert_field(engine: &mut DocxEngine, op: &Value, ctx: &mut OpCtx) -> Result<()> {
    let track = Track::parse(op)?;
    let text_before = text_field(op, "text_before")?;
    // known before the place is resolved, so a refusal that lists places
    // does not offer ops that would fail for this
    let toc = op["field"]
        .as_str()
        .and_then(|f| f.split_whitespace().next())
        .is_some_and(|k| k.eq_ignore_ascii_case("TOC"));
    if toc && text_before.is_some() {
        return Err(invalid(
            "a table of contents is written as a paragraph of its own; \"text_before\" has no place there",
        )
        .at("text_before"));
    }
    let spot = Spot::parse(engine, op, "the field")?;
    let stories = engine.load(None)?;
    let built = build(engine, op, &stories)?;
    drop(stories);
    let mut after = json!({"field": built.instr, "result": built.result});
    if built.kind == "TOC" {
        // a table of contents is a block of its own
        if text_before.is_some() {
            return Err(invalid(
                "a table of contents is written as a paragraph of its own; \"text_before\" has no place there",
            )
            .at("text_before"));
        }
        let anchor = spot.loaded.model.paras[spot.para].node;
        let part = spot.loaded.story.part.clone();
        let mut ids = match &track {
            Some(_) => Some(IdAlloc::start(engine)?),
            None => None,
        };
        let doc = engine.doc_mut(&part)?;
        let p = el(doc, anchor, "p");
        let runs = field_runs(doc, p, None, &built.instr, &built.result);
        for &r in &runs {
            doc.append(p, r);
        }
        if let (Some(t), Some(ids)) = (&track, ids.as_mut()) {
            let (mark, id) = (ids.take(), ids.take());
            mark_paragraph(doc, p, "ins", mark, t);
            let ins = new_revision(doc, p, "ins", id, t);
            doc.wrap(runs[0], *runs.last().expect("runs"), ins);
            after["revisions"] = json!([mark, id]);
        }
        if spot.after {
            doc.insert_after(anchor, p);
        } else {
            doc.insert_before(anchor, p);
        }
        if let Some(i) = ids {
            i.finish(engine);
        }
        let new_index = if spot.after { spot.para + 1 } else { spot.para };
        let total = spot.loaded.model.paras.len();
        let story = &spot.loaded.story.name;
        ctx.requested(
            format!("{story}/p{}", new_index + 1),
            "field",
            None,
            Some(after),
        );
        if new_index < total {
            ctx.shifted(
                format!("{story}/p{}-p{}", new_index + 2, total + 1),
                "paragraph_ids",
                Some(json!(format!("p{}-p{}", new_index + 1, total))),
                Some(json!(format!("p{}-p{}", new_index + 2, total + 1))),
            );
        }
        if !given(op, "result") {
            ctx.warn("the table of contents holds a placeholder line until Word updates the field (it does when the document is opened, because the field is marked dirty; update_fields_on_open asks Word to update every field)");
        }
        return Ok(());
    }
    let revision = put_inline(
        engine,
        &spot,
        text_before,
        &built.instr,
        &built.result,
        &track,
    )?;
    if let Some(id) = revision {
        after["revisions"] = json!([id]);
    }
    ctx.requested(spot.address(), "field", None, Some(after));
    if built.result.is_empty() {
        ctx.warn(format!(
            "the {} field has no stored result: it shows nothing until Word updates it (it is marked dirty). Pass \"result\" to store the text a reader should see before that",
            built.kind
        ));
    }
    Ok(())
}

// ---------------------------------------------------------------- naming a field

fn list_option() -> FixOption {
    FixOption::call(
        "List the fields",
        json!({"tool": "read", "target": "fields"}),
    )
}

/// The field an op names: its id from `read fields` (`f3`, `footer1/f1`) or
/// `{"paragraph"?, "kind"?, "instruction"?, "result"?, "story"?,
/// "occurrence"?}`. Returns the stories, the story's index and the field's.
fn pick_field(engine: &DocxEngine, op: &Value, key: &str) -> Result<(Vec<Loaded>, usize, usize)> {
    let stories = engine.load(None)?;
    let all: Vec<(usize, usize)> = stories
        .iter()
        .enumerate()
        .flat_map(|(si, l)| (0..l.model.fields.len()).map(move |fi| (si, fi)))
        .collect();
    let describe = |&(si, fi): &(usize, usize)| {
        let (l, f) = (&stories[si], &stories[si].model.fields[fi]);
        format!(
            "{} at {}: {} = '{}'",
            field_id(l, fi),
            l.address(f.para),
            clip(f.instr.trim(), 50),
            clip(&f.result, 40)
        )
    };
    let offer = |mut r: lumeo_core::Refusal, list: &[(usize, usize)]| {
        for c in list.iter().take(10) {
            let mut fixed = op.clone();
            fixed[key] = json!(field_id(&stories[c.0], c.1));
            r = r.with_option(FixOption::ops(describe(c), vec![fixed]));
        }
        r.with_option(list_option())
    };
    let mut occurrence = None;
    let hits: Vec<(usize, usize)> = match &op[key] {
        Value::String(s) => {
            let s = s.trim();
            let (story, leaf) = match s.rsplit_once('/') {
                Some((story, leaf)) => (story, leaf),
                None => ("body", s),
            };
            let n = leaf
                .strip_prefix(['f', 'F'])
                .and_then(|n| n.parse::<usize>().ok())
                .filter(|n| *n >= 1)
                .ok_or_else(|| {
                    invalid(format!(
                        "\"{key}\" names a field by its id from read fields (\"f3\", \"footer1/f1\") or as {{\"paragraph\": \"p14\", \"kind\": \"REF\"}}; got \"{s}\""
                    ))
                    .at(key.to_string())
                    .with_option(list_option())
                })?;
            all.iter()
                .copied()
                .filter(|&(si, fi)| stories[si].story.name.eq_ignore_ascii_case(story) && fi + 1 == n)
                .collect()
        }
        Value::Object(m) => {
            const KEYS: [&str; 6] = ["paragraph", "kind", "instruction", "result", "story", "occurrence"];
            if let Some(k) = m.keys().find(|k| !KEYS.contains(&k.as_str())) {
                return Err(invalid(format!(
                    "unknown field '{k}' in \"{key}\"; it takes {}",
                    KEYS.join(", ")
                ))
                .at(format!("{key}.{k}")));
            }
            let s = |k: &str| -> Result<Option<String>> {
                match m.get(k) {
                    None | Some(Value::Null) => Ok(None),
                    Some(Value::String(s)) if !s.is_empty() => Ok(Some(s.clone())),
                    Some(other) => Err(invalid(format!(
                        "{key}.{k} must be a non-empty string, got {other}"
                    ))
                    .at(format!("{key}.{k}"))),
                }
            };
            let (para, kind, instr, result, story) =
                (s("paragraph")?, s("kind")?, s("instruction")?, s("result")?, s("story")?);
            occurrence = match m.get("occurrence") {
                None | Some(Value::Null) => None,
                Some(n) => Some(n.as_u64().filter(|n| *n >= 1).ok_or_else(|| {
                    invalid(format!("{key}.occurrence counts from 1, got {n}"))
                        .at(format!("{key}.occurrence"))
                })? as usize),
            };
            let (para_story, para_index) = match &para {
                None => (None, None),
                Some(p) => match parse_address(p) {
                    Some(a) => match a.place {
                        Some(Place::Paras(from, to)) if from == to => (a.story, Some(from - 1)),
                        _ => {
                            return Err(invalid(format!(
                                "{key}.paragraph must be one paragraph such as p14, not \"{p}\""
                            ))
                            .at(format!("{key}.paragraph")))
                        }
                    },
                    None => {
                        return Err(invalid(format!(
                            "{key}.paragraph must be an address such as p14, not \"{p}\""
                        ))
                        .at(format!("{key}.paragraph")))
                    }
                },
            };
            let story = story.or(para_story).or(para.as_ref().map(|_| "body".to_string()));
            let has = |hay: &str, needle: &Option<String>| {
                needle
                    .as_ref()
                    .is_none_or(|n| hay.to_lowercase().contains(&n.to_lowercase()))
            };
            all.iter()
                .copied()
                .filter(|&(si, fi)| {
                    let (l, f) = (&stories[si], &stories[si].model.fields[fi]);
                    story
                        .as_ref()
                        .is_none_or(|s| l.story.name.eq_ignore_ascii_case(s))
                        && para_index.is_none_or(|p| f.para == p)
                        && kind.as_ref().is_none_or(|k| f.kind().eq_ignore_ascii_case(k))
                        && has(&f.instr, &instr)
                        && has(&f.result, &result)
                })
                .collect()
        }
        other => {
            return Err(invalid(format!(
                "\"{key}\" names a field by its id from read fields (\"f3\") or as {{\"paragraph\": \"p14\", \"kind\": \"REF\"}}; got {other}"
            ))
            .at(key.to_string())
            .with_option(list_option()))
        }
    };
    let one = match (hits.as_slice(), occurrence) {
        (list, Some(n)) => match list.get(n - 1) {
            Some(&h) => h,
            None => {
                return Err(offer(
                    refuse(
                        RefusalKind::TargetNotFound,
                        format!(
                            "occurrence {n} was asked for but {} field(s) match",
                            list.len()
                        ),
                    )
                    .at(key.to_string()),
                    list,
                ))
            }
        },
        ([one], None) => *one,
        ([], None) => {
            return Err(offer(
                refuse(
                    RefusalKind::TargetNotFound,
                    format!(
                        "no field matches \"{key}\"; the document has {} field(s)",
                        all.len()
                    ),
                )
                .at(key.to_string()),
                &all,
            ))
        }
        (many, None) => {
            return Err(offer(
                refuse(
                    RefusalKind::AmbiguousTarget,
                    format!(
                        "{} fields match \"{key}\"; name the one you mean by its id",
                        many.len()
                    ),
                )
                .at(key.to_string()),
                many,
            ))
        }
    };
    Ok((stories, one.0, one.1))
}

// ---------------------------------------------------------------- set_field_result

pub(super) fn set_field_result(engine: &mut DocxEngine, op: &Value, ctx: &mut OpCtx) -> Result<()> {
    let new = text_field(op, "result")?
        .ok_or_else(|| {
            invalid("\"result\" must be a string (\"\" clears the stored result)").at("result")
        })?
        .to_string();
    let (stories, si, fi) = pick_field(engine, op, "field")?;
    let loaded = &stories[si];
    let field = &loaded.model.fields[fi];
    let (id, at) = (field_id(loaded, fi), loaded.address(field.para));
    let pm = &loaded.model.paras[field.para];
    let proj = pm.project(View::Current);
    let multi = || {
        unsupported(format!(
            "the {} field {id} at {at} runs over several paragraphs (as a table of contents does); its result is built by Word and is not rewritten here. update_fields_on_open asks Word to rebuild it",
            field.kind()
        ))
        .at("field")
        .with_option(FixOption::ops(
            "Ask Word to update every field when the document is opened",
            vec![json!({"op": "update_fields_on_open"})],
        ))
    };
    // the marks of a complex field inside its paragraph
    let mut sep: Option<usize> = None;
    let mut end: Option<usize> = None;
    if let Some(begin) = field.begin {
        let Some(b) = pm.items.iter().position(|it| it.node == begin) else {
            return Err(multi());
        };
        let mut depth = 0usize;
        for (j, it) in pm.items.iter().enumerate().skip(b + 1) {
            match it.kind {
                ItemKind::Mark(Mark::FieldBegin) => depth += 1,
                ItemKind::Mark(Mark::FieldSeparate) if depth == 0 => sep = Some(j),
                ItemKind::Mark(Mark::FieldEnd) if depth == 0 => {
                    end = Some(j);
                    break;
                }
                ItemKind::Mark(Mark::FieldEnd) => depth -= 1,
                _ => {}
            }
        }
        if end.is_none() {
            return Err(multi());
        }
    }
    // the text of the result in the paragraph's projection
    let mine: Vec<&crate::model::Span> = proj
        .spans
        .iter()
        .filter(|s| match (field.begin, sep, end) {
            (Some(_), Some(a), Some(b)) => s.item > a && s.item < b,
            (Some(_), _, _) => false,
            _ => pm.items[s.item].ctx.field == Some(fi as u32),
        })
        .collect();
    let old: String = mine.iter().map(|s| &proj.text[s.start..s.end]).collect();
    if old == new {
        return Err(invalid(format!("the stored result of {id} already reads that")).at("result"));
    }
    let part = loaded.story.part.clone();
    let doc = engine.doc_mut(&part)?;
    match (mine.first(), mine.last()) {
        (Some(first), Some(last)) => {
            let done = replace_range(
                doc,
                &loaded.model,
                field.para,
                first.start,
                last.end,
                &new,
                None,
            )
            .map_err(|mut r| {
                r.why = format!("{id} at {at}: {}", r.why);
                r.at("field")
            })?;
            if let Some(w) = done.in_insertion {
                ctx.warn(format!("{id} at {at}: {w}"));
            }
        }
        _ => {
            // no stored result yet
            match (field.simple, sep, end) {
                (Some(simple), _, _) => {
                    let run = new_run(doc, simple, None, &new);
                    doc.append(simple, run);
                }
                (None, Some(s), _) => {
                    let sep_run = doc.parent(pm.items[s].node).expect("attached");
                    let run = new_run(doc, sep_run, Some(sep_run), &new);
                    doc.insert_after(sep_run, run);
                }
                (None, None, Some(e)) => {
                    let end_run = doc.parent(pm.items[e].node).expect("attached");
                    let sep_run = new_run(doc, end_run, Some(end_run), "");
                    let c = child(doc, sep_run, "fldChar");
                    doc.set_attr(c, W, "fldCharType", "w", "separate");
                    let run = new_run(doc, end_run, Some(end_run), &new);
                    doc.insert_before(end_run, sep_run);
                    doc.insert_before(end_run, run);
                }
                _ => return Err(multi()),
            }
        }
    }
    ctx.requested(at, "field_result", Some(json!(old)), Some(json!(new)));
    if !field.result_is_user_text() {
        ctx.warn(format!(
            "{id}: this is the stored result of a {} field; Word replaces it with the computed value when the field is updated",
            field.kind()
        ));
    }
    Ok(())
}

// ---------------------------------------------------------------- update_fields_on_open

pub(super) fn update_fields_on_open(
    engine: &mut DocxEngine,
    op: &Value,
    ctx: &mut OpCtx,
) -> Result<()> {
    let enabled = flag(op, "enabled")?.unwrap_or(true);
    let Some(part) = engine.main_related("settings") else {
        return Err(unsupported(
            "the document has no settings part (word/settings.xml), where the update-on-open flag is stored",
        ));
    };
    let doc = engine.doc(&part)?;
    let node = doc.child(doc.root(), W, "updateFields");
    let was = node.is_some_and(|n| {
        !matches!(
            doc.attr(n, W, "val").as_deref(),
            Some("0" | "false" | "off")
        )
    });
    drop(doc);
    if was == enabled {
        return Err(invalid(format!(
            "updating fields on open is already {}",
            if enabled { "on" } else { "off" }
        ))
        .at("enabled"));
    }
    let doc = engine.doc_mut(&part)?;
    match (node, enabled) {
        (Some(n), true) => doc.set_attr(n, W, "val", "w", "true"),
        (Some(n), false) => doc.detach(n),
        (None, _) => {
            let root = doc.root();
            let n = el(doc, root, "updateFields");
            doc.set_attr(n, W, "val", "w", "true");
            settings_put(doc, n);
        }
    }
    ctx.requested(
        "settings/updateFields",
        "update_fields_on_open",
        Some(json!(was)),
        Some(json!(enabled)),
    );
    if enabled {
        // what the update will do to references that lead nowhere
        let stories = engine.load(None)?;
        let marks = bookmark_facts(&stories);
        let broken: Vec<String> = stories
            .iter()
            .flat_map(|l| {
                l.model.fields.iter().enumerate().filter_map(|(i, f)| {
                    let target = field_target(f)?;
                    find_bookmark(&marks, &target).is_none().then(|| {
                        format!(
                            "{} at {} ({}, now showing '{}')",
                            field_id(l, i),
                            l.address(f.para),
                            f.instr.trim(),
                            clip(&f.result, 40)
                        )
                    })
                })
            })
            .collect();
        if !broken.is_empty() {
            ctx.warn(format!(
                "{} field(s) point at a bookmark that does not exist: {}. When Word updates the fields it shows an error there in place of the stored text",
                broken.len(),
                broken
                    .iter()
                    .take(5)
                    .cloned()
                    .collect::<Vec<_>>()
                    .join("; ")
            ));
        }
    }
    Ok(())
}
