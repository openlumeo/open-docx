//! Content controls (`w:sdt`): what kind each one is, what it holds now,
//! what it may hold, whether it is locked and what it is bound to.

use super::super::ReadCtx;
use super::binding::{value as store_value, Binding, Bound, Store};
use crate::anchor::clip;
use crate::model::effective_text;
use crate::names::{W, W14, W15};
use crate::story::is_fallback;
use lumeo_core::xmltree::{NodeId, XmlDoc};
use lumeo_core::Result;
use serde_json::{json, Map, Value};
use std::collections::BTreeMap;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Kind {
    Text,
    RichText,
    Date,
    DropDown,
    ComboBox,
    Checkbox,
    Picture,
    RepeatingSection,
    RepeatingItem,
    Group,
    BuildingBlock,
    Citation,
    Bibliography,
    Equation,
}

impl Kind {
    pub fn name(self) -> &'static str {
        match self {
            Kind::Text => "text",
            Kind::RichText => "rich_text",
            Kind::Date => "date",
            Kind::DropDown => "drop_down",
            Kind::ComboBox => "combo_box",
            Kind::Checkbox => "checkbox",
            Kind::Picture => "picture",
            Kind::RepeatingSection => "repeating_section",
            Kind::RepeatingItem => "repeating_item",
            Kind::Group => "group",
            Kind::BuildingBlock => "building_block",
            Kind::Citation => "citation",
            Kind::Bibliography => "bibliography",
            Kind::Equation => "equation",
        }
    }
}

#[derive(Debug, Clone)]
pub(crate) struct Control {
    pub node: NodeId,
    pub pr: Option<NodeId>,
    pub content: Option<NodeId>,
    pub kind: Kind,
    pub tag: Option<String>,
    /// `w:alias`: the title Word shows on the control.
    pub alias: Option<String>,
    pub id: Option<String>,
    /// `w:lock`: sdtLocked, contentLocked or sdtContentLocked.
    pub lock: Option<String>,
    /// `w:showingPlcHdr`: the content is placeholder text, not a value.
    pub placeholder: bool,
    pub binding: Option<Binding>,
}

fn kind_of(doc: &XmlDoc, pr: NodeId) -> Kind {
    for c in doc.elements(pr) {
        let kind = match (doc.ns(c), doc.local(c)) {
            (W, "text") => Kind::Text,
            (W, "richText") => Kind::RichText,
            (W, "date") => Kind::Date,
            (W, "dropDownList") => Kind::DropDown,
            (W, "comboBox") => Kind::ComboBox,
            (W, "picture") => Kind::Picture,
            (W, "docPartObj" | "docPartList") => Kind::BuildingBlock,
            (W, "group") => Kind::Group,
            (W, "citation") => Kind::Citation,
            (W, "bibliography") => Kind::Bibliography,
            (W, "equation") => Kind::Equation,
            (_, "checkbox") => Kind::Checkbox,
            (_, "repeatingSectionItem") => Kind::RepeatingItem,
            (_, "repeatingSection") => Kind::RepeatingSection,
            _ => continue,
        };
        return kind;
    }
    Kind::RichText
}

impl Control {
    pub fn of(doc: &XmlDoc, sdt: NodeId) -> Control {
        let pr = doc.child(sdt, W, "sdtPr");
        let val = |local: &str| {
            pr.and_then(|p| doc.child(p, W, local))
                .and_then(|x| doc.attr(x, W, "val"))
        };
        let binding = pr
            .and_then(|p| {
                doc.elements(p)
                    .find(|&c| doc.local(c) == "dataBinding" && matches!(doc.ns(c), W | W15))
            })
            .map(|b| {
                let ns = doc.ns(b);
                Binding {
                    xpath: doc.attr(b, ns, "xpath").unwrap_or_default(),
                    prefixes: doc.attr(b, ns, "prefixMappings").unwrap_or_default(),
                    store_id: doc.attr(b, ns, "storeItemID"),
                }
            });
        Control {
            node: sdt,
            pr,
            content: doc.child(sdt, W, "sdtContent"),
            kind: pr.map_or(Kind::RichText, |p| kind_of(doc, p)),
            tag: val("tag"),
            alias: val("alias"),
            id: val("id"),
            lock: val("lock"),
            placeholder: pr.is_some_and(|p| {
                doc.child(p, W, "showingPlcHdr").is_some_and(|n| {
                    !matches!(doc.attr(n, W, "val").as_deref(), Some("0" | "false"))
                })
            }),
            binding,
        }
    }

