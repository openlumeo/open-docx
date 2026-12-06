//! `insert_paragraph` and `delete_paragraph`.

use super::{EditKind, OpCtx, OpSpec};
use crate::anchor::{clip, Anchor, Loaded};
use crate::edit::{dominant_run, new_run, wrap_deleted, IdAlloc};
use crate::model::{heading_level, para_mark_revision, para_style, ItemKind, Mark, View};
use crate::names::W;
use crate::track::{author_of, new_revision, Track};
use crate::{invalid, unsupported, DocxEngine};
use lumeo_core::xmltree::{NodeId, XmlDoc};
use lumeo_core::{FixOption, Result};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};

pub(super) const OPS: &[OpSpec] = &[
    OpSpec {
        name: "insert_paragraph",
        required: &[],
        optional: &["before", "after", "text", "runs", "style", "like", "track"],
        kind: EditKind::Content,
        run: insert_paragraph,
        example: r#"{"op":"insert_paragraph","after":{"text":"Bring a library card","in":"Borrowing"},"text":"Members may borrow six books at a time."}"#,
        note: "Give exactly one of before / after (an anchor or address naming one paragraph) and one of text / runs (runs: [{\"text\": \"Label: \", \"bold\": true}, {\"text\": \"body\"}] with bold, italic, underline). Formatting: by default the new paragraph copies the paragraph formatting of the anchor paragraph and the run formatting that covers most of its text (so a bold label at its start is not copied); after a heading it takes the heading style's following style instead. \"like\": another paragraph to copy both from; \"style\": a paragraph style by name or id. TAB and line break in text become w:tab and w:br. \"track\" records the paragraph as a tracked insertion. Paragraph ids after the new paragraph shift by one.",
    },
    OpSpec {
        name: "delete_paragraph",
        required: &[],
        optional: &["target", "from", "to", "inclusive", "track"],
        kind: EditKind::Content,
        run: delete_paragraph,
        example: r#"{"op":"delete_paragraph","from":{"text":"Winter timetable"},"to":{"text":"Summer timetable"},"inclusive":false,"track":{"author":"Rowan Hale","date":"2031-03-02T09:00:00Z"}}"#,
        note: "Either target (one paragraph) or from + to + inclusive (a range in one story; inclusive false keeps both end paragraphs and deletes what lies between them). Untracked, the paragraphs are removed; a section break they carry moves to the paragraph before, and bookmarks that start or end in them move to the neighbouring paragraph. With \"track\" every run is marked deleted and so is each paragraph mark, so accepting removes the paragraphs and rejecting restores them exactly. Refused: a range containing a table, and (untracked) a paragraph that anchors a comment or holds a note reference.",
    },
];

// ---------------------------------------------------------------- shared helpers

/// `w:pPr` of a paragraph, created as its first child when missing.
pub(crate) fn ensure_ppr(doc: &mut XmlDoc, p: NodeId) -> NodeId {
    if let Some(ppr) = doc.child(p, W, "pPr") {
        return ppr;
    }
    let ppr = doc.new_element(p, W, "pPr", "w");
    doc.insert(p, 0, ppr);
    ppr
}

/// Record a tracked insertion or deletion of the paragraph mark:
/// `w:pPr/w:rPr/w:ins|w:del`.
pub(crate) fn mark_paragraph(doc: &mut XmlDoc, p: NodeId, local: &str, id: u64, track: &Track) {
    let ppr = ensure_ppr(doc, p);
    let rpr = match doc.child(ppr, W, "rPr") {
        Some(r) => r,
        None => {
            let r = doc.new_element(ppr, W, "rPr", "w");
            // w:rPr precedes w:sectPr and w:pPrChange
            let before = doc
                .elements(ppr)
                .find(|&c| doc.is(c, W, "sectPr") || doc.is(c, W, "pPrChange"));
            match before {
                Some(b) => doc.insert_before(b, r),
                None => doc.append(ppr, r),
            }
            r
        }
    };
    let mark = new_revision(doc, rpr, local, id, track);
    // the revision marks come first in w:rPr: ins, del, moveFrom, moveTo
    let at = doc
        .elements(rpr)
        .take_while(|&c| doc.is(c, W, "ins") || (local != "ins" && doc.is(c, W, "del")))
        .count();
    let index = doc
        .elements(rpr)
        .nth(at)
        .and_then(|n| doc.index_in_parent(n))
        .unwrap_or(doc.children(rpr).len());
    doc.insert(rpr, index, mark);
}

