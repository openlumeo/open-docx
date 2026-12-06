//! `fill_control` and `set_custom_xml`.
//!
//! A content control keeps what it shows (`w:sdtContent`) apart from what
//! it is (`w:sdtPr`: tag, title, type, choices, date format, binding, lock).
//! Filling writes the shown text the way the control's type wants it and the
//! matching stored state (`w:fullDate`, `w14:checked`, `w:lastValue`), and
//! leaves everything else of `w:sdtPr` as it is. A control bound to custom
//! XML shows that XML's value when Word opens the file, so a fill writes the
//! XML node too and then refreshes every control bound to the same node.

use super::images::{load_image, swap_media, NewImage};
use super::string;
use crate::anchor::clip;
use crate::edit::{append_text, new_run};
use crate::names::{W, W14};
use crate::ops::OpCtx;
use crate::read::structure::binding::{
    parse_prefixes, parse_xpath, select, set_value as set_store_value, value as store_value,
    Binding, Bound,
};
use crate::read::structure::controls::{
    all as all_controls, date_format, display_for_store, format_date, parse_date, place, Control,
    Date, Kind,
};
use crate::read::structure::images::picture_rid;
use crate::read::ReadCtx;
use crate::story::in_fallback;
use crate::{invalid, refuse, unsupported, DocxEngine};
use lumeo_core::xmltree::{NodeId, XmlDoc};
use lumeo_core::{FixOption, RefusalKind, Result};
use serde_json::{json, Value};
use std::collections::HashMap;

/// The nearest content-locked control at or around `node` (not looking past
/// `stop`).
pub(super) fn lock_around(doc: &XmlDoc, node: NodeId, stop: Option<NodeId>) -> Option<Control> {
    let mut cur = Some(node);
    while let Some(n) = cur {
        if Some(n) == stop {
            break;
        }
        if doc.is(n, W, "sdt") {
            let c = Control::of(doc, n);
            if c.content_locked() {
                return Some(c);
            }
        }
        cur = doc.parent(n);
    }
    None
}

/// `protected_content`, unless the op acknowledges the protection.
pub(super) fn refuse_locked(op: &Value, c: &Control) -> Result<()> {
    if op.get("acknowledge_protection") == Some(&Value::Bool(true)) {
        return Ok(());
    }
    let mut with_ack = op.clone();
    with_ack["acknowledge_protection"] = json!(true);
    Err(refuse(
        RefusalKind::ProtectedContent,
        format!(
            "{} is locked against editing its content (w:lock {}). To write the change anyway and leave the lock as it is, send the op with \"acknowledge_protection\": true",
            c.label(),
            c.lock.as_deref().unwrap_or_default()
        ),
    )
    .at("lock")
    .with_option(FixOption::ops(
        "Make the change anyway; the lock stays as it is",
        vec![with_ack],
    ))
    .with_option(FixOption::call(
        "See the controls and their locks",
        json!({"tool": "read", "target": "controls"}),
    )))
}

/// A control an op names, with where it lives.
struct Found {
    part: String,
    at: String,
    control: Control,
    doc: std::sync::Arc<XmlDoc>,
}

fn describe(c: &Control) -> String {
    let mut bits = vec![];
    if let Some(t) = &c.tag {
        bits.push(format!("tag '{t}'"));
    }
    if let Some(a) = &c.alias {
        bits.push(format!("title '{a}'"));
    }
    if let Some(i) = &c.id {
        bits.push(format!("id {i}"));
    }
    if bits.is_empty() {
        bits.push("no tag, title or id".to_string());
    }
    format!("{} ({})", bits.join(", "), c.kind.name())
}