    /// The control as a model names it in a message.
    pub fn label(&self) -> String {
        match (&self.tag, &self.alias, &self.id) {
            (Some(t), _, _) => format!("the control tagged '{t}'"),
            (None, Some(a), _) => format!("the control titled '{a}'"),
            (None, None, Some(i)) => format!("the control with id {i}"),
            _ => "the control".to_string(),
        }
    }

    /// The content cannot be edited (`contentLocked`, `sdtContentLocked`).
    pub fn content_locked(&self) -> bool {
        matches!(
            self.lock.as_deref(),
            Some("contentLocked" | "sdtContentLocked")
        )
    }

    /// The text the control shows now (pending deletions left out).
    pub fn text(&self, doc: &XmlDoc) -> String {
        let Some(content) = self.content else {
            return String::new();
        };
        let mut out = String::new();
        let mut first = true;
        for n in doc.descendants_filtered(content, &|d, x| {
            d.is(x, W, "del") || d.is(x, W, "moveFrom") || is_fallback(d, x)
        }) {
            if doc.ns(n) != W {
                continue;
            }
            match doc.local(n) {
                "p" => {
                    if !first {
                        out.push('\n');
                    }
                    first = false;
                }
                "t" => out.push_str(&effective_text(doc, n)),
                "tab" => out.push('\t'),
                "br" | "cr" => out.push('\n'),
                _ => {}
            }
        }
        out
    }

    /// `(display text, value)` of each choice of a drop-down or combo box.
    pub fn items(&self, doc: &XmlDoc) -> Vec<(String, String)> {
        let Some(list) = self.pr.and_then(|p| {
            doc.child(p, W, "dropDownList")
                .or_else(|| doc.child(p, W, "comboBox"))
        }) else {
            return vec![];
        };
        doc.elements(list)
            .filter(|&i| doc.is(i, W, "listItem"))
            .map(|i| {
                let value = doc.attr(i, W, "value").unwrap_or_default();
                let display = doc
                    .attr(i, W, "displayText")
                    .unwrap_or_else(|| value.clone());
                (display, value)
            })
            .collect()
    }

    /// `w14:checkbox` and whether it is checked.
    pub fn checkbox(&self, doc: &XmlDoc) -> Option<(NodeId, bool)> {
        let b = doc
            .elements(self.pr?)
            .find(|&c| doc.local(c) == "checkbox")?;
        let on = doc
            .elements(b)
            .find(|&c| doc.local(c) == "checked")
            .and_then(|c| {
                doc.attr(c, doc.ns(c), "val")
                    .or_else(|| doc.attr(c, W14, "val"))
            })
            .is_some_and(|v| matches!(v.as_str(), "1" | "true" | "on"));
        Some((b, on))
    }

    /// The glyph and font a checkbox shows in a state. Word's defaults when
    /// the control does not say.
    pub fn glyph(&self, doc: &XmlDoc, checked: bool) -> (char, String) {
        let state = self.checkbox(doc).and_then(|(b, _)| {
            let local = if checked {
                "checkedState"
            } else {
                "uncheckedState"
            };
            doc.elements(b).find(|&c| doc.local(c) == local)
        });
        let attr = |local: &str| {
            state.and_then(|s| {
                doc.el(s)
                    .attrs
                    .iter()
                    .find(|a| a.local() == local && !a.name.starts_with("xmlns"))
                    .map(|a| a.value())
            })
        };
        let ch = attr("val")
            .and_then(|v| u32::from_str_radix(v.trim(), 16).ok())
            .and_then(char::from_u32)
            .unwrap_or(if checked { '\u{2612}' } else { '\u{2610}' });
        (ch, attr("font").unwrap_or_else(|| "MS Gothic".to_string()))
    }

