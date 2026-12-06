//! Lists: the numbering part, which list a paragraph belongs to, and the
//! label Word shows in front of it ("3.", "(b)", a bullet).
//!
//! A list paragraph names a `w:num` (directly, or through its paragraph
//! style). A `w:num` points at a `w:abstractNum`, which holds the levels.
//! Word counts per abstract list: two `w:num` on the same `w:abstractNum`
//! continue one count, unless the later one carries a
//! `w:lvlOverride/w:startOverride`, which sets the count where that `w:num`
//! is first used. That override is what "restart numbering" writes.

use super::super::ReadCtx;
use crate::model::para_style;
use crate::names::W;
use crate::DocxEngine;
use lumeo_core::xmltree::{NodeId, XmlDoc};
use lumeo_core::Result;
use serde_json::{json, Map, Value};
use std::collections::{BTreeMap, HashMap, HashSet};

#[derive(Debug, Clone, Default)]
pub(crate) struct Level {
    pub start: i64,
    /// `w:numFmt`: decimal, lowerLetter, upperRoman, bullet, none ...
    pub fmt: String,
    /// `w:lvlText`: `%1.`, `(%2)`, or the bullet character.
    pub text: String,
    /// `w:lvlRestart`.
    pub restart: Option<u32>,
    /// `w:isLgl`: every number of the label is shown as a decimal.
    pub legal: bool,
    /// Paragraph style linked to the level.
    pub pstyle: Option<String>,
}

#[derive(Debug, Clone)]
pub(crate) struct Abstract {
    pub levels: BTreeMap<u32, Level>,
    /// `w:numStyleLink`: the levels live in the list a numbering style names.
    pub style_link: Option<String>,
}

#[derive(Debug, Clone)]
pub(crate) struct NumDef {
    pub node: NodeId,
    pub abstract_id: String,
    pub start_overrides: BTreeMap<u32, i64>,
    pub level_overrides: BTreeMap<u32, Level>,
}

/// Which list a paragraph is an item of.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ListRef {
    pub num_id: String,
    pub level: u32,
    /// The paragraph has no `w:numId` of its own: its style names the list.
    pub from_style: bool,
}

#[derive(Debug, Clone)]
pub(crate) struct ListItem {
    pub list: ListRef,
    /// The label Word shows, when the format is one the engine can count in.
    pub label: Option<String>,
}

#[derive(Debug, Clone, Default)]
pub(crate) struct Numbering {
    /// The numbering part, when the document has one.
    pub part: Option<String>,
    pub abstracts: BTreeMap<String, Abstract>,
    pub nums: BTreeMap<String, NumDef>,
    /// Paragraph style -> (`w:numId`, `w:ilvl`) of its own `w:numPr`.
    style_numpr: HashMap<String, (Option<String>, Option<u32>)>,
    style_based_on: HashMap<String, String>,
    /// Numbering style -> the `w:numId` it names.
    num_styles: HashMap<String, String>,
}

fn val(doc: &XmlDoc, parent: NodeId, local: &str) -> Option<String> {
    doc.attr(doc.child(parent, W, local)?, W, "val")
}

fn level_of(doc: &XmlDoc, lvl: NodeId) -> Level {
    Level {
        start: val(doc, lvl, "start")
            .and_then(|v| v.trim().parse().ok())
            .unwrap_or(0),
        fmt: val(doc, lvl, "numFmt").unwrap_or_else(|| "decimal".into()),
        text: val(doc, lvl, "lvlText").unwrap_or_default(),
        restart: val(doc, lvl, "lvlRestart").and_then(|v| v.trim().parse().ok()),
        legal: doc
            .child(lvl, W, "isLgl")
            .is_some_and(|n| !matches!(doc.attr(n, W, "val").as_deref(), Some("0" | "false"))),
        pstyle: val(doc, lvl, "pStyle"),
    }
}

fn numpr_of(doc: &XmlDoc, ppr: Option<NodeId>) -> (Option<String>, Option<u32>) {
    let Some(numpr) = ppr.and_then(|p| doc.child(p, W, "numPr")) else {
        return (None, None);
    };
    (
        val(doc, numpr, "numId"),
        val(doc, numpr, "ilvl").and_then(|v| v.trim().parse().ok()),
    )
}