fn find_control(engine: &DocxEngine, op: &Value) -> Result<Found> {
    let tag = string(op, "tag")?;
    let title = string(op, "title")?;
    // "id" is every op's retry key, so a control's id is named control_id
    let control_id = string(op, "control_id")?;
    if tag.is_none() && title.is_none() && control_id.is_none() {
        return Err(invalid(
            "name the control with \"tag\", \"title\" (the alias Word shows) or \"control_id\", as read controls lists them",
        )
        .at("tag")
        .with_option(FixOption::call(
            "List the controls",
            json!({"tool": "read", "target": "controls"}),
        )));
    }
    let ctx = ReadCtx::new(engine)?;
    let all = all_controls(&ctx);
    let fits = |c: &Control, fold: bool| {
        let same = |want: &Option<String>, got: &Option<String>| match (want, got) {
            (None, _) => true,
            (Some(w), Some(g)) if fold => w.trim().eq_ignore_ascii_case(g.trim()),
            (Some(w), Some(g)) => w == g,
            (Some(_), None) => false,
        };
        same(&tag, &c.tag) && same(&title, &c.alias) && same(&control_id, &c.id)
    };
    let exact: Vec<&(usize, Control)> = all.iter().filter(|(_, c)| fits(c, false)).collect();
    let named = [
        tag.as_ref().map(|t| format!("tag '{t}'")),
        title.as_ref().map(|t| format!("title '{t}'")),
        control_id.as_ref().map(|t| format!("id {t}")),
    ]
    .into_iter()
    .flatten()
    .collect::<Vec<_>>()
    .join(" and ");
    // an op that names exactly this control
    let pick = |c: &Control| -> Value {
        let mut fixed = op.clone();
        if let Some(o) = fixed.as_object_mut() {
            for k in ["tag", "title", "control_id"] {
                o.remove(k);
            }
            let unique = |f: &dyn Fn(&Control) -> Option<String>| {
                f(c).filter(|v| all.iter().filter(|(_, x)| f(x).as_ref() == Some(v)).count() == 1)
            };
            if let Some(t) = unique(&|x| x.tag.clone()) {
                o.insert("tag".into(), json!(t));
            } else if let Some(i) = unique(&|x| x.id.clone()) {
                o.insert("control_id".into(), json!(i));
            } else if let Some(a) = unique(&|x| x.alias.clone()) {
                o.insert("title".into(), json!(a));
            } else {
                for (k, v) in [("tag", &c.tag), ("title", &c.alias), ("control_id", &c.id)] {
                    if let Some(v) = v {
                        o.insert(k.into(), json!(v));
                    }
                }
            }
        }
        fixed
    };
    let (si, control) = match exact.as_slice() {
        [one] => (one.0, one.1.clone()),
        [] => {
            let near: Vec<&(usize, Control)> = all.iter().filter(|(_, c)| fits(c, true)).collect();
            let listed: Vec<String> = all.iter().take(30).map(|(_, c)| describe(c)).collect();
            let mut refusal = refuse(
                RefusalKind::TargetNotFound,
                if all.is_empty() {
                    "the document has no content controls".to_string()
                } else {
                    format!(
                        "no content control has {named}. Controls: {}{}",
                        listed.join("; "),
                        if all.len() > 30 { "; ..." } else { "" }
                    )
                },
            )
            .at("tag");
            for (_, c) in near.into_iter().take(6) {
                refusal = refusal.with_option(FixOption::ops(
                    format!("Use the control with {}", describe(c)),
                    vec![pick(c)],
                ));
            }
            return Err(refusal.with_option(FixOption::call(
                "List the controls",
                json!({"tool": "read", "target": "controls"}),
            )));
        }
        many => {
            let mut refusal = refuse(
                RefusalKind::AmbiguousTarget,
                format!(
                    "{} content controls have {named}: {}. Name one by a tag, title or control_id only it has",
                    many.len(),
                    many.iter()
                        .take(8)
                        .map(|(si, c)| format!("{} at {}", describe(c), place(&ctx, *si, c)))
                        .collect::<Vec<_>>()
                        .join("; ")
                ),
            )
            .at("tag");
            for (si, c) in many.iter().take(8) {
                refusal = refusal.with_option(FixOption::ops(
                    format!("The one at {}: {}", place(&ctx, *si, c), describe(c)),
                    vec![pick(c)],
                ));
            }
            return Err(refusal);
        }
    };
    let l = &ctx.stories[si];
    Ok(Found {
        part: l.story.part.clone(),
        at: place(&ctx, si, &control),
        doc: l.doc.clone(),
        control,
    })
}

// ---------------------------------------------------------------- writing a control

fn clear_placeholder(doc: &mut XmlDoc, c: &Control) {
    if let Some(flag) = c.pr.and_then(|p| doc.child(p, W, "showingPlcHdr")) {
        doc.detach(flag);
    }
}

fn set_checked(doc: &mut XmlDoc, c: &Control, on: bool) {
    let Some((boxed, _)) = c.checkbox(doc) else {
        return;
    };
    let ns = doc.ns(boxed);
    let v = if on { "1" } else { "0" };
    let existing = doc.elements(boxed).find(|&k| doc.local(k) == "checked");
    match existing {
        Some(k) => {
            let kns = doc.ns(k);
            doc.set_attr(k, kns, "val", "w14", v);
        }
        None => {
            let k = doc.new_element(boxed, ns, "checked", "w14");
            doc.set_attr(k, ns, "val", "w14", v);
            doc.insert(boxed, 0, k);
        }
    }
}

/// `w:lastValue`: the value of the choice that is shown. `None` (text typed
/// into a combo box, which is no choice) removes it.
fn set_last_value(doc: &mut XmlDoc, c: &Control, value: Option<&str>) {
    let list = c.pr.and_then(|p| {
        doc.child(p, W, "dropDownList")
            .or_else(|| doc.child(p, W, "comboBox"))
    });
    match (list, value) {
        (Some(l), Some(v)) => doc.set_attr(l, W, "lastValue", "w", v),
        (Some(l), None) => {
            doc.remove_attr(l, W, "lastValue");
        }
        _ => {}
    }
}

/// Why the content of a control cannot be replaced by plain text.
fn not_plain(doc: &XmlDoc, c: &Control, content: NodeId) -> Option<String> {
    for n in doc.descendants(content) {
        if in_fallback(doc, n) {
            continue;
        }
        let what = match (doc.ns(n) == W, doc.local(n)) {
            (true, "sdt") => {
                let inner = Control::of(doc, n);
                format!(
                    "holds another control ({}); fill that control instead",
                    describe(&inner)
                )
            }
            (true, "tbl") => {
                "holds a table; set its cells with set_cell or fill the controls inside it"
                    .to_string()
            }
            (true, "tr") => "wraps a table row, not text".to_string(),
            (true, "ins" | "del" | "moveFrom" | "moveTo") => {
                "holds pending tracked changes; accept or reject them first".to_string()
            }
            (true, "drawing" | "pict" | "object") => {
                "holds a picture or object, not only text".to_string()
            }
            (true, "fldChar" | "fldSimple" | "instrText") => {
                "holds a field; its result is computed, not typed".to_string()
            }
            (true, "hyperlink") => {
                "holds a hyperlink; change its words with replace_text".to_string()
            }
            (true, "footnoteReference" | "endnoteReference") => {
                "holds a note reference".to_string()
            }
            (true, "commentRangeStart" | "commentRangeEnd" | "commentReference") => {
                "anchors a comment; change its words with replace_text".to_string()
            }
            _ => continue,
        };
        return Some(format!("{} {what}", c.label()));
    }
    None
}