    /// `w:date` of a date control.
    pub fn date(&self, doc: &XmlDoc) -> Option<NodeId> {
        doc.child(self.pr?, W, "date")
    }
}

/// The value a control holds in the form a fill takes it: `true`/`false`
/// for a checkbox, the stored date, the stored value of a choice.
pub(crate) fn typed_value(doc: &XmlDoc, c: &Control) -> Option<Value> {
    match c.kind {
        Kind::Checkbox => c.checkbox(doc).map(|(_, on)| json!(on)),
        Kind::Date => c
            .date(doc)
            .and_then(|d| doc.attr(d, W, "fullDate"))
            .map(|d| json!(d)),
        Kind::DropDown | Kind::ComboBox if !c.placeholder => {
            let text = c.text(doc);
            c.items(doc)
                .into_iter()
                .find(|(display, _)| *display == text)
                .map(|(_, value)| json!(value))
        }
        _ => None,
    }
}

/// What a control should show for a value of its custom XML node.
pub(crate) fn display_for_store(doc: &XmlDoc, c: &Control, stored: &str) -> String {
    match c.kind {
        Kind::DropDown | Kind::ComboBox => c
            .items(doc)
            .into_iter()
            .find(|(_, value)| value == stored)
            .map_or_else(|| stored.to_string(), |(display, _)| display),
        Kind::Date => {
            let (picture, lid) = date_format(doc, c);
            parse_date(stored)
                .and_then(|d| format_date(&picture, lid.as_deref(), &d).ok())
                .unwrap_or_else(|| stored.to_string())
        }
        Kind::Checkbox => {
            let on = matches!(stored.trim(), "true" | "1");
            c.glyph(doc, on).0.to_string()
        }
        _ => stored.to_string(),
    }
}

/// `(w:dateFormat, w:lid)` of a date control.
pub(crate) fn date_format(doc: &XmlDoc, c: &Control) -> (String, Option<String>) {
    let val = |local: &str| {
        c.date(doc)
            .and_then(|d| doc.child(d, W, local))
            .and_then(|n| doc.attr(n, W, "val"))
    };
    (
        val("dateFormat").unwrap_or_else(|| "M/d/yyyy".to_string()),
        val("lid"),
    )
}

// ---------------------------------------------------------------- dates

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Date {
    pub year: i32,
    pub month: u32,
    pub day: u32,
    pub hour: u32,
    pub minute: u32,
    pub second: u32,
}

fn days_in_month(year: i32, month: u32) -> u32 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        _ if (year % 4 == 0 && year % 100 != 0) || year % 400 == 0 => 29,
        _ => 28,
    }
}

/// `2027-02-03`, optionally followed by `T09:30:00` and a zone.
pub(crate) fn parse_date(s: &str) -> Option<Date> {
    let s = s.trim();
    let b = s.as_bytes();
    if b.len() < 10 || b[4] != b'-' || b[7] != b'-' || !s.is_char_boundary(10) {
        return None;
    }
    let num = |r: std::ops::Range<usize>| -> Option<u32> {
        let t = s.get(r)?;
        (t.bytes().all(|c| c.is_ascii_digit()) && !t.is_empty())
            .then(|| t.parse().ok())
            .flatten()
    };
    let (year, month, day) = (num(0..4)? as i32, num(5..7)?, num(8..10)?);
    if year < 1 || !(1..=12).contains(&month) || day < 1 || day > days_in_month(year, month) {
        return None;
    }
    let mut d = Date {
        year,
        month,
        day,
        hour: 0,
        minute: 0,
        second: 0,
    };
    let rest = &s[10..];
    if rest.is_empty() {
        return Some(d);
    }
    if !rest.starts_with('T') || rest.len() < 9 || b[13] != b':' || b[16] != b':' {
        return None;
    }
    (d.hour, d.minute, d.second) = (num(11..13)?, num(14..16)?, num(17..19)?);
    let zone = &s[19..];
    let zone_ok = zone.is_empty()
        || zone == "Z"
        || zone.starts_with(['+', '-', '.'])
            && zone[1..]
                .bytes()
                .all(|c| c.is_ascii_digit() || matches!(c, b':' | b'Z' | b'+' | b'-'));
    (d.hour < 24 && d.minute < 60 && d.second < 61 && zone_ok).then_some(d)
}