/// Copy a subtree from another part's tree. Refused when the two parts bind
/// a prefix differently (the copy would change meaning).
fn import_node(dst: &mut XmlDoc, context: NodeId, src: &XmlDoc, node: NodeId) -> Result<NodeId> {
    let Some(e) = src.try_el(node) else {
        return Err(unsupported("only elements can be copied between parts"));
    };
    if !e.prefix().is_empty() && dst.prefix_for(context, e.ns).as_deref() != Some(e.prefix()) {
        return Err(unsupported(format!(
            "cannot copy <{}> between parts: the prefix '{}' means something else in the target part",
            e.name,
            e.prefix()
        )));
    }
    let copy = dst.new_element_q(&e.name, e.ns);
    for a in &e.attrs {
        dst.set_attr_q(copy, &a.name, a.ns, &a.value());
    }
    let kids: Vec<NodeId> = src.children(node).to_vec();
    let only_text = kids.iter().all(|&k| !src.is_element(k));
    if only_text {
        let t = src.own_text(node);
        if !t.is_empty() {
            dst.set_text(copy, &t);
        }
    } else {
        for k in kids {
            if src.is_element(k) {
                let c = import_node(dst, context, src, k)?;
                dst.append(copy, c);
            }
        }
    }
    Ok(copy)
}

const RPR_ORDER: &[&str] = &[
    "rStyle",
    "rFonts",
    "b",
    "bCs",
    "i",
    "iCs",
    "caps",
    "smallCaps",
    "strike",
    "dstrike",
    "outline",
    "shadow",
    "emboss",
    "imprint",
    "noProof",
    "snapToGrid",
    "vanish",
    "webHidden",
    "color",
    "spacing",
    "w",
    "kern",
    "position",
    "sz",
    "szCs",
    "highlight",
    "u",
    "effect",
    "bdr",
    "shd",
    "fitText",
    "vertAlign",
    "rtl",
    "cs",
    "em",
    "lang",
    "eastAsianLayout",
    "specVanish",
    "oMath",
];

/// Switch a run property on or off in a run, keeping `w:rPr` in schema order.
pub(crate) fn set_run_toggle(
    doc: &mut XmlDoc,
    run: NodeId,
    local: &str,
    on: bool,
    val: Option<&str>,
) {
    let rpr = match doc.child(run, W, "rPr") {
        Some(r) => r,
        None if !on => return,
        None => {
            let r = doc.new_element(run, W, "rPr", "w");
            doc.insert(run, 0, r);
            r
        }
    };
    if let Some(old) = doc.child(rpr, W, local) {
        doc.detach(old);
    }
    if on {
        let rank = |l: &str| RPR_ORDER.iter().position(|x| *x == l).unwrap_or(usize::MAX);
        let n = doc.new_element(rpr, W, local, "w");
        if let Some(v) = val {
            doc.set_attr(n, W, "val", "w", v);
        }
        let later = doc
            .elements(rpr)
            .find(|&c| doc.ns(c) == W && rank(doc.local(c)) > rank(local));
        match later {
            Some(l) => doc.insert_before(l, n),
            None => doc.append(rpr, n),
        }
    } else if doc.elements(rpr).next().is_none() {
        doc.detach(rpr);
    }
}

struct RunSpec {
    text: String,
    bold: Option<bool>,
    italic: Option<bool>,
    underline: Option<bool>,
}