impl Numbering {
    pub fn load(engine: &DocxEngine) -> Result<Numbering> {
        let mut n = Numbering::default();
        if let Some(part) = engine.main_related("styles") {
            let doc = engine.doc(&part)?;
            for s in doc.elements(doc.root()) {
                if !doc.is(s, W, "style") {
                    continue;
                }
                let Some(id) = doc.attr(s, W, "styleId") else {
                    continue;
                };
                let numpr = numpr_of(&doc, doc.child(s, W, "pPr"));
                if doc.attr(s, W, "type").as_deref() == Some("numbering") {
                    if let Some(num) = numpr.0 {
                        n.num_styles.insert(id, num);
                    }
                    continue;
                }
                if numpr.0.is_some() || numpr.1.is_some() {
                    n.style_numpr.insert(id.clone(), numpr);
                }
                if let Some(b) = val(&doc, s, "basedOn") {
                    n.style_based_on.insert(id, b);
                }
            }
        }
        let Some(part) = engine.main_related("numbering") else {
            return Ok(n);
        };
        let doc = engine.doc(&part)?;
        for e in doc.elements(doc.root()) {
            if doc.is(e, W, "abstractNum") {
                let Some(id) = doc.attr(e, W, "abstractNumId") else {
                    continue;
                };
                let mut levels = BTreeMap::new();
                for l in doc.elements(e).filter(|&l| doc.is(l, W, "lvl")) {
                    if let Some(i) = doc.attr(l, W, "ilvl").and_then(|v| v.trim().parse().ok()) {
                        levels.insert(i, level_of(&doc, l));
                    }
                }
                n.abstracts.insert(
                    id,
                    Abstract {
                        levels,
                        style_link: val(&doc, e, "numStyleLink"),
                    },
                );
            } else if doc.is(e, W, "num") {
                let (Some(id), Some(abs)) =
                    (doc.attr(e, W, "numId"), val(&doc, e, "abstractNumId"))
                else {
                    continue;
                };
                let mut def = NumDef {
                    node: e,
                    abstract_id: abs,
                    start_overrides: BTreeMap::new(),
                    level_overrides: BTreeMap::new(),
                };
                for o in doc.elements(e).filter(|&o| doc.is(o, W, "lvlOverride")) {
                    let Some(i) = doc
                        .attr(o, W, "ilvl")
                        .and_then(|v| v.trim().parse::<u32>().ok())
                    else {
                        continue;
                    };
                    if let Some(s) =
                        val(&doc, o, "startOverride").and_then(|v| v.trim().parse().ok())
                    {
                        def.start_overrides.insert(i, s);
                    }
                    if let Some(l) = doc.child(o, W, "lvl") {
                        def.level_overrides.insert(i, level_of(&doc, l));
                    }
                }
                n.nums.insert(id, def);
            }
        }
        n.part = Some(part);
        Ok(n)
    }

    /// The abstract list a `w:num` uses, following one style link.
    pub fn abstract_of(&self, num_id: &str) -> Option<(&str, &Abstract)> {
        let mut num = self.nums.get(num_id)?;
        for _ in 0..4 {
            let (id, a) = self.abstracts.get_key_value(&num.abstract_id)?;
            match a
                .style_link
                .as_ref()
                .and_then(|s| self.num_styles.get(s))
                .and_then(|n| self.nums.get(n))
            {
                Some(linked) if linked.abstract_id != num.abstract_id => num = linked,
                _ => return Some((id.as_str(), a)),
            }
        }
        None
    }

    /// One level of a list as it is shown: the `w:num`'s own override of the
    /// level, else the abstract list's.
    pub fn level(&self, num_id: &str, level: u32) -> Option<&Level> {
        let num = self.nums.get(num_id)?;
        num.level_overrides
            .get(&level)
            .or_else(|| self.abstract_of(num_id)?.1.levels.get(&level))
    }