/// `w:rFonts` naming one font for every script.
fn set_fonts(doc: &mut XmlDoc, run: NodeId, font: &str) {
    let rpr = match doc.child(run, W, "rPr") {
        Some(r) => r,
        None => {
            let r = doc.new_element(run, W, "rPr", "w");
            doc.insert(run, 0, r);
            r
        }
    };
    let fonts = match doc.child(rpr, W, "rFonts") {
        Some(f) => f,
        None => {
            let f = doc.new_element(rpr, W, "rFonts", "w");
            // w:rFonts follows w:rStyle
            let at = doc
                .child(rpr, W, "rStyle")
                .and_then(|s| doc.index_in_parent(s))
                .map_or(0, |i| i + 1);
            doc.insert(rpr, at, f);
            f
        }
    };
    for attr in ["asciiTheme", "hAnsiTheme", "eastAsiaTheme", "cstheme"] {
        doc.remove_attr(fonts, W, attr);
    }
    for attr in ["ascii", "hAnsi", "eastAsia", "cs"] {
        doc.set_attr(fonts, W, attr, "w", font);
    }
}

/// Replace the runs directly in `holder` (a paragraph or an inline
/// `w:sdtContent`) by one run with `text`.
fn rewrite_runs(doc: &mut XmlDoc, c: &Control, holder: NodeId, text: &str, font: Option<&str>) {
    let old: Vec<NodeId> = doc
        .elements(holder)
        .filter(|&k| doc.is(k, W, "r") || doc.is(k, W, "proofErr"))
        .collect();
    let first_run = old.iter().copied().find(|&k| doc.is(k, W, "r"));
    // placeholder text has its own look (the PlaceholderText style): a value
    // takes the control's run properties instead, or none
    let run = if c.placeholder {
        let r = doc.new_element(holder, W, "r", "w");
        if let Some(rpr) = c.pr.and_then(|p| doc.child(p, W, "rPr")) {
            let copy = doc.deep_clone(rpr);
            doc.append(r, copy);
        }
        append_text(doc, r, text, None);
        r
    } else {
        new_run(doc, holder, first_run, text)
    };
    if let Some(f) = font {
        set_fonts(doc, run, f);
    }
    let keep = !text.is_empty() || font.is_some();
    match old.first() {
        Some(&at) if keep => doc.insert_before(at, run),
        None if keep => doc.append(holder, run),
        _ => {}
    }
    for o in old {
        doc.detach(o);
    }
}

/// Make a control show `text` (in `font`, for a checkbox glyph).
fn show_text(doc: &mut XmlDoc, c: &Control, text: &str, font: Option<&str>) -> Result<()> {
    let content = match c.content {
        Some(n) => n,
        None => {
            let n = doc.new_element(c.node, W, "sdtContent", "w");
            doc.append(c.node, n);
            n
        }
    };
    if let Some(why) = not_plain(doc, c, content) {
        return Err(unsupported(why).at("value"));
    }
    let kids: Vec<NodeId> = doc.elements(content).collect();
    let cell = kids.iter().copied().find(|&k| doc.is(k, W, "tc"));
    let holder = cell.unwrap_or(content);
    let paras: Vec<NodeId> = doc
        .elements(holder)
        .filter(|&k| doc.is(k, W, "p"))
        .collect();
    let block = cell.is_some() || !paras.is_empty();
    if !block {
        rewrite_runs(doc, c, content, text, font);
        return Ok(());
    }
    let first = match paras.first() {
        Some(&p) => p,
        None => {
            let p = doc.new_element(holder, W, "p", "w");
            doc.append(holder, p);
            p
        }
    };
    rewrite_runs(doc, c, first, text, font);
    for &extra in paras.iter().skip(1) {
        doc.detach(extra);
    }
    Ok(())
}

// ---------------------------------------------------------------- values

/// What a fill writes, worked out from the op's value and the control.
enum Plan {
    Text(String),
    Choice { display: String, value: String },
    Date { date: Date, display: String },
    Check(bool),
}

impl Plan {
    fn shown(&self, doc: &XmlDoc, c: &Control) -> String {
        match self {
            Plan::Text(t) => t.clone(),
            Plan::Choice { display, .. } | Plan::Date { display, .. } => display.clone(),
            Plan::Check(on) => c.glyph(doc, *on).0.to_string(),
        }
    }