fn parse_content(op: &Value) -> Result<Vec<RunSpec>> {
    let plain = |text: &str| RunSpec {
        text: text.to_string(),
        bold: None,
        italic: None,
        underline: None,
    };
    match (op.get("text"), op.get("runs")) {
        (Some(Value::String(t)), None) => Ok(vec![plain(t)]),
        (None, Some(Value::Array(items))) if !items.is_empty() => items
            .iter()
            .enumerate()
            .map(|(i, r)| {
                let at = format!("runs[{i}]");
                if let Some(s) = r.as_str() {
                    return Ok(plain(s));
                }
                let m = r.as_object().ok_or_else(|| {
                    invalid(format!("{at} must be {{\"text\": \"...\", \"bold\"?: true, \"italic\"?: true, \"underline\"?: true}}")).at(at.clone())
                })?;
                if let Some(k) = m.keys().find(|k| !matches!(k.as_str(), "text" | "bold" | "italic" | "underline")) {
                    return Err(invalid(format!("unknown field '{k}' in {at}; a run takes text, bold, italic, underline")).at(format!("{at}.{k}")));
                }
                let flag = |k: &str| -> Result<Option<bool>> {
                    match m.get(k) {
                        None | Some(Value::Null) => Ok(None),
                        Some(Value::Bool(b)) => Ok(Some(*b)),
                        Some(other) => Err(invalid(format!("{at}.{k} must be true or false, got {other}")).at(format!("{at}.{k}"))),
                    }
                };
                Ok(RunSpec {
                    text: m
                        .get("text")
                        .and_then(Value::as_str)
                        .ok_or_else(|| invalid(format!("{at} needs \"text\"")).at(at.clone()))?
                        .to_string(),
                    bold: flag("bold")?,
                    italic: flag("italic")?,
                    underline: flag("underline")?,
                })
            })
            .collect(),
        (Some(_), Some(_)) => Err(invalid("give \"text\" or \"runs\", not both").at("runs")),
        (Some(other), None) => Err(invalid(format!("\"text\" must be a string, got {other}")).at("text")),
        _ => Err(invalid(
            "insert_paragraph needs \"text\": \"...\" or \"runs\": [{\"text\": \"...\", \"bold\": true}, ...]",
        )
        .at("text")),
    }
}

/// Remove from a copied `w:pPr` what belongs to the paragraph it came from.
fn clean_ppr(doc: &mut XmlDoc, ppr: NodeId) -> Option<NodeId> {
    for c in doc.elements(ppr).collect::<Vec<_>>() {
        if doc.is(c, W, "sectPr") || doc.is(c, W, "pPrChange") {
            doc.detach(c);
        } else if doc.is(c, W, "rPr") {
            for m in doc.elements(c).collect::<Vec<_>>() {
                if doc.ns(m) == W
                    && matches!(
                        doc.local(m),
                        "ins" | "del" | "moveFrom" | "moveTo" | "rPrChange"
                    )
                {
                    doc.detach(m);
                }
            }
            if doc.elements(c).next().is_none() {
                doc.detach(c);
            }
        }
    }
    doc.elements(ppr).next().is_some().then_some(ppr)
}

fn set_pstyle(doc: &mut XmlDoc, ppr: NodeId, style_id: Option<&str>) {
    if let Some(old) = doc.child(ppr, W, "pStyle") {
        doc.detach(old);
    }
    if let Some(id) = style_id {
        let s = doc.new_element(ppr, W, "pStyle", "w");
        doc.set_attr(s, W, "val", "w", id);
        doc.insert(ppr, 0, s);
    }
}