impl Date {
    /// `2027-02-03T00:00:00Z`, the form Word stores in `w:fullDate`.
    pub fn full(&self) -> String {
        format!(
            "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}Z",
            self.year, self.month, self.day, self.hour, self.minute, self.second
        )
    }
    pub fn date_only(&self) -> String {
        format!("{:04}-{:02}-{:02}", self.year, self.month, self.day)
    }
    /// 0 = Sunday.
    fn weekday(&self) -> usize {
        // days since 1970-01-01 (a Thursday), civil-from-days in reverse
        let y = i64::from(self.year) - i64::from(self.month <= 2);
        let era = y.div_euclid(400);
        let yoe = y.rem_euclid(400);
        let m = i64::from(self.month);
        let doy = (153 * (m + if m > 2 { -3 } else { 9 }) + 2) / 5 + i64::from(self.day) - 1;
        let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
        let days = era * 146_097 + doe - 719_468;
        (days + 4).rem_euclid(7) as usize
    }
}

const MONTHS: [&str; 12] = [
    "January",
    "February",
    "March",
    "April",
    "May",
    "June",
    "July",
    "August",
    "September",
    "October",
    "November",
    "December",
];
const DAYS: [&str; 7] = [
    "Sunday",
    "Monday",
    "Tuesday",
    "Wednesday",
    "Thursday",
    "Friday",
    "Saturday",
];