    /// The value as the custom XML of a bound control stores it.
    fn stored(&self, doc: &XmlDoc, c: &Control) -> String {
        match self {
            Plan::Text(t) => t.clone(),
            Plan::Choice { value, .. } => value.clone(),
            Plan::Check(on) => on.to_string(),
            Plan::Date { date, display } => {
                let mapped = c
                    .date(doc)
                    .and_then(|d| doc.child(d, W, "storeMappedDataAs"))
                    .and_then(|n| doc.attr(n, W, "val"));
                match mapped.as_deref() {
                    Some("date") => date.date_only(),
                    Some("text") => display.clone(),
                    _ => date.full().trim_end_matches('Z').to_string(),
                }
            }
        }
    }
}

fn plan(
    doc: &XmlDoc,
    c: &Control,
    value: &Value,
    display: Option<&str>,
    op: &Value,
) -> Result<Plan> {
    let wants = |what: &str| {
        invalid(format!(
            "{} is a {} control; its value must be {what}, got {value}",
            c.label(),
            c.kind.name()
        ))
        .at("value")
    };
    if display.is_some() && c.kind != Kind::Date {
        return Err(invalid(format!(
            "\"display\" is the shown text of a date control; {} is a {} control and shows its value",
            c.label(),
            c.kind.name()
        ))
        .at("display"));
    }
    match c.kind {
        Kind::Text | Kind::RichText => {
            let text = value.as_str().ok_or_else(|| wants("a string"))?;
            let multi = c
                .pr
                .and_then(|p| doc.child(p, W, "text"))
                .and_then(|t| doc.attr(t, W, "multiLine"))
                .is_some_and(|v| matches!(v.as_str(), "1" | "true" | "on"));
            if c.kind == Kind::Text && !multi && text.contains('\n') {
                return Err(invalid(format!(
                    "{} is a single-line text control (no w:multiLine); the value holds a line break",
                    c.label()
                ))
                .at("value"));
            }
            Ok(Plan::Text(text.to_string()))
        }
        Kind::DropDown | Kind::ComboBox => {
            let text = match value {
                Value::String(s) => s.clone(),
                Value::Number(n) => n.to_string(),
                _ => return Err(wants("one of its choices (a string)")),
            };
            let items = c.items(doc);
            let hit = |f: &dyn Fn(&(String, String)) -> bool| -> Option<(String, String)> {
                let found: Vec<&(String, String)> = items.iter().filter(|i| f(i)).collect();
                (found.len() == 1).then(|| found[0].clone())
            };
            let fold = |s: &str| s.trim().to_lowercase();
            let choice = hit(&|i| i.0 == text)
                .or_else(|| hit(&|i| i.1 == text))
                .or_else(|| hit(&|i| fold(&i.0) == fold(&text)))
                .or_else(|| hit(&|i| fold(&i.1) == fold(&text)));
            match choice {
                Some((display, value)) => Ok(Plan::Choice { display, value }),
                // a combo box takes any text
                None if c.kind == Kind::ComboBox => Ok(Plan::Text(text)),
                None => {
                    let mut refusal = invalid(format!(
                        "'{}' is not one of the choices of {}: {}. A drop-down list takes only its own choices",
                        clip(&text, 60),
                        c.label(),
                        items
                            .iter()
                            .take(40)
                            .map(|(d, v)| if d == v { d.clone() } else { format!("{d} ({v})") })
                            .collect::<Vec<_>>()
                            .join(", ")
                    ))
                    .at("value");
                    for (d, _) in items.iter().take(12) {
                        let mut fixed = op.clone();
                        fixed["value"] = json!(d);
                        refusal = refusal.with_option(FixOption::ops(format!("Choose {d}"), vec![fixed]));
                    }
                    Err(refusal)
                }
            }
        }
        Kind::Date => {
            let text = value
                .as_str()
                .ok_or_else(|| wants("a date like \"2027-02-03\""))?;
            let date = parse_date(text).ok_or_else(|| {
                invalid(format!(
                    "'{}' is not a date the engine can read; give it as YYYY-MM-DD (for example 2027-02-03). The control shows it in its own format",
                    clip(text, 40)
                ))
                .at("value")
            })?;
            let (picture, lid) = date_format(doc, c);
            let display = match display {
                Some(d) => d.to_string(),
                None => format_date(&picture, lid.as_deref(), &date).map_err(|why| {
                    unsupported(format!(
                        "{why}. Send the op with \"display\": the text to show for {}",
                        date.date_only()
                    ))
                    .at("display")
                })?,
            };
            Ok(Plan::Date { date, display })
        }
        Kind::Checkbox => match value {
            Value::Bool(b) => Ok(Plan::Check(*b)),
            _ => Err(wants("true (checked) or false (unchecked)")),
        },
        Kind::Picture | Kind::RepeatingSection => {
            unreachable!("handled before a plan is made")
        }
        Kind::RepeatingItem
        | Kind::Group
        | Kind::BuildingBlock
        | Kind::Citation
        | Kind::Bibliography
        | Kind::Equation => Err(unsupported(format!(
            "{} is a {} control, which does not hold one value to fill. Fill the controls inside it, or edit its text with replace_text",
            c.label(),
            c.kind.name()
        ))
        .at("value")),
    }
}