    /// The levels a list defines.
    pub fn levels(&self, num_id: &str) -> Vec<u32> {
        let mut out: Vec<u32> = self
            .abstract_of(num_id)
            .map(|a| a.1.levels.keys().copied().collect())
            .unwrap_or_default();
        if let Some(n) = self.nums.get(num_id) {
            out.extend(n.level_overrides.keys().copied());
        }
        out.sort_unstable();
        out.dedup();
        out
    }

    /// The list a paragraph is an item of: its own `w:numPr`, else the one
    /// of its paragraph style. `w:numId` 0 means "not a list item".
    pub fn of_para(&self, doc: &XmlDoc, p: NodeId) -> Option<ListRef> {
        let (own_num, own_lvl) = numpr_of(doc, doc.child(p, W, "pPr"));
        if let Some(num_id) = own_num {
            return (num_id != "0").then(|| ListRef {
                num_id,
                level: own_lvl.unwrap_or(0),
                from_style: false,
            });
        }
        let style = para_style(doc, p)?;
        let mut cur = Some(&style);
        let mut hops = 0;
        while let Some(id) = cur {
            if let Some((Some(num_id), style_lvl)) = self.style_numpr.get(id) {
                if num_id == "0" {
                    return None;
                }
                let linked = self.abstract_of(num_id).and_then(|a| {
                    a.1.levels
                        .iter()
                        .find(|(_, l)| l.pstyle.as_deref() == Some(style.as_str()))
                        .map(|(i, _)| *i)
                });
                return Some(ListRef {
                    num_id: num_id.clone(),
                    level: own_lvl.or(*style_lvl).or(linked).unwrap_or(0),
                    from_style: true,
                });
            }
            hops += 1;
            if hops > 20 {
                break;
            }
            cur = self.style_based_on.get(id);
        }
        None
    }

    /// Number the list paragraphs among `paras` (one story, document order).
    pub fn number(&self, doc: &XmlDoc, paras: &[NodeId]) -> HashMap<NodeId, ListItem> {
        let mut out = HashMap::new();
        let mut counters: HashMap<String, [Option<i64>; 9]> = HashMap::new();
        let mut started: HashSet<(String, u32)> = HashSet::new();
        for &p in paras {
            let Some(list) = self.of_para(doc, p) else {
                continue;
            };
            let lvl = list.level.min(8);
            let Some((abs_id, _)) = self.abstract_of(&list.num_id) else {
                out.insert(p, ListItem { list, label: None });
                continue;
            };
            let level = self.level(&list.num_id, lvl).cloned().unwrap_or_default();
            let c = counters.entry(abs_id.to_string()).or_default();
            let start_override = self.nums[&list.num_id].start_overrides.get(&lvl).copied();
            let key = (list.num_id.clone(), lvl);
            c[lvl as usize] = match (start_override, c[lvl as usize]) {
                (Some(s), _) if !started.contains(&key) => Some(s),
                (_, Some(n)) => Some(n + 1),
                (_, None) => Some(level.start),
            };
            started.insert(key);
            for deeper in lvl + 1..9 {
                let restart = self
                    .level(&list.num_id, deeper)
                    .and_then(|l| l.restart)
                    .unwrap_or(deeper);
                // w:lvlRestart 0: the level never restarts
                if restart != 0 && lvl < restart {
                    c[deeper as usize] = None;
                }
            }
            let bullet = level.fmt == "bullet";
            let label = if bullet {
                Some(bullet_text(&level.text))
            } else {
                let c = *c;
                label(&level, |k| {
                    let l = self.level(&list.num_id, k);
                    let n = c[k as usize].or(l.map(|l| l.start))?;
                    let fmt = l.map_or("decimal", |l| l.fmt.as_str());
                    format_number(if level.legal { "decimal" } else { fmt }, n)
                })
            };
            out.insert(p, ListItem { list, label });
        }
        out
    }
}