/// Write a date in a Word date picture (`MMMM d, yyyy`, `dd/MM/yy`). Month
/// and day names are written in English only: for another language `Err`
/// says so, and the caller asks for the text to show.
pub(crate) fn format_date(
    picture: &str,
    lid: Option<&str>,
    d: &Date,
) -> std::result::Result<String, String> {
    let english = lid.is_none_or(|l| l.to_ascii_lowercase().starts_with("en"));
    let chars: Vec<char> = picture.chars().collect();
    let mut out = String::new();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if c == '\'' {
            let end = chars[i + 1..].iter().position(|&x| x == '\'');
            let stop = end.map_or(chars.len(), |e| i + 1 + e);
            out.extend(&chars[i + 1..stop]);
            i = stop + 1;
            continue;
        }
        let lower: String = chars[i..chars.len().min(i + 5)]
            .iter()
            .collect::<String>()
            .to_ascii_lowercase();
        if lower == "am/pm" {
            out.push_str(if d.hour < 12 { "AM" } else { "PM" });
            i += 5;
            continue;
        }
        if !matches!(c, 'd' | 'M' | 'y' | 'h' | 'H' | 'm' | 's' | 't') {
            out.push(c);
            i += 1;
            continue;
        }
        let n = chars[i..].iter().take_while(|&&x| x == c).count();
        i += n;
        let names = |what: &str| -> std::result::Result<(), String> {
            if english {
                Ok(())
            } else {
                Err(format!(
                    "the date format '{picture}' writes {what} names in the control's language ({}), which the engine cannot spell",
                    lid.unwrap_or_default()
                ))
            }
        };
        let hour12 = match d.hour % 12 {
            0 => 12,
            h => h,
        };
        match (c, n) {
            ('d', 1) => out.push_str(&d.day.to_string()),
            ('d', 2) => out.push_str(&format!("{:02}", d.day)),
            ('d', 3) => {
                names("day")?;
                out.push_str(&DAYS[d.weekday()][..3]);
            }
            ('d', _) => {
                names("day")?;
                out.push_str(DAYS[d.weekday()]);
            }
            ('M', 1) => out.push_str(&d.month.to_string()),
            ('M', 2) => out.push_str(&format!("{:02}", d.month)),
            ('M', 3) => {
                names("month")?;
                out.push_str(&MONTHS[d.month as usize - 1][..3]);
            }
            ('M', _) => {
                names("month")?;
                out.push_str(MONTHS[d.month as usize - 1]);
            }
            ('y', 1 | 2) => out.push_str(&format!("{:02}", d.year % 100)),
            ('y', _) => out.push_str(&format!("{:04}", d.year)),
            ('h', 1) => out.push_str(&hour12.to_string()),
            ('h', _) => out.push_str(&format!("{hour12:02}")),
            ('H', 1) => out.push_str(&d.hour.to_string()),
            ('H', _) => out.push_str(&format!("{:02}", d.hour)),
            ('m', 1) => out.push_str(&d.minute.to_string()),
            ('m', _) => out.push_str(&format!("{:02}", d.minute)),
            ('s', 1) => out.push_str(&d.second.to_string()),
            ('s', _) => out.push_str(&format!("{:02}", d.second)),
            ('t', 2) => out.push_str(if d.hour < 12 { "AM" } else { "PM" }),
            _ => out.extend(std::iter::repeat_n(c, n)),
        }
    }
    Ok(out)
}

// ---------------------------------------------------------------- listing

/// Every control of every story: `(story index, control)`.
pub(crate) fn all(ctx: &ReadCtx) -> Vec<(usize, Control)> {
    let mut out = vec![];
    for (si, l) in ctx.stories.iter().enumerate() {
        for n in ctx.owned(l) {
            if l.doc.is(n, W, "sdt") {
                out.push((si, Control::of(&l.doc, n)));
            }
        }
    }
    out
}

/// Where a control sits: the paragraph it is in, or its first paragraph.
pub(crate) fn place(ctx: &ReadCtx, story: usize, c: &Control) -> String {
    let l = &ctx.stories[story];
    let inner = l
        .doc
        .descendants(c.node)
        .into_iter()
        .find(|&x| l.doc.is(x, W, "p"));
    ctx.address_of(l, inner.unwrap_or(c.node))
}

/// The value a bound control's node holds now. `Err`: why it has no node.
pub(crate) fn bound_value(
    ctx: &ReadCtx,
    stores: &[Store],
    c: &Control,
) -> Option<std::result::Result<(Bound, String), String>> {
    let b = c.binding.as_ref()?;
    Some(ctx.engine.resolve_binding_in(stores, b).and_then(|bound| {
        let doc = ctx.engine.doc(&bound.part).map_err(|r| r.to_string())?;
        let v = store_value(&doc, &bound.node);
        Ok((bound, v))
    }))
}