/// Write a planned value into a control.
fn apply(doc: &mut XmlDoc, c: &Control, plan: &Plan) -> Result<()> {
    match plan {
        Plan::Text(text) => {
            show_text(doc, c, text, None)?;
            if c.kind == Kind::ComboBox {
                set_last_value(doc, c, None);
            }
        }
        Plan::Choice { display, value } => {
            show_text(doc, c, display, None)?;
            set_last_value(doc, c, Some(value));
        }
        Plan::Date { date, display } => {
            show_text(doc, c, display, None)?;
            if let Some(d) = c.date(doc) {
                doc.set_attr(d, W, "fullDate", "w", &date.full());
            }
        }
        Plan::Check(on) => {
            let (glyph, font) = c.glyph(doc, *on);
            show_text(doc, c, &glyph.to_string(), Some(&font))?;
            set_checked(doc, c, *on);
        }
    }
    clear_placeholder(doc, c);
    Ok(())
}

// ---------------------------------------------------------------- bound data

/// Every control bound to `bound`: `(story part, place, control)`.
fn bound_to(engine: &DocxEngine, bound: &Bound) -> Result<Vec<(String, String, Control)>> {
    let ctx = ReadCtx::new(engine)?;
    let stores = engine.data_stores();
    let mut cache: HashMap<Binding, Option<Bound>> = HashMap::new();
    let mut out = vec![];
    for (si, c) in all_controls(&ctx) {
        let Some(b) = &c.binding else { continue };
        let resolved = cache
            .entry(b.clone())
            .or_insert_with(|| engine.resolve_binding_in(&stores, b).ok());
        if resolved.as_ref() == Some(bound) {
            out.push((ctx.stories[si].story.part.clone(), place(&ctx, si, &c), c));
        }
    }
    Ok(out)
}

/// Make the controls bound to a node show its value. `skip`: a control that
/// was just filled by hand.
fn refresh_bound(
    engine: &mut DocxEngine,
    bound: &Bound,
    stored: &str,
    skip: Option<NodeId>,
    ctx: &mut OpCtx,
) -> Result<usize> {
    let mut done = 0;
    for (part, at, c) in bound_to(engine, bound)? {
        if Some(c.node) == skip {
            continue;
        }
        if matches!(
            c.kind,
            Kind::Picture | Kind::RepeatingSection | Kind::RepeatingItem
        ) {
            ctx.warn(format!(
                "{} at {at} is a {} control bound to the same data; it was not refreshed",
                c.label(),
                c.kind.name()
            ));
            continue;
        }
        let doc = engine.doc_mut(&part)?;
        let before = c.text(doc);
        let shown = display_for_store(doc, &c, stored);
        let font = (c.kind == Kind::Checkbox)
            .then(|| c.glyph(doc, matches!(stored.trim(), "true" | "1")).1);
        if let Err(r) = show_text(doc, &c, &shown, font.as_deref()) {
            ctx.warn(format!(
                "{} at {at} is bound to the same data but could not be refreshed: {}",
                c.label(),
                r.why
            ));
            continue;
        }
        match c.kind {
            Kind::Checkbox => set_checked(doc, &c, matches!(stored.trim(), "true" | "1")),
            Kind::DropDown | Kind::ComboBox => {
                let is_choice = c.items(doc).iter().any(|(_, v)| v == stored);
                set_last_value(doc, &c, is_choice.then_some(stored));
            }
            Kind::Date => {
                if let (Some(d), Some(node)) = (parse_date(stored), c.date(doc)) {
                    doc.set_attr(node, W, "fullDate", "w", &d.full());
                }
            }
            _ => {}
        }
        clear_placeholder(doc, &c);
        if before != shown {
            ctx.side_effect(
                at,
                "bound_control",
                Some(json!(clip(&before, 100))),
                Some(json!({"text": clip(&shown, 100), "control": describe(&c)})),
            );
            done += 1;
        }
    }
    Ok(done)
}

/// Write a value into a custom XML node. Returns what it held.
fn write_store(engine: &mut DocxEngine, bound: &Bound, stored: &str) -> Result<String> {
    let doc = engine.doc_mut(&bound.part)?;
    let before = store_value(doc, &bound.node);
    set_store_value(doc, &bound.node, stored).map_err(|why| {
        unsupported(format!(
            "the bound node in {} cannot take a value: {why}",
            bound.part
        ))
    })?;
    Ok(before)
}

// ---------------------------------------------------------------- fill_control

/// A fresh id for a copied control: Word wants them unique in the document.
fn fresh_ids(engine: &DocxEngine) -> Result<i64> {
    let ctx = ReadCtx::new(engine)?;
    Ok(all_controls(&ctx)
        .iter()
        .filter_map(|(_, c)| c.id.as_ref()?.trim().parse::<i64>().ok())
        .max()
        .unwrap_or(0)
        .clamp(0, i64::from(i32::MAX) - 100_000)
        + 1)
}

fn items_of(doc: &XmlDoc, section: &Control) -> Vec<NodeId> {
    section.content.map_or_else(Vec::new, |content| {
        doc.elements(content)
            .filter(|&i| doc.is(i, W, "sdt") && Control::of(doc, i).kind == Kind::RepeatingItem)
            .collect()
    })
}

fn inner_controls(doc: &XmlDoc, item: NodeId) -> Vec<Control> {
    doc.descendants(item)
        .into_iter()
        .filter(|&n| doc.is(n, W, "sdt") && !in_fallback(doc, n))
        .map(|n| Control::of(doc, n))
        .collect()
}