/// A bullet as plain text: characters of the symbol fonts are stored in the
/// private use area and mean nothing outside their font.
fn bullet_text(text: &str) -> String {
    if text.is_empty() || text.chars().any(|c| ('\u{e000}'..='\u{f8ff}').contains(&c)) {
        "\u{2022}".to_string()
    } else {
        text.to_string()
    }
}

/// Fill the `%1` ... `%9` of a level text. `None` when a number cannot be shown.
fn label(level: &Level, number: impl Fn(u32) -> Option<String>) -> Option<String> {
    if level.fmt == "none" {
        return Some(String::new());
    }
    let mut out = String::new();
    let mut chars = level.text.chars().peekable();
    while let Some(ch) = chars.next() {
        match (ch, chars.peek().and_then(|d| d.to_digit(10))) {
            ('%', Some(d)) if d >= 1 => {
                chars.next();
                out.push_str(&number(d - 1)?);
            }
            _ => out.push(ch),
        }
    }
    Some(out)
}

fn roman(mut n: i64) -> String {
    let mut out = String::new();
    for (v, s) in [
        (1000, "M"),
        (900, "CM"),
        (500, "D"),
        (400, "CD"),
        (100, "C"),
        (90, "XC"),
        (50, "L"),
        (40, "XL"),
        (10, "X"),
        (9, "IX"),
        (5, "V"),
        (4, "IV"),
        (1, "I"),
    ] {
        while n >= v {
            out.push_str(s);
            n -= v;
        }
    }
    out
}

/// A number in a `w:numFmt`. `None` for formats the engine does not count in.
pub(crate) fn format_number(fmt: &str, n: i64) -> Option<String> {
    let letters = |n: i64, base: u8| -> Option<String> {
        // Word repeats the letter: 27 is AA, 28 is BB, 53 is AAA
        (n >= 1).then(|| {
            let ch = (base + ((n - 1) % 26) as u8) as char;
            std::iter::repeat_n(ch, ((n - 1) / 26 + 1) as usize).collect()
        })
    };
    match fmt {
        "decimal" => Some(n.to_string()),
        "decimalZero" => Some(format!("{n:02}")),
        "lowerLetter" => letters(n, b'a'),
        "upperLetter" => letters(n, b'A'),
        "upperRoman" if (1..4000).contains(&n) => Some(roman(n)),
        "lowerRoman" if (1..4000).contains(&n) => Some(roman(n).to_lowercase()),
        "ordinal" => {
            let suffix = match (n % 10, n % 100) {
                (_, 11..=13) => "th",
                (1, _) => "st",
                (2, _) => "nd",
                (3, _) => "rd",
                _ => "th",
            };
            Some(format!("{n}{suffix}"))
        }
        "none" => Some(String::new()),
        _ => None,
    }
}

/// `node -> list item` for every list paragraph of one story.
pub(crate) fn story_items(
    numbering: &Numbering,
    doc: &XmlDoc,
    paras: impl Iterator<Item = NodeId>,
) -> HashMap<NodeId, ListItem> {
    let nodes: Vec<NodeId> = paras.collect();
    numbering.number(doc, &nodes)
}