pub(crate) fn list(ctx: &ReadCtx) -> Result<Vec<Value>> {
    let mut out = vec![];
    let stores = ctx.engine.data_stores();
    for (si, c) in all(ctx) {
        let doc = &*ctx.stories[si].doc;
        let mut m = Map::new();
        m.insert("at".into(), json!(place(ctx, si, &c)));
        for (k, v) in [("alias", &c.alias), ("tag", &c.tag), ("id", &c.id)] {
            if let Some(v) = v {
                m.insert(k.into(), json!(v));
            }
        }
        m.insert("type".into(), json!(c.kind.name()));
        let text = c.text(doc);
        m.insert("text".into(), json!(clip(&text, 100)));
        if c.placeholder {
            // not filled yet: `text` is the prompt Word shows in grey
            m.insert("filled".into(), json!(false));
        }
        if let Some(v) = typed_value(doc, &c) {
            m.insert("value".into(), v);
        }
        let items = c.items(doc);
        if !items.is_empty() {
            let shown: Vec<Value> = items
                .iter()
                .take(40)
                .map(|(display, value)| {
                    if display == value {
                        json!(display)
                    } else {
                        json!({"text": display, "value": value})
                    }
                })
                .collect();
            m.insert("choices".into(), Value::Array(shown));
            if items.len() > 40 {
                m.insert("choices_omitted".into(), json!(items.len() - 40));
            }
        }
        if c.kind == Kind::Date {
            m.insert("date_format".into(), json!(date_format(doc, &c).0));
        }
        if c.kind == Kind::RepeatingSection {
            let n = c.content.map_or(0, |content| {
                doc.elements(content)
                    .filter(|&i| {
                        doc.is(i, W, "sdt") && Control::of(doc, i).kind == Kind::RepeatingItem
                    })
                    .count()
            });
            m.insert("items".into(), json!(n));
        }
        if let Some(lock) = &c.lock {
            m.insert("lock".into(), json!(lock));
        }
        if let Some(b) = &c.binding {
            m.insert("bound_to".into(), json!(b.xpath));
            match bound_value(ctx, &stores, &c) {
                Some(Ok((bound, data))) => {
                    m.insert("store".into(), json!(bound.part));
                    if display_for_store(doc, &c, &data) != text && !c.placeholder {
                        m.insert("data".into(), json!(clip(&data, 100)));
                        m.insert("in_sync".into(), json!(false));
                    }
                }
                Some(Err(why)) => {
                    m.insert("binding_problem".into(), json!(why));
                }
                None => {}
            }
        }
        out.push(Value::Object(m));
    }
    Ok(out)
}

pub(crate) fn check(ctx: &ReadCtx) -> Vec<String> {
    let mut out = vec![];
    let mut ids: BTreeMap<String, usize> = BTreeMap::new();
    for (si, c) in all(ctx) {
        let doc = &*ctx.stories[si].doc;
        if let Some(id) = &c.id {
            *ids.entry(id.clone()).or_default() += 1;
        }
        match c.kind {
            Kind::DropDown if !c.placeholder => {
                // the stored choice of a drop-down list must be one of its items
                let list = c.pr.and_then(|p| doc.child(p, W, "dropDownList"));
                if let Some(last) = list.and_then(|l| doc.attr(l, W, "lastValue")) {
                    let items = c.items(doc);
                    if !items.is_empty() && !items.iter().any(|(_, v)| *v == last) {
                        out.push(format!(
                            "{} stores the choice '{last}', which is not one of its items",
                            c.label()
                        ));
                    }
                }
            }
            Kind::Checkbox => {
                if let Some((_, on)) = c.checkbox(doc) {
                    let shown = c.text(doc);
                    let (glyph, _) = c.glyph(doc, on);
                    let (other, _) = c.glyph(doc, !on);
                    if shown == other.to_string() && glyph != other {
                        out.push(format!(
                            "{} is stored as {} but shows the other state's box",
                            c.label(),
                            if on { "checked" } else { "unchecked" }
                        ));
                    }
                }
            }
            _ => {}
        }
    }
    for (id, n) in ids {
        if n > 1 {
            out.push(format!("{n} content controls share the id {id}"));
        }
    }
    out
}