fn insert_paragraph(engine: &mut DocxEngine, op: &Value, ctx: &mut OpCtx) -> Result<()> {
    let given = |k: &str| op.get(k).is_some_and(|v| !v.is_null());
    let (field, after) = match (given("before"), given("after")) {
        (true, false) => ("before", false),
        (false, true) => ("after", true),
        _ => {
            return Err(invalid(
                "insert_paragraph needs exactly one of \"before\" or \"after\": the paragraph to insert next to, as an anchor ({\"text\": \"...\"}) or an address (\"p12\")",
            )
            .at("after"))
        }
    };
    let content = parse_content(op)?;
    let track = Track::parse(op)?;
    let anchor = Anchor::parse(&op[field], field)?;
    let (loaded, pi) = engine.resolve_paragraph(&anchor, op, field)?;
    let styles = engine.styles()?;
    let default_style = styles
        .by_id
        .values()
        .find(|s| s.is_default && s.kind == "paragraph")
        .map(|s| s.id.clone());

    // where the formatting comes from
    let style_id: Option<String> = match op.get("style") {
        None | Some(Value::Null) => None,
        Some(Value::String(name)) => match styles.find(name).filter(|s| s.kind == "paragraph") {
            Some(s) => Some(s.id.clone()),
            None => {
                let names: Vec<String> = styles
                    .by_id
                    .values()
                    .filter(|s| s.kind == "paragraph")
                    .map(|s| s.name.clone())
                    .take(40)
                    .collect();
                return Err(crate::refuse(
                    lumeo_core::RefusalKind::TargetNotFound,
                    format!(
                        "no paragraph style named '{name}'. Paragraph styles: {}",
                        names.join(", ")
                    ),
                )
                .at("style")
                .with_option(FixOption::call(
                    "List the styles",
                    json!({"tool": "read", "target": "styles"}),
                )));
            }
        },
        Some(other) => {
            return Err(
                invalid(format!("\"style\" must be a style name or id, got {other}")).at("style"),
            )
        }
    };
    let like: Option<(Loaded, usize)> = match op.get("like") {
        None | Some(Value::Null) => None,
        Some(v) => Some(engine.resolve_paragraph(&Anchor::parse(v, "like")?, op, "like")?),
    };
    let anchor_node = loaded.model.paras[pi].node;
    // after a heading, body text follows: the style's "next" style
    let heading_next: Option<Option<String>> = (like.is_none() && style_id.is_none())
        .then(|| heading_level(&loaded.doc, &styles, anchor_node))
        .flatten()
        .map(|_| {
            para_style(&loaded.doc, anchor_node)
                .and_then(|id| styles.by_id.get(&id).and_then(|s| s.next.clone()))
                .filter(|next| Some(next) != para_style(&loaded.doc, anchor_node).as_ref())
        });

    let part = loaded.story.part.clone();
    let mut ids = match &track {
        Some(_) => Some(IdAlloc::start(engine)?),
        None => None,
    };
    let doc = engine.doc_mut(&part)?;
    let p = doc.new_element(anchor_node, W, "p", "w");
    let mut base_run: Option<NodeId> = None;
    let mut ppr: Option<NodeId> = None;
    if let Some(next) = &heading_next {
        if let Some(id) = next
            .as_ref()
            .filter(|id| Some(*id) != default_style.as_ref())
        {
            let n = doc.new_element(p, W, "pPr", "w");
            set_pstyle(doc, n, Some(id));
            ppr = Some(n);
        }
    } else {
        let (src, src_p): (&Loaded, usize) = match &like {
            Some((l, i)) => (l, *i),
            None => (&loaded, pi),
        };
        let src_node = src.model.paras[src_p].node;
        let same_part = src.story.part == part;
        if style_id.is_none() || like.is_some() {
            if let Some(src_ppr) = src.doc.child(src_node, W, "pPr") {
                let copy = if same_part {
                    doc.deep_clone(src_ppr)
                } else {
                    import_node(doc, anchor_node, &src.doc, src_ppr)?
                };
                ppr = clean_ppr(doc, copy);
            }
            if let Some(run) = dominant_run(&src.model.paras[src_p]) {
                base_run = Some(if same_part {
                    run
                } else {
                    let shell = doc.new_element(anchor_node, W, "r", "w");
                    if let Some(rpr) = src.doc.child(run, W, "rPr") {
                        let c = import_node(doc, anchor_node, &src.doc, rpr)?;
                        doc.append(shell, c);
                    }
                    shell
                });
            }
        }
    }
    if let Some(id) = &style_id {
        let n = match ppr {
            Some(n) => n,
            None => doc.new_element(p, W, "pPr", "w"),
        };
        let keep = Some(id) != default_style.as_ref();
        set_pstyle(doc, n, keep.then_some(id.as_str()));
        ppr = doc.elements(n).next().is_some().then_some(n);
    }
    if let Some(n) = ppr {
        doc.append(p, n);
    }
    let mut runs = vec![];
    for spec in &content {
        if spec.text.is_empty() && content.len() > 1 {
            continue;
        }
        let run = new_run(doc, p, base_run, &spec.text);
        // a copied run keeps its formatting only: revision save ids are per edit
        for (local, on, val) in [
            ("b", spec.bold, None),
            ("i", spec.italic, None),
            ("u", spec.underline, Some("single")),
        ] {
            if let Some(on) = on {
                set_run_toggle(doc, run, local, on, val);
            }
        }
        if doc.elements(run).any(|c| !doc.is(c, W, "rPr")) {
            runs.push(run);
        }
    }
    for &r in &runs {
        doc.append(p, r);
    }
    let mut revisions = vec![];
    if let (Some(t), Some(ids)) = (&track, ids.as_mut()) {
        let mark_id = ids.take();
        revisions.push(mark_id);
        mark_paragraph(doc, p, "ins", mark_id, t);
        if let (Some(&first), Some(&last)) = (runs.first(), runs.last()) {
            let id = ids.take();
            revisions.push(id);
            let ins = new_revision(doc, p, "ins", id, t);
            doc.wrap(first, last, ins);
        }
    }
    if after {
        doc.insert_after(anchor_node, p);
    } else {
        doc.insert_before(anchor_node, p);
    }
    if let Some(i) = ids {
        i.finish(engine);
    }
    let new_index = if after { pi + 1 } else { pi };
    let total = loaded.model.paras.len();
    let text: String = content.iter().map(|c| c.text.as_str()).collect();
    let story = &loaded.story.name;
    ctx.requested(
        format!("{story}/p{}", new_index + 1),
        if track.is_some() {
            "tracked_paragraph"
        } else {
            "paragraph"
        },
        None,
        Some(if track.is_some() {
            json!({"text": text, "revisions": revisions})
        } else {
            json!(text)
        }),
    );
    if new_index < total {
        ctx.shifted(
            format!("{story}/p{}-p{}", new_index + 2, total + 1),
            "paragraph_ids",
            Some(json!(format!("p{}-p{}", new_index + 1, total))),
            Some(json!(format!("p{}-p{}", new_index + 2, total + 1))),
        );
    }
    Ok(())
}