pub(crate) fn list(ctx: &ReadCtx) -> Result<Vec<Value>> {
    let numbering = Numbering::load(ctx.engine)?;
    struct Use {
        first: String,
        count: usize,
        levels: Vec<u32>,
        first_label: Option<String>,
        last_label: Option<String>,
    }
    let mut lists: BTreeMap<String, Use> = BTreeMap::new();
    let mut order: Vec<String> = vec![];
    for l in &ctx.stories {
        let items = story_items(&numbering, &l.doc, l.model.paras.iter().map(|p| p.node));
        for (i, pm) in l.model.paras.iter().enumerate() {
            let Some(item) = items.get(&pm.node) else {
                continue;
            };
            let id = item.list.num_id.clone();
            if !lists.contains_key(&id) {
                order.push(id.clone());
            }
            let e = lists.entry(id).or_insert_with(|| Use {
                first: l.address(i),
                count: 0,
                levels: vec![],
                first_label: item.label.clone(),
                last_label: None,
            });
            e.count += 1;
            e.last_label = item.label.clone();
            if !e.levels.contains(&item.list.level) {
                e.levels.push(item.list.level);
            }
        }
    }
    Ok(order
        .into_iter()
        .map(|id| {
            let u = &lists[&id];
            let mut used = u.levels.clone();
            used.sort_unstable();
            let mut m = Map::new();
            m.insert("numId".into(), json!(id));
            match numbering.nums.get(&id) {
                None => {
                    m.insert(
                        "problem".into(),
                        json!("the numbering part does not define this list"),
                    );
                }
                Some(def) => {
                    m.insert("abstract".into(), json!(def.abstract_id));
                    m.insert(
                        "format".into(),
                        json!(numbering.level(&id, 0).map(|l| l.fmt.clone())),
                    );
                    let levels: Vec<Value> = used
                        .iter()
                        .filter_map(|&i| {
                            let l = numbering.level(&id, i)?;
                            let mut v = json!({"level": i, "format": l.fmt, "start": l.start});
                            if l.fmt != "bullet" {
                                v["pattern"] = json!(l.text);
                            }
                            if let Some(s) = def.start_overrides.get(&i) {
                                v["restarts_at"] = json!(s);
                            }
                            Some(v)
                        })
                        .collect();
                    m.insert("defined_levels".into(), json!(numbering.levels(&id).len()));
                    m.insert("used".into(), Value::Array(levels));
                }
            }
            m.insert("paragraphs".into(), json!(u.count));
            m.insert("levels".into(), json!(used));
            m.insert("first".into(), json!(u.first));
            if let Some(a) = &u.first_label {
                m.insert("first_label".into(), json!(a));
            }
            if let Some(b) = u.last_label.as_ref().filter(|_| u.count > 1) {
                m.insert("last_label".into(), json!(b));
            }
            Value::Object(m)
        })
        .collect())
}

pub(crate) fn check(ctx: &ReadCtx) -> Vec<String> {
    let Ok(numbering) = Numbering::load(ctx.engine) else {
        return vec!["the numbering part cannot be read".to_string()];
    };
    let mut bad: Vec<String> = vec![];
    for l in &ctx.stories {
        for pm in &l.model.paras {
            let Some(r) = numbering.of_para(&l.doc, pm.node) else {
                continue;
            };
            let why = match numbering.nums.get(&r.num_id) {
                None => "has no w:num in the numbering part",
                Some(_) if numbering.abstract_of(&r.num_id).is_none() => {
                    "points at a w:abstractNum that does not exist"
                }
                Some(_) => continue,
            };
            let line = format!("{}: list {} (w:numId) {why}", l.story.name, r.num_id);
            if !bad.contains(&line) {
                bad.push(line);
            }
        }
    }
    bad
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_are_written_in_the_common_formats() {
        let f = |fmt, n| format_number(fmt, n).unwrap();
        assert_eq!(f("decimal", 12), "12");
        assert_eq!(f("decimalZero", 3), "03");
        assert_eq!(
            (
                f("lowerLetter", 1),
                f("lowerLetter", 26),
                f("lowerLetter", 28)
            ),
            ("a".to_string(), "z".to_string(), "bb".to_string())
        );
        assert_eq!(f("upperRoman", 1994), "MCMXCIV");
        assert_eq!(f("lowerRoman", 4), "iv");
        assert_eq!(
            (f("ordinal", 1), f("ordinal", 12), f("ordinal", 23)),
            ("1st".to_string(), "12th".to_string(), "23rd".to_string())
        );
        assert_eq!(format_number("chineseCounting", 3), None);
        assert_eq!(format_number("lowerLetter", 0), None);
    }

    #[test]
    fn a_level_text_takes_the_numbers_of_its_levels() {
        let level = Level {
            text: "%1.%2)".into(),
            fmt: "decimal".into(),
            ..Level::default()
        };
        let got = label(&level, |k| Some(["4", "b"][k as usize].to_string()));
        assert_eq!(got.as_deref(), Some("4.b)"));
        assert_eq!(bullet_text("\u{f0b7}"), "\u{2022}");
        assert_eq!(bullet_text("o"), "o");
    }
}