fn fill_repeating(
    engine: &mut DocxEngine,
    found: &Found,
    value: &Value,
    op: &Value,
    ctx: &mut OpCtx,
) -> Result<()> {
    let c = &found.control;
    let Some(entries) = value.as_array().filter(|a| !a.is_empty()) else {
        return Err(invalid(format!(
            "{} is a repeating section; its value is a list with one entry per item, each an object of {{tag or title of an inner control: value}}, e.g. [{{\"item-name\": \"Laptop\", \"item-qty\": \"2\"}}]. It keeps at least one item",
            c.label()
        ))
        .at("value"));
    };
    if c.binding.is_some() {
        return Err(unsupported(format!(
            "{} is bound to custom XML: its items mirror the XML's repeating nodes, which the engine does not add or remove",
            c.label()
        ))
        .at("value"));
    }
    let src = &*found.doc;
    let items = items_of(src, c);
    let Some(&template) = items.last() else {
        return Err(unsupported(format!(
            "{} has no item to repeat (no w15:repeatingSectionItem inside it)",
            c.label()
        ))
        .at("value"));
    };
    for n in src.descendants(template) {
        if src.ns(n) == W
            && matches!(
                src.local(n),
                "ins"
                    | "del"
                    | "moveFrom"
                    | "moveTo"
                    | "commentRangeStart"
                    | "commentReference"
                    | "footnoteReference"
                    | "endnoteReference"
            )
        {
            return Err(unsupported(format!(
                "the last item of {} holds <{}> (a pending revision, a comment anchor or a note reference); it cannot be copied safely",
                c.label(),
                src.el(n).name
            ))
            .at("value"));
        }
    }
    // the items that go must not take a comment's, a note's or a bookmark's
    // place in the text with them
    for (k, &gone) in items.iter().enumerate().skip(entries.len()) {
        let what = super::tables::anchors_in(src, gone)
            .map(str::to_string)
            .or_else(|| {
                super::tables::split_bookmark(src, gone)
                    .map(|b| format!("holds one end of the bookmark {b}"))
            });
        if let Some(what) = what {
            return Err(unsupported(format!(
                "item {} of {} {what}; giving {} entries would remove it and leave that without its place in the text. Give an entry for every item up to it, or remove the comment, note or bookmark first",
                k + 1,
                c.label(),
                entries.len()
            ))
            .at("value"));
        }
    }
    let before = items.len();
    let mut next_id = fresh_ids(engine)?;
    let doc = engine.doc_mut(&found.part)?;
    let mut items = items;
    while items.len() > entries.len() {
        let last = items.pop().expect("more items than entries");
        doc.detach(last);
    }
    while items.len() < entries.len() {
        let last = *items.last().expect("at least one item");
        let copy = doc.deep_clone(last);
        for n in std::iter::once(copy).chain(doc.descendants(copy)) {
            // ids that must be unique do not go onto the copy
            doc.remove_attr(n, W14, "paraId");
            doc.remove_attr(n, W14, "textId");
            if doc.is(n, W, "bookmarkStart") || doc.is(n, W, "bookmarkEnd") {
                doc.detach(n);
            } else if doc.is(n, W, "sdt") {
                if let Some(id) = doc.path(n, W, &["sdtPr", "id"]) {
                    doc.set_attr(id, W, "val", "w", &next_id.to_string());
                    next_id += 1;
                }
            }
        }
        doc.insert_after(last, copy);
        items.push(copy);
    }
    for (k, (item, entry)) in items.iter().zip(entries).enumerate() {
        let at = format!("value[{k}]");
        match entry {
            Value::Null => {}
            Value::Object(fields) => {
                for (key, v) in fields {
                    let inner: Vec<Control> = inner_controls(doc, *item)
                        .into_iter()
                        .filter(|x| x.tag.as_deref() == Some(key) || x.alias.as_deref() == Some(key))
                        .collect();
                    let [target] = inner.as_slice() else {
                        let names: Vec<String> = inner_controls(doc, *item)
                            .iter()
                            .map(describe)
                            .collect();
                        return Err(refuse(
                            if inner.is_empty() {
                                RefusalKind::TargetNotFound
                            } else {
                                RefusalKind::AmbiguousTarget
                            },
                            format!(
                                "{at}: {} control(s) inside an item of {} have the tag or title '{key}'. Controls of an item: {}",
                                inner.len(),
                                c.label(),
                                if names.is_empty() { "none".to_string() } else { names.join("; ") }
                            ),
                        )
                        .at(format!("{at}.{key}")));
                    };
                    if target.binding.is_some()
                        || matches!(target.kind, Kind::Picture | Kind::RepeatingSection)
                    {
                        return Err(unsupported(format!(
                            "{at}: {} inside the repeating section is {}; fill it with its own fill_control after the items exist",
                            target.label(),
                            if target.binding.is_some() { "bound to custom XML" } else { "not a text, date, choice or checkbox control" }
                        ))
                        .at(format!("{at}.{key}")));
                    }
                    if let Some(locked) = lock_around(doc, target.node, Some(c.node)) {
                        refuse_locked(op, &locked)?;
                    }
                    let p = plan(doc, target, v, None, op).map_err(|mut r| {
                        r.why = format!("{at}: {}", r.why);
                        r
                    })?;
                    apply(doc, target, &p)?;
                }
            }
            Value::String(text) => {
                let item_control = Control::of(doc, *item);
                if !inner_controls(doc, *item).is_empty() {
                    return Err(invalid(format!(
                        "{at}: the items of {} hold controls of their own; give an object of {{tag or title: value}} for each item, not one text",
                        c.label()
                    ))
                    .at(at));
                }
                show_text(doc, &item_control, text, None)?;
            }
            other => {
                return Err(invalid(format!(
                    "{at} must be an object of {{tag or title of an inner control: value}} (or null to leave the item as it is), got {other}"
                ))
                .at(at))
            }
        }
    }
    clear_placeholder(doc, c);
    ctx.requested(
        found.at.clone(),
        "repeating_section",
        Some(json!({"items": before})),
        Some(json!({"items": entries.len(), "control": describe(c)})),
    );
    Ok(())
}