// ---------------------------------------------------------------- delete

fn bool_field(op: &Value, k: &str) -> Result<Option<bool>> {
    match op.get(k) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Bool(b)) => Ok(Some(*b)),
        Some(other) => {
            Err(invalid(format!("\"{k}\" must be true or false, got {other}")).at(k.to_string()))
        }
    }
}

/// The table cell (or nothing) a paragraph sits in.
fn cell_of(doc: &XmlDoc, p: NodeId) -> Option<NodeId> {
    doc.ancestor(p, W, "tc")
}

fn delete_paragraph(engine: &mut DocxEngine, op: &Value, ctx: &mut OpCtx) -> Result<()> {
    let given = |k: &str| op.get(k).is_some_and(|v| !v.is_null());
    let track = Track::parse(op)?;
    let (loaded, set): (Loaded, Vec<usize>) = match (given("target"), given("from"), given("to")) {
        (true, false, false) => {
            if given("inclusive") {
                return Err(invalid("\"inclusive\" goes with from + to; a target is one paragraph").at("inclusive"));
            }
            let a = Anchor::parse(&op["target"], "target")?;
            let (l, p) = engine.resolve_paragraph(&a, op, "target")?;
            (l, vec![p])
        }
        (false, true, true) => {
            let (l1, a) = engine.resolve_paragraph(&Anchor::parse(&op["from"], "from")?, op, "from")?;
            let (l2, b) = engine.resolve_paragraph(&Anchor::parse(&op["to"], "to")?, op, "to")?;
            if l1.story.name != l2.story.name {
                return Err(invalid(format!(
                    "\"from\" is in {} and \"to\" is in {}; a range lies in one story",
                    l1.story.name, l2.story.name
                ))
                .at("to"));
            }
            if b < a {
                return Err(invalid(format!(
                    "\"to\" ({}) comes before \"from\" ({})",
                    l1.address(b),
                    l1.address(a)
                ))
                .at("to"));
            }
            let Some(inclusive) = bool_field(op, "inclusive")? else {
                let with = |v: bool| {
                    let mut o = op.clone();
                    o["inclusive"] = json!(v);
                    o
                };
                return Err(invalid(format!(
                    "say whether the range includes its end paragraphs: \"inclusive\": true deletes {} to {}; false keeps both and deletes the {} paragraph(s) between them",
                    l1.address(a),
                    l1.address(b),
                    (b - a).saturating_sub(1)
                ))
                .at("inclusive")
                .with_option(FixOption::ops("Delete only what lies between the two paragraphs", vec![with(false)]))
                .with_option(FixOption::ops("Delete the two paragraphs and everything between them", vec![with(true)])));
            };
            let set: Vec<usize> = if inclusive { (a..=b).collect() } else { (a + 1..b).collect() };
            if set.is_empty() {
                return Err(invalid(format!(
                    "there is no paragraph between {} and {}",
                    l1.address(a),
                    l1.address(b)
                ))
                .at("inclusive"));
            }
            (l1, set)
        }
        _ => {
            return Err(invalid(
                "delete_paragraph needs \"target\" (one paragraph) or \"from\" and \"to\" with \"inclusive\" (a range)",
            )
            .at("target"))
        }
    };
    let story = loaded.story.name.clone();
    let src = &*loaded.doc;
    let nodes: Vec<NodeId> = set.iter().map(|&i| loaded.model.paras[i].node).collect();
    // one container: no paragraph of the range may sit in a table the others are not in
    let home = cell_of(src, nodes[0]);
    if let Some(&odd) = set
        .iter()
        .find(|&&i| cell_of(src, loaded.model.paras[i].node) != home)
    {
        return Err(unsupported(format!(
            "the range {} to {} contains a table (or starts and ends in different table cells): {} is in a table cell. delete_paragraph removes paragraphs only; narrow the range to the paragraphs outside the table",
            loaded.address(set[0]),
            loaded.address(*set.last().expect("non-empty")),
            loaded.address(odd)
        ))
        .at(if given("target") { "target" } else { "from" }));
    }
    // a field that runs over several paragraphs goes whole or stays whole
    let (first, last) = (set[0], *set.last().expect("non-empty"));
    let (open_before, open_after) = (
        loaded.model.open_fields_at(first),
        loaded.model.open_fields_at(last + 1),
    );
    if open_before != open_after {
        let f = open_before
            .iter()
            .chain(&open_after)
            .find(|f| !(open_before.contains(f) && open_after.contains(f)))
            .copied()
            .expect("the two sets differ");
        let start = loaded.model.fields[f as usize].para;
        let end = (start + 1..=loaded.model.paras.len())
            .find(|&q| !loaded.model.open_fields_at(q).contains(&f))
            .map_or(start, |q| q - 1);
        let mut whole = json!({"op": "delete_paragraph", "from": loaded.address(start.min(first)), "to": loaded.address(end.max(last)), "inclusive": true});
        if let Some(t) = op.get("track") {
            whole["track"] = t.clone();
        }
        return Err(unsupported(format!(
            "{} holds part of a {} field that runs from {} to {}; deleting only some of its paragraphs would leave the field broken. Delete all of its paragraphs, or change the text with replace_text",
            loaded.address(if open_before.contains(&f) { first } else { last }),
            loaded.model.fields[f as usize].kind(),
            loaded.address(start),
            loaded.address(end)
        ))
        .at(if given("target") { "target" } else { "from" })
        .with_option(FixOption::ops("Delete the paragraphs of the whole field", vec![whole])));
    }
    for &i in &set {
        let pm = &loaded.model.paras[i];
        if pm
            .items
            .iter()
            .any(|it| it.kind == ItemKind::Mark(Mark::NoteMark))
        {
            return Err(unsupported(format!(
                "{} holds the number of the note or the mark of the comment it belongs to and cannot be deleted on its own",
                loaded.address(i)
            )));
        }
    }
    let part = loaded.story.part.clone();
    match &track {
        Some(t) => {
            // same-author insertions are edited in place by Word, not layered
            for &i in &set {
                for it in &loaded.model.paras[i].items {
                    if let Some(ins) = it.ctx.ins.filter(|_| it.ctx.del.is_none()) {
                        if author_of(src, ins) == t.author && !t.separate {
                            return Err(unsupported(format!(
                                "{} holds a pending insertion by {} (the author of this tracked deletion); Word removes its own pending insertion instead of recording a deletion of it. Delete without \"track\", reject that insertion first, or add \"separate_revision\": true to \"track\" to record the deletion as a revision of its own",
                                loaded.address(i),
                                t.author
                            )));
                        }
                    }
                }
            }
            let siblings_after = |doc: &XmlDoc, p: NodeId| -> bool {
                // is there another paragraph after `p` in its container?
                let mut cur = p;
                loop {
                    let Some(parent) = doc.parent(cur) else {
                        return false;
                    };
                    let kids = doc.children(parent);
                    let at = kids.iter().position(|&k| k == cur).unwrap_or(0);
                    if kids[at + 1..]
                        .iter()
                        .any(|&k| doc.is(k, W, "p") || doc.is(k, W, "tbl") || doc.is(k, W, "sdt"))
                    {
                        return true;
                    }
                    if !(doc.ns(parent) == W
                        && matches!(
                            doc.local(parent),
                            "sdtContent" | "sdt" | "ins" | "del" | "customXml"
                        ))
                    {
                        return false;
                    }
                    cur = parent;
                }
            };
            let mut ids = IdAlloc::start(engine)?;
            let doc = engine.doc_mut(&part)?;
            for &i in &set {
                let pm = &loaded.model.paras[i];
                let mut runs: Vec<NodeId> = vec![];
                for it in &pm.items {
                    if let Some(run) = it.run.filter(|_| !it.is_deleted()) {
                        if !runs.contains(&run) {
                            runs.push(run);
                        }
                    }
                }
                let mut revisions = vec![];
                wrap_deleted(doc, &runs, t, &mut ids, &mut revisions);
                let already = matches!(para_mark_revision(doc, pm.node), Some(("del", _)));
                if siblings_after(doc, pm.node) {
                    if !already {
                        let id = ids.take();
                        revisions.push(id);
                        mark_paragraph(doc, pm.node, "del", id, t);
                    }
                } else {
                    ctx.warn(format!(
                        "{}: it is the last paragraph of its container, whose final paragraph mark cannot be deleted; its text is marked deleted and the empty paragraph stays",
                        loaded.address(i)
                    ));
                }
                ctx.requested(
                    loaded.address(i),
                    "tracked_paragraph_deletion",
                    Some(json!(clip(&pm.text(View::Current), 200))),
                    Some(json!({"revisions": revisions})),
                );
            }
            ids.finish(engine);
        }
        None => {
            // what the paragraphs anchor
            for &i in &set {
                for it in &loaded.model.paras[i].items {
                    let what = match it.kind {
                        ItemKind::Mark(
                            Mark::CommentRef | Mark::CommentStart | Mark::CommentEnd,
                        ) => "anchors a comment",
                        ItemKind::Mark(Mark::FootnoteRef) => "holds a footnote reference",
                        ItemKind::Mark(Mark::EndnoteRef) => "holds an endnote reference",
                        _ => continue,
                    };
                    if it.is_deleted() {
                        continue;
                    }
                    let mut r = unsupported(format!(
                        "{} {what}; removing the paragraph would leave the comment or note without its place in the text. Remove that first, or use \"track\" to record the deletion as a revision (the comment or note then stays until the revision is accepted)",
                        loaded.address(i)
                    ));
                    r.options
                        .extend(super::review::removal_fix(engine, &loaded, &set, op));
                    return Err(r);
                }
            }
            let doc = engine.doc_mut(&part)?;
            let doomed_set: HashSet<NodeId> = nodes.iter().copied().collect();
            let doomed = |n: NodeId| doomed_set.contains(&n);
            // neighbours that survive, to take over what must not be lost:
            // (previous, next) surviving paragraph among each one's siblings,
            // found in one pass per container (the survivors do not move)
            let mut neighbours: HashMap<NodeId, (Option<NodeId>, Option<NodeId>)> = HashMap::new();
            let mut containers: Vec<NodeId> = nodes.iter().filter_map(|&n| doc.parent(n)).collect();
            containers.sort();
            containers.dedup();
            for parent in containers {
                let kids: Vec<NodeId> = doc.elements(parent).collect();
                let mut last: Option<NodeId> = None;
                for &k in &kids {
                    if doomed(k) {
                        neighbours.insert(k, (last, None));
                    } else if doc.is(k, W, "p") {
                        last = Some(k);
                    }
                }
                let mut next: Option<NodeId> = None;
                for &k in kids.iter().rev() {
                    if doomed(k) {
                        if let Some(e) = neighbours.get_mut(&k) {
                            e.1 = next;
                        }
                    } else if doc.is(k, W, "p") {
                        next = Some(k);
                    }
                }
            }
            let block_sibling = |p: NodeId, forward: bool| -> Option<NodeId> {
                neighbours
                    .get(&p)
                    .and_then(|&(prev, next)| if forward { next } else { prev })
            };
            // bookmark ends in the doomed paragraphs, to tell the pairs that
            // go with them from the halves that must move out
            let mut ends_inside: HashSet<(bool, Option<String>)> = HashSet::new();
            for &q in &nodes {
                for n in doc.descendants(q) {
                    if doc.is(n, W, "bookmarkStart") || doc.is(n, W, "bookmarkEnd") {
                        ends_inside.insert((doc.is(n, W, "bookmarkStart"), doc.attr(n, W, "id")));
                    }
                }
            }
            // a story needs a paragraph and a table cell must end with one:
            // the last paragraph of the range in such a container is emptied
            let mut keep: Vec<NodeId> = vec![];
            let mut parents: Vec<NodeId> = nodes.iter().filter_map(|&n| doc.parent(n)).collect();
            parents.dedup();
            for parent in parents {
                let block = |k: NodeId| doc.is(k, W, "p") || doc.is(k, W, "tbl");
                let remaining: Vec<NodeId> = doc
                    .elements(parent)
                    .filter(|&k| block(k) && !doomed(k))
                    .collect();
                let last_doomed = doc.elements(parent).rfind(|&k| doomed(k));
                let Some(last_doomed) = last_doomed else {
                    continue;
                };
                let needs = if doc.is(parent, W, "tc") {
                    match remaining.last() {
                        None => true,
                        Some(&l) => {
                            doc.is(l, W, "tbl")
                                && doc.index_in_parent(l) < doc.index_in_parent(last_doomed)
                                || !remaining.iter().any(|&k| doc.is(k, W, "p"))
                        }
                    }
                } else {
                    remaining.is_empty()
                };
                if needs {
                    keep.push(last_doomed);
                }
            }
            for (&i, &p) in set.iter().zip(&nodes) {
                let text = loaded.model.paras[i].text(View::Current);
                let prev = block_sibling(p, false);
                let next = block_sibling(p, true);
                // bookmarks with only one end in the deleted paragraphs move out
                let inside: Vec<NodeId> = doc
                    .descendants(p)
                    .into_iter()
                    .filter(|&n| doc.is(n, W, "bookmarkStart") || doc.is(n, W, "bookmarkEnd"))
                    .collect();
                for b in inside {
                    let id = doc.attr(b, W, "id");
                    let is_start = doc.is(b, W, "bookmarkStart");
                    let paired = ends_inside.contains(&(!is_start, id.clone()));
                    if paired {
                        if is_start {
                            ctx.side_effect(
                                loaded.address(i),
                                "bookmark",
                                Some(json!(doc.attr(b, W, "name").unwrap_or_default())),
                                None,
                            );
                        }
                        continue;
                    }
                    let (target, at_start) = match (is_start, next, prev) {
                        (true, Some(n), _) => (n, true),
                        (true, None, Some(pv)) => (pv, false),
                        (false, _, Some(pv)) => (pv, false),
                        (false, Some(n), None) => (n, true),
                        _ => continue,
                    };
                    doc.detach(b);
                    if at_start {
                        let after_ppr = doc
                            .child(target, W, "pPr")
                            .and_then(|x| doc.index_in_parent(x))
                            .map_or(0, |x| x + 1);
                        doc.insert(target, after_ppr, b);
                    } else {
                        doc.append(target, b);
                    }
                }
                // a section break the paragraph carries
                let sect = doc.path(p, W, &["pPr", "sectPr"]);
                let mut keep_empty = false;
                if let Some(sect) = sect {
                    match prev.filter(|&pv| doc.path(pv, W, &["pPr", "sectPr"]).is_none()) {
                        Some(pv) => {
                            doc.detach(sect);
                            let ppr = ensure_ppr(doc, pv);
                            let before = doc.child(ppr, W, "pPrChange");
                            match before {
                                Some(b) => doc.insert_before(b, sect),
                                None => doc.append(ppr, sect),
                            }
                            ctx.side_effect(
                                loaded.address(i),
                                "section_break",
                                None,
                                Some(json!("moved to the paragraph before, so the section keeps its page setup")),
                            );
                        }
                        None => keep_empty = true,
                    }
                }
                keep_empty = keep_empty || keep.contains(&p);
                if keep_empty {
                    for c in doc.children(p).to_vec() {
                        if !doc.is(c, W, "pPr") {
                            doc.detach(c);
                        }
                    }
                    ctx.side_effect(
                        loaded.address(i),
                        "paragraph",
                        None,
                        Some(json!(
                            "emptied, not removed: its container needs a paragraph here"
                        )),
                    );
                } else {
                    doc.detach(p);
                }
                ctx.requested(
                    loaded.address(i),
                    "paragraph",
                    Some(json!(clip(&text, 200))),
                    None,
                );
            }
            let (first, total) = (set[0], loaded.model.paras.len());
            let after = set.last().expect("non-empty") + 1;
            if after < total {
                ctx.shifted(
                    format!("{story}/p{}-p{}", first + 1, total - set.len()),
                    "paragraph_ids",
                    Some(json!(format!("p{}-p{}", after + 1, total))),
                    Some(json!(format!("p{}-p{}", first + 1, total - set.len()))),
                );
            }
        }
    }
    Ok(())
}