pub(crate) fn check_bound(ctx: &ReadCtx) -> Vec<String> {
    let mut out = vec![];
    let controls = all(ctx);
    if !controls.iter().any(|(_, c)| c.binding.is_some()) {
        return out;
    }
    let stores = ctx.engine.data_stores();
    for (si, c) in controls {
        if c.placeholder || c.kind == Kind::Picture || c.kind == Kind::RepeatingSection {
            continue;
        }
        let Some(Ok((bound, data))) = bound_value(ctx, &stores, &c) else {
            continue;
        };
        let doc = &*ctx.stories[si].doc;
        // the line names the control and the part, not the two texts: it must
        // read the same before and after an edit that did not cause it
        if display_for_store(doc, &c, &data) != c.text(doc) {
            out.push(format!(
                "{} does not show the value {} holds for it (read controls shows both)",
                c.label(),
                bound.part
            ));
        }
    }
    out
}

/// After a form fill: the fillable controls that still show Word's
/// placeholder prompt (`w:showingPlcHdr`), as `tag 'x' (text) at body/p6`.
/// Locked controls and controls whose kind holds no typed value (groups,
/// building blocks, repeating sections, ...) are left out: they are not
/// fields a user fills.
pub(crate) fn unfilled(ctx: &ReadCtx) -> Vec<String> {
    all(ctx)
        .into_iter()
        .filter(|(_, c)| {
            c.placeholder
                && !c.content_locked()
                && matches!(
                    c.kind,
                    Kind::Text | Kind::RichText | Kind::Date | Kind::DropDown | Kind::ComboBox
                )
        })
        .map(|(si, c)| {
            format!(
                "{} ({}) at {}",
                c.label(),
                c.kind.name(),
                place(ctx, si, &c)
            )
        })
        .collect()
}

/// A control's identity and shown text, as `snapshot` lists it:
/// `(tag, alias, id, place, text, showing placeholder)`.
pub(crate) type Shown = (
    Option<String>,
    Option<String>,
    Option<String>,
    String,
    String,
    bool,
);

/// Every control's identity and shown text, for comparing before and after a
/// form fill.
pub(crate) fn snapshot(ctx: &ReadCtx) -> Vec<Shown> {
    all(ctx)
        .into_iter()
        .map(|(si, c)| {
            let doc = &*ctx.stories[si].doc;
            let text = c.text(doc);
            (
                c.tag.clone(),
                c.alias.clone(),
                c.id.clone(),
                place(ctx, si, &c),
                text,
                c.placeholder,
            )
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates_are_parsed_strictly_and_written_in_word_pictures() {
        let d = parse_date("2027-02-03").unwrap();
        assert_eq!(d.full(), "2027-02-03T00:00:00Z");
        assert_eq!(parse_date("2027-02-03T14:05:09Z").unwrap().hour, 14);
        assert!(parse_date("2024-02-29").is_some());
        for bad in [
            "2027-02-30",
            "2027-13-01",
            "02/03/2027",
            "2027-2-3",
            "February 3, 2027",
            "",
        ] {
            assert!(parse_date(bad).is_none(), "{bad}");
        }
        let f = |p: &str| format_date(p, Some("en-US"), &d).unwrap();
        assert_eq!(f("MMMM d, yyyy"), "February 3, 2027");
        assert_eq!(f("M/d/yyyy"), "2/3/2027");
        assert_eq!(f("dd.MM.yy"), "03.02.27");
        assert_eq!(f("dddd, d MMM yyyy"), "Wednesday, 3 Feb 2027");
        assert_eq!(f("yyyy-MM-dd'T'HH:mm"), "2027-02-03T00:00");
        let pm = parse_date("2027-02-03T14:05:09Z").unwrap();
        assert_eq!(format_date("h:mm am/pm", None, &pm).unwrap(), "2:05 PM");
        // numbers are the same in every language, names are not
        assert_eq!(
            format_date("d.M.yyyy", Some("de-DE"), &d).unwrap(),
            "3.2.2027"
        );
        assert!(format_date("d. MMMM yyyy", Some("de-DE"), &d).is_err());
        // 1 January 2000 was a Saturday, 29 February 2024 a Thursday
        assert_eq!(parse_date("2000-01-01").unwrap().weekday(), 6);
        assert_eq!(parse_date("2024-02-29").unwrap().weekday(), 4);
    }
}