pub(super) fn fill_control(engine: &mut DocxEngine, op: &Value, ctx: &mut OpCtx) -> Result<()> {
    let found = find_control(engine, op)?;
    let c = &found.control;
    let src = &*found.doc;
    let value = &op["value"];
    let display = string(op, "display")?;
    // the lock is checked once the value is known to be right, so the
    // acknowledge_protection option of the refusal is an op that runs
    let locked = lock_around(src, c.node, None);
    match c.kind {
        Kind::RepeatingSection => {
            if let Some(l) = &locked {
                refuse_locked(op, l)?;
            }
            return fill_repeating(engine, &found, value, op, ctx);
        }
        Kind::Picture => {
            let Some(path) = value.as_str().filter(|p| !p.is_empty()) else {
                return Err(invalid(format!(
                    "{} is a picture control; its value is the path of a PNG, JPEG or GIF file",
                    c.label()
                ))
                .at("value"));
            };
            let picture = c.content.and_then(|content| {
                src.descendants(content)
                    .into_iter()
                    .find(|&n| !in_fallback(src, n) && picture_rid(src, n).is_some())
            });
            let Some(node) = picture else {
                return Err(unsupported(format!(
                    "{} holds no picture yet (only its placeholder); the engine replaces the image of an existing picture and does not draw a new one",
                    c.label()
                ))
                .at("value"));
            };
            let image: NewImage = load_image(engine, Some(path), None, "value")?;
            if let Some(l) = &locked {
                refuse_locked(op, l)?;
            }
            let vml = picture_rid(src, node).is_some_and(|r| r.2);
            let swapped = swap_media(engine, &found.part, node, vml, &image)?;
            let doc = engine.doc_mut(&found.part)?;
            clear_placeholder(doc, c);
            ctx.requested(
                found.at.clone(),
                "control_picture",
                Some(json!(swapped.old_part)),
                Some(json!({"part": swapped.new_part, "format": image.info.ext, "control": describe(c)})),
            );
            return Ok(());
        }
        _ => {}
    }
    let planned = plan(src, c, value, display.as_deref(), op)?;
    if let Some(l) = &locked {
        refuse_locked(op, l)?;
    }
    let bound = match &c.binding {
        None => None,
        Some(b) => Some(engine.resolve_binding(b).map_err(|why| {
            unsupported(format!(
                "{} is bound to custom XML ({}), and that data cannot be found: {why}. A bound control and its data are written together or not at all: text without its data would be replaced by the data, or disagree with it",
                c.label(),
                b.xpath
            ))
            .at("value")
            .with_option(FixOption::call(
                "See the controls and what they are bound to",
                json!({"tool": "read", "target": "controls"}),
            ))
        })?),
    };
    let before = c.text(src);
    let shown = planned.shown(src, c);
    let stored = planned.stored(src, c);
    let doc = engine.doc_mut(&found.part)?;
    apply(doc, c, &planned)?;
    let mut after = json!({"text": shown, "control": describe(c)});
    match &planned {
        Plan::Choice { value, .. } => after["value"] = json!(value),
        Plan::Date { date, .. } => after["value"] = json!(date.full()),
        Plan::Check(on) => after["value"] = json!(on),
        Plan::Text(_) => {}
    }
    if c.placeholder {
        after["placeholder_cleared"] = json!(true);
    }
    if let Some(b) = &bound {
        let old = write_store(engine, b, &stored)?;
        after["data"] =
            json!({"part": b.part, "before": clip(&old, 100), "after": clip(&stored, 100)});
    }
    ctx.requested(
        found.at.clone(),
        "control",
        Some(json!(before)),
        Some(after),
    );
    if let Some(b) = &bound {
        refresh_bound(engine, b, &stored, Some(c.node), ctx)?;
    }
    Ok(())
}

// ---------------------------------------------------------------- set_custom_xml

pub(super) fn set_custom_xml(engine: &mut DocxEngine, op: &Value, ctx: &mut OpCtx) -> Result<()> {
    let xpath = string(op, "xpath")?.unwrap_or_default();
    let stored = match &op["value"] {
        Value::String(s) => s.clone(),
        Value::Bool(b) => b.to_string(),
        Value::Number(n) => n.to_string(),
        other => {
            return Err(invalid(format!(
                "\"value\" is the text to store in the XML node (a string, number or true / false), got {other}"
            ))
            .at("value"))
        }
    };
    let store = string(op, "store")?;
    let given_prefixes = string(op, "prefix_mappings")?;
    let stores = engine.data_stores();
    let wanted: Vec<_> = match &store {
        None => stores.iter().filter(|s| !s.builtin).collect(),
        Some(name) => {
            let hit: Vec<_> = stores
                .iter()
                .filter(|s| {
                    s.part.eq_ignore_ascii_case(name.trim_start_matches('/'))
                        || s.item_id
                            .as_deref()
                            .is_some_and(|i| i.eq_ignore_ascii_case(name))
                })
                .collect();
            if hit.is_empty() {
                return Err(refuse(
                    RefusalKind::TargetNotFound,
                    format!(
                        "no custom XML part is named or has the item id '{name}'. Parts: {}",
                        stores
                            .iter()
                            .map(|s| match &s.item_id {
                                Some(i) => format!("{} ({i})", s.part),
                                None => s.part.clone(),
                            })
                            .collect::<Vec<_>>()
                            .join(", ")
                    ),
                )
                .at("store"));
            }
            hit
        }
    };
    // prefixes: the op's own, else those of the controls bound to this path
    let mut prefixes: HashMap<String, String> = HashMap::new();
    let bindings: Vec<Binding> = {
        let rctx = ReadCtx::new(engine)?;
        all_controls(&rctx)
            .into_iter()
            .filter_map(|(_, c)| c.binding)
            .collect()
    };
    match &given_prefixes {
        Some(p) => prefixes.extend(parse_prefixes(p)),
        None => {
            // the mappings of the controls bound to this very path come first,
            // then what the document's other bindings declare
            for exact in [true, false] {
                for b in bindings
                    .iter()
                    .filter(|b| (b.xpath.trim() == xpath.trim()) == exact)
                {
                    for (k, v) in parse_prefixes(&b.prefixes) {
                        prefixes.entry(k).or_insert(v);
                    }
                }
            }
        }
    }
    let mut hits: Vec<Bound> = vec![];
    let mut parse_error: Option<String> = None;
    let mut parsed = false;
    for s in &wanted {
        let Ok(doc) = engine.doc(&s.part) else {
            continue;
        };
        // a prefix nothing else declares may be one the part itself uses
        let mut map = prefixes.clone();
        if given_prefixes.is_none() {
            for a in &doc.el(doc.root()).attrs {
                if let Some(p) = a.name.strip_prefix("xmlns:") {
                    map.entry(p.to_string()).or_insert_with(|| a.value());
                }
            }
        }
        match parse_xpath(&xpath, &map) {
            Ok(steps) => {
                parsed = true;
                if let Some(node) = select(&doc, &steps) {
                    hits.push(Bound {
                        part: s.part.clone(),
                        node,
                    });
                }
            }
            Err(why) => parse_error = Some(why),
        }
    }
    // a path written as `read data` writes it (local names, no prefixes)
    if hits.is_empty() && !xpath.contains(':') {
        let parts: Vec<String> = wanted.iter().map(|s| s.part.clone()).collect();
        for (part, node) in
            crate::read::structure::data::nodes_at_local_path(engine, &parts, &xpath)
        {
            hits.push(Bound { part, node });
        }
    }
    let bound = match hits.len() {
        1 => hits.remove(0),
        0 => {
            if let Some(why) = parse_error.filter(|_| !parsed) {
                return Err(invalid(format!("\"xpath\" cannot be used: {why}")).at("xpath"));
            }
            return Err(refuse(
                RefusalKind::TargetNotFound,
                format!(
                    "the path {xpath} selects nothing in {}. read data lists every stored value with its path (as this op takes it), and read controls the paths the controls are bound to (bound_to)",
                    if wanted.is_empty() {
                        "this package: it has no custom XML part".to_string()
                    } else {
                        wanted.iter().map(|s| s.part.clone()).collect::<Vec<_>>().join(", ")
                    }
                ),
            )
            .at("xpath")
            .with_option(FixOption::call(
                "List the stored values and their paths",
                json!({"tool": "read", "target": "data"}),
            ))
            .with_option(FixOption::call(
                "List the controls and their bindings",
                json!({"tool": "read", "target": "controls"}),
            )));
        }
        n => {
            let mut refusal = refuse(
                RefusalKind::AmbiguousTarget,
                format!(
                    "the path {xpath} selects a node in {n} custom XML parts ({}); say which with \"store\"",
                    hits.iter().map(|h| h.part.clone()).collect::<Vec<_>>().join(", ")
                ),
            )
            .at("store");
            for h in &hits {
                let mut fixed = op.clone();
                fixed["store"] = json!(h.part);
                refusal =
                    refusal.with_option(FixOption::ops(format!("Use {}", h.part), vec![fixed]));
            }
            return Err(refusal);
        }
    };
    let before = write_store(engine, &bound, &stored)?;
    if before == stored && bound_to(engine, &bound)?.is_empty() {
        return Err(invalid(format!(
            "nothing to change: {xpath} in {} already holds '{}'",
            bound.part,
            clip(&stored, 60)
        ))
        .at("value"));
    }
    ctx.requested(
        bound.part.clone(),
        "custom_xml",
        Some(json!(before)),
        Some(json!({"xpath": xpath, "value": stored})),
    );
    let controls = bound_to(engine, &bound)?.len();
    refresh_bound(engine, &bound, &stored, None, ctx)?;
    if controls == 0 {
        ctx.warn(format!(
            "no content control is bound to {xpath} in {}; the data changed, nothing in the document shows it",
            bound.part
        ));
    }
    Ok(())
}
