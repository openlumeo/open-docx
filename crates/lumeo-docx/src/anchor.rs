//! Addressing: how an op or a read names a place in the document.
//!
//! Addresses (strings):
//! ```text
//! ADDRESS := [STORY "/"] PLACE | STORY
//! STORY   := body | headerN | footerN | footnote:ID | endnote:ID | comment:ID | textbox:N
//! PLACE   := pN            paragraph N of the story (1-based, document order,
//!                          paragraphs in table cells included)
//!          | pN-pM         paragraphs N to M
//!          | tN            table N of the story (nested tables are not counted)
//!          | tN/rR         row R of that table
//!          | tN/rR/cC      cell C of that row (stored cells, not grid columns)
//!          | tN/rR/cC/pK   paragraph K of that cell; .../tK a table nested in it
//! ```
//! The story defaults to `body`.
//!
//! Text anchors (objects):
//! ```json
//! {"text": "advance payment terms",
//!  "in": "Payment clauses",            // optional: a heading's text (its section), the
//!                                      // start of a paragraph, or a paragraph id; a
//!                                      // list narrows step by step
//!  "story": "body",                    // optional: one story (default: all stories)
//!  "paragraph": "p12",                 // optional: any ADDRESS without a story
//!  "occurrence": 2,                    // optional: the n-th match in that scope
//!  "match": "exact"}                   // or "normalized" (see normalize.rs)
//! ```
//! An anchor must name exactly one place. No match is `target_not_found`,
//! several are `ambiguous_target`; both list the candidates as ready-to-run
//! ops. A plain string is an address when it parses as one, else the text.

use crate::model::{
    blocks, cells, heading_level, rows, story_paragraphs, tables, Block, StoryModel, Styles, View,
};
use crate::normalize::{find_all, fold, same_folded, MatchMode};
use crate::story::{Story, StoryKind};
use crate::{invalid, refuse, DocxEngine};
use lumeo_core::xmltree::{NodeId, XmlDoc};
use lumeo_core::{FixOption, Refusal, RefusalKind, Result};
use serde_json::{json, Value};
use std::ops::Range;
use std::sync::Arc;

#[derive(Debug, Clone)]
pub struct Heading {
    /// Index of the heading paragraph in the story.
    pub para: usize,
    /// 0 for the title, 1-9 for headings.
    pub level: u8,
    pub text: String,
}

/// A story with its tree, paragraph model and headings.
pub struct Loaded {
    pub story: Story,
    pub doc: Arc<XmlDoc>,
    pub model: StoryModel,
    pub headings: Vec<Heading>,
}

impl Loaded {
    /// `body/p6`.
    pub fn address(&self, para: usize) -> String {
        format!("{}/p{}", self.story.name, para + 1)
    }

    /// The heading whose section holds a paragraph.
    pub fn heading_of(&self, para: usize) -> Option<&Heading> {
        self.headings
            .iter()
            .rev()
            .find(|h| h.para <= para && h.level > 0)
    }

    /// Paragraphs of the section a heading opens: the heading itself up to
    /// the next heading of the same or a higher level.
    pub fn section(&self, heading: &Heading) -> Range<usize> {
        let end = self
            .headings
            .iter()
            .find(|h| h.para > heading.para && h.level <= heading.level)
            .map_or(self.model.paras.len(), |h| h.para);
        heading.para..end
    }
}

impl DocxEngine {
    pub fn styles(&self) -> Result<Styles> {
        match self.main_related("styles") {
            Some(part) => Ok(Styles::load(&*self.doc(&part)?)),
            None => Ok(Styles::default()),
        }
    }

    pub fn load_story(&self, story: &Story, styles: &Styles) -> Result<Loaded> {
        let doc = self.doc(&story.part)?;
        let model = StoryModel::build(&doc, story.root);
        let mut headings = vec![];
        if matches!(story.kind, StoryKind::Body) {
            for (i, p) in model.paras.iter().enumerate() {
                if let Some(level) = heading_level(&doc, styles, p.node) {
                    let text = p.text(View::Current);
                    if !text.trim().is_empty() {
                        headings.push(Heading {
                            para: i,
                            level,
                            text,
                        });
                    }
                }
            }
        }
        Ok(Loaded {
            story: story.clone(),
            doc,
            model,
            headings,
        })
    }

    /// Load one story by name, or every story.
    pub fn load(&self, story: Option<&str>) -> Result<Vec<Loaded>> {
        let styles = self.styles()?;
        let stories = match story {
            Some(name) => vec![self.story(name)?],
            None => self.stories()?,
        };
        stories
            .iter()
            .map(|s| self.load_story(s, &styles))
            .collect()
    }
}

// ---------------------------------------------------------------- addresses

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Place {
    /// Paragraphs `from..=to` (1-based).
    Paras(usize, usize),
    /// `t2/r1/c3/p1` as `[('t',2),('r',1),('c',3),('p',1)]`.
    Table(Vec<(char, usize)>),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Address {
    pub story: Option<String>,
    /// `None`: the whole story.
    pub place: Option<Place>,
}

fn is_story_name(s: &str) -> bool {
    let l = s.to_ascii_lowercase();
    if matches!(l.as_str(), "body" | "main") {
        return true;
    }
    for kind in ["header", "footer"] {
        if let Some(n) = l.strip_prefix(kind) {
            return !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit());
        }
    }
    for kind in ["footnote:", "endnote:", "comment:", "textbox:"] {
        if let Some(n) = l.strip_prefix(kind) {
            return !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit() || b == b'-');
        }
    }
    false
}

fn step(s: &str) -> Option<(char, usize)> {
    let mut chars = s.chars();
    let c = chars.next()?.to_ascii_lowercase();
    let n: usize = chars.as_str().parse().ok()?;
    (matches!(c, 'p' | 't' | 'r' | 'c') && n >= 1).then_some((c, n))
}

fn parse_place(s: &str) -> Option<Place> {
    if let Some((a, b)) = s.split_once('-') {
        let (('p', a), ('p', b)) = (step(a)?, step(b).or_else(|| step(&format!("p{b}")))?) else {
            return None;
        };
        return (a <= b).then_some(Place::Paras(a, b));
    }
    let steps: Option<Vec<(char, usize)>> = s.split('/').map(step).collect();
    let steps = steps?;
    match steps.as_slice() {
        [('p', n)] => Some(Place::Paras(*n, *n)),
        [('t', _), ..] => {
            // t (r (c (p | t ...)?)?)?
            let mut state = 0;
            for (c, _) in &steps {
                state = match (state, c) {
                    (0, 't') => 1,
                    (1, 'r') => 2,
                    (2, 'c') => 3,
                    (3, 't') => 1,
                    (3, 'p') => 4,
                    _ => return None,
                };
            }
            Some(Place::Table(steps))
        }
        _ => None,
    }
}

/// Parse an address; `None` when the string is not one.
pub fn parse_address(s: &str) -> Option<Address> {
    let s = s.trim();
    if s.is_empty() {
        return None;
    }
    if is_story_name(s) {
        return Some(Address {
            story: Some(s.to_string()),
            place: None,
        });
    }
    if let Some((head, rest)) = s.split_once('/') {
        if is_story_name(head) {
            return Some(Address {
                story: Some(head.to_string()),
                place: Some(parse_place(rest)?),
            });
        }
    }
    Some(Address {
        story: None,
        place: Some(parse_place(s)?),
    })
}

/// What a place resolves to inside one story.
#[derive(Debug, Clone)]
pub enum Resolved {
    /// Paragraph indices (0-based) into the story model.
    Paras(Vec<usize>),
    Table(NodeId),
    Row(NodeId, NodeId),
    Cell(NodeId),
}

fn not_found(why: String, at: &str) -> Refusal {
    refuse(RefusalKind::TargetNotFound, why).at(at.to_string())
}

impl Loaded {
    fn para_indices(&self, container: NodeId) -> Vec<usize> {
        story_paragraphs(&self.doc, container)
            .into_iter()
            .filter_map(|p| self.model.index_of(p))
            .collect()
    }

    /// Resolve a place of this story.
    pub fn resolve(&self, place: &Place, at: &str) -> Result<Resolved> {
        let total = self.model.paras.len();
        match place {
            Place::Paras(a, b) => {
                if *b > total {
                    return Err(not_found(
                        format!(
                            "{} has {total} paragraph(s) (p1 to p{total}); there is no p{b}",
                            self.story.name
                        ),
                        at,
                    ));
                }
                Ok(Resolved::Paras((*a - 1..*b).collect()))
            }
            Place::Table(steps) => {
                let doc = &*self.doc;
                let mut container = self.story.root;
                let mut table: Option<NodeId> = None;
                let mut row: Option<NodeId> = None;
                let mut last = Resolved::Paras(vec![]);
                for (c, n) in steps {
                    let (list, what): (Vec<NodeId>, &str) = match c {
                        't' => (tables(doc, container), "table"),
                        'r' => (rows(doc, table.expect("grammar: r follows t")), "row"),
                        'c' => (cells(doc, row.expect("grammar: c follows r")), "cell"),
                        _ => (
                            blocks(doc, container)
                                .into_iter()
                                .filter_map(|b| match b {
                                    Block::Para(p) => Some(p),
                                    Block::Table(_) => None,
                                })
                                .collect(),
                            "paragraph",
                        ),
                    };
                    let Some(&node) = list.get(n - 1) else {
                        return Err(not_found(
                            format!(
                                "there is no {what} {n} there: {} {what}(s) exist at that level of '{at}'",
                                list.len()
                            ),
                            at,
                        ));
                    };
                    match c {
                        't' => {
                            table = Some(node);
                            last = Resolved::Table(node);
                        }
                        'r' => {
                            row = Some(node);
                            last = Resolved::Row(table.expect("set above"), node);
                        }
                        'c' => {
                            container = node;
                            last = Resolved::Cell(node);
                        }
                        _ => {
                            last = Resolved::Paras(self.model.index_of(node).into_iter().collect());
                        }
                    }
                }
                Ok(last)
            }
        }
    }

    /// Paragraph indices a resolved place covers.
    pub fn paras_of(&self, r: &Resolved) -> Vec<usize> {
        match r {
            Resolved::Paras(v) => v.clone(),
            Resolved::Table(n) | Resolved::Row(_, n) | Resolved::Cell(n) => {
                // a table node is not a block container itself: walk its cells
                let doc = &*self.doc;
                if doc.is(*n, crate::names::W, "tbl") {
                    rows(doc, *n)
                        .into_iter()
                        .flat_map(|r| cells(doc, r))
                        .flat_map(|c| self.para_indices(c))
                        .collect()
                } else if doc.is(*n, crate::names::W, "tr") {
                    cells(doc, *n)
                        .into_iter()
                        .flat_map(|c| self.para_indices(c))
                        .collect()
                } else {
                    self.para_indices(*n)
                }
            }
        }
    }

    /// Narrow `within` by one `in` entry: a paragraph id, a heading's text
    /// (its section) or the start of a paragraph.
    fn narrow(
        &self,
        within: &[usize],
        spec: &str,
        at: &str,
    ) -> std::result::Result<Vec<usize>, Narrow> {
        if let Some(Address {
            story: None,
            place: Some(place),
        }) = parse_address(spec)
        {
            let r = self.resolve(&place, at).map_err(|_| Narrow::NoMatch)?;
            let mut set = self.paras_of(&r);
            // a heading's id names its whole section
            if let [one] = set.as_slice() {
                if let Some(h) = self.headings.iter().find(|h| h.para == *one) {
                    set = self.section(h).collect();
                }
            }
            set.retain(|i| within.contains(i));
            return if set.is_empty() {
                Err(Narrow::NoMatch)
            } else {
                Ok(set)
            };
        }
        let hs: Vec<&Heading> = self
            .headings
            .iter()
            .filter(|h| within.contains(&h.para) && same_folded(&h.text, spec))
            .collect();
        match hs.as_slice() {
            [h] => return Ok(self.section(h).filter(|i| within.contains(i)).collect()),
            [] => {}
            many => return Err(Narrow::Headings(many.iter().map(|h| h.para).collect())),
        }
        let want = fold(spec).text;
        let want = want.trim_start();
        let starts: Vec<usize> = within
            .iter()
            .copied()
            .filter(|&i| {
                let t = fold(&self.model.paras[i].text(View::Current)).text;
                !want.is_empty() && t.trim_start().starts_with(want)
            })
            .collect();
        if starts.is_empty() {
            Err(Narrow::NoMatch)
        } else {
            Ok(starts)
        }
    }
}

enum Narrow {
    NoMatch,
    /// Several headings carry this text (their paragraph indices).
    Headings(Vec<usize>),
}

// ---------------------------------------------------------------- anchors

#[derive(Debug, Clone)]
pub struct Anchor {
    pub text: Option<String>,
    pub story: Option<String>,
    pub within: Vec<String>,
    pub paragraph: Option<String>,
    pub occurrence: Option<usize>,
    pub mode: MatchMode,
}

impl Anchor {
    /// Parse the anchor in field `field` of an op.
    pub fn parse(v: &Value, field: &str) -> Result<Anchor> {
        let mut a = Anchor {
            text: None,
            story: None,
            within: vec![],
            paragraph: None,
            occurrence: None,
            mode: MatchMode::Exact,
        };
        let bad = |why: String| invalid(why).at(field.to_string());
        match v {
            Value::String(s) if s.is_empty() => {
                return Err(bad(format!("\"{field}\" is empty")));
            }
            Value::String(s) => match parse_address(s) {
                Some(addr) => {
                    a.story = addr.story;
                    a.paragraph = addr.place.map(|_| match s.split_once('/') {
                        Some((head, rest)) if is_story_name(head) => rest.to_string(),
                        _ => s.trim().to_string(),
                    });
                }
                None => a.text = Some(s.clone()),
            },
            Value::Object(m) => {
                const KNOWN: [&str; 6] = ["text", "in", "story", "paragraph", "occurrence", "match"];
                if let Some(k) = m.keys().find(|k| !KNOWN.contains(&k.as_str())) {
                    return Err(invalid(format!(
                        "unknown field '{k}' in \"{field}\"; an anchor takes {}",
                        KNOWN.join(", ")
                    ))
                    .at(format!("{field}.{k}")));
                }
                let string = |k: &str| -> Result<Option<String>> {
                    match m.get(k) {
                        None | Some(Value::Null) => Ok(None),
                        Some(Value::String(s)) if !s.is_empty() => Ok(Some(s.clone())),
                        Some(other) => Err(invalid(format!(
                            "{field}.{k} must be a non-empty string, got {other}"
                        ))
                        .at(format!("{field}.{k}"))),
                    }
                };
                a.text = string("text")?;
                a.story = string("story")?;
                a.paragraph = string("paragraph")?;
                a.within = match m.get("in") {
                    None | Some(Value::Null) => vec![],
                    Some(Value::String(s)) if !s.is_empty() => vec![s.clone()],
                    Some(Value::Array(items)) if items.iter().all(|i| i.as_str().is_some_and(|s| !s.is_empty())) => {
                        items.iter().filter_map(|i| i.as_str().map(str::to_string)).collect()
                    }
                    Some(other) => {
                        return Err(invalid(format!(
                            "{field}.in must be a heading's text, the start of a paragraph, a paragraph id, or a list of those; got {other}"
                        ))
                        .at(format!("{field}.in")))
                    }
                };
                a.occurrence = match m.get("occurrence") {
                    None | Some(Value::Null) => None,
                    Some(n) => Some(n.as_u64().filter(|n| *n >= 1).ok_or_else(|| {
                        invalid(format!("{field}.occurrence counts from 1, got {n}"))
                            .at(format!("{field}.occurrence"))
                    })? as usize),
                };
                if let Some(mode) = string("match")? {
                    a.mode = MatchMode::parse(&mode).ok_or_else(|| {
                        invalid(format!(
                            "{field}.match must be \"exact\" or \"normalized\", not \"{mode}\""
                        ))
                        .at(format!("{field}.match"))
                    })?;
                }
                if let Some(p) = &a.paragraph {
                    match parse_address(p) {
                        Some(Address { story, place: Some(_) }) => {
                            if let Some(s) = story {
                                if a.story.as_ref().is_some_and(|x| !x.eq_ignore_ascii_case(&s)) {
                                    return Err(bad(format!(
                                        "{field}.paragraph names story {s} but {field}.story is {}",
                                        a.story.clone().unwrap_or_default()
                                    )));
                                }
                                a.story = Some(s);
                                a.paragraph = p.split_once('/').map(|x| x.1.to_string());
                            }
                        }
                        _ => {
                            return Err(invalid(format!(
                                "{field}.paragraph must be an address such as p12, p3-p9 or t2/r1/c3, not \"{p}\""
                            ))
                            .at(format!("{field}.paragraph")))
                        }
                    }
                }
                if a.text.is_none() && a.paragraph.is_none() && a.within.is_empty() && a.story.is_none() {
                    return Err(bad(format!(
                        "\"{field}\" names nothing: give it \"text\" (the words to find) or \"paragraph\" (an address such as p12)"
                    )));
                }
            }
            other => {
                return Err(bad(format!(
                    "\"{field}\" must be an address such as \"p12\" or an anchor such as {{\"text\": \"...\", \"in\": \"Heading\"}}; got {other}"
                )))
            }
        }
        Ok(a)
    }

    /// The anchor as JSON (to build fix options).
    pub fn to_json(&self) -> Value {
        let mut m = serde_json::Map::new();
        if let Some(t) = &self.text {
            m.insert("text".into(), json!(t));
        }
        if let Some(s) = &self.story {
            m.insert("story".into(), json!(s));
        }
        match self.within.as_slice() {
            [] => {}
            [one] => {
                m.insert("in".into(), json!(one));
            }
            many => {
                m.insert("in".into(), json!(many));
            }
        }
        if let Some(p) = &self.paragraph {
            m.insert("paragraph".into(), json!(p));
        }
        if let Some(n) = self.occurrence {
            m.insert("occurrence".into(), json!(n));
        }
        if self.mode == MatchMode::Normalized {
            m.insert("match".into(), json!("normalized"));
        }
        Value::Object(m)
    }

    fn scope_words(&self) -> String {
        let mut parts = vec![];
        if let Some(p) = &self.paragraph {
            parts.push(p.clone());
        }
        for w in &self.within {
            parts.push(format!("'{w}'"));
        }
        let place = match &self.story {
            Some(s) => format!("story {s}"),
            None => "the document".to_string(),
        };
        if parts.is_empty() {
            place
        } else {
            format!("{} of {place}", parts.join(" in "))
        }
    }
}

/// One match of an anchor's text.
#[derive(Debug, Clone)]
pub struct Hit {
    /// Index into the loaded stories the search ran over.
    pub story: usize,
    pub para: usize,
    /// Byte range in the paragraph's text (in the view searched).
    pub start: usize,
    pub end: usize,
}

/// `...before [[match]] after...`
pub fn snippet(text: &str, start: usize, end: usize, radius: usize) -> String {
    let mut a = start;
    let mut n = 0;
    while a > 0 && n < radius {
        a -= text[..a].chars().next_back().map_or(1, char::len_utf8);
        n += 1;
    }
    let mut b = end;
    n = 0;
    while b < text.len() && n < radius {
        b += text[b..].chars().next().map_or(1, char::len_utf8);
        n += 1;
    }
    format!(
        "{}{}[[{}]]{}{}",
        if a > 0 { "..." } else { "" },
        &text[a..start],
        &text[start..end],
        &text[end..b],
        if b < text.len() { "..." } else { "" }
    )
}

/// The first `max` characters of a text, with "..." when cut.
pub fn clip(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        text.to_string()
    } else {
        let head: String = text.chars().take(max).collect();
        format!("{head}...")
    }
}

/// A place a refusal offers as a candidate.
pub struct Candidate {
    pub label: String,
    pub anchor: Anchor,
}

/// The paragraphs an anchor's scope selects in each loaded story, with the
/// hits of its text in them.
pub struct Search {
    pub stories: Vec<Loaded>,
    /// Per story: the paragraph indices in scope.
    pub scope: Vec<Vec<usize>>,
    pub hits: Vec<Hit>,
}

impl Search {
    pub fn loaded(&self, hit: &Hit) -> &Loaded {
        &self.stories[hit.story]
    }

    pub fn describe(&self, hit: &Hit, view: View) -> String {
        let l = self.loaded(hit);
        let text = l.model.paras[hit.para].text(view);
        let section = l
            .heading_of(hit.para)
            .map(|h| format!(" ({})", clip(&h.text, 40)))
            .unwrap_or_default();
        format!(
            "{}{section}: {}",
            l.address(hit.para),
            snippet(&text, hit.start, hit.end, 30)
        )
    }
}

impl DocxEngine {
    /// Run an anchor: resolve its scope in every story it covers and find
    /// its text there. An `in` that matches nothing anywhere, or several
    /// headings in one story, is a refusal.
    pub fn search(&self, a: &Anchor, view: View, field: &str) -> Result<Search> {
        let stories = self.load(a.story.as_deref())?;
        let mut scope: Vec<Vec<usize>> = vec![];
        let mut any_scope = false;
        for l in &stories {
            let mut set: Vec<usize> = (0..l.model.paras.len()).collect();
            if let Some(p) = &a.paragraph {
                let place = parse_place(p).ok_or_else(|| {
                    invalid(format!("'{p}' is not an address")).at(format!("{field}.paragraph"))
                })?;
                if a.story.is_none() && l.story.name != "body" {
                    // an address without a story is a body address
                    set.clear();
                } else {
                    let r = l.resolve(&place, p)?;
                    set = l.paras_of(&r);
                }
            }
            for spec in &a.within {
                if set.is_empty() {
                    break;
                }
                match l.narrow(&set, spec, field) {
                    Ok(s) => set = s,
                    Err(Narrow::NoMatch) => set.clear(),
                    Err(Narrow::Headings(paras)) => {
                        let mut r = refuse(
                            RefusalKind::AmbiguousTarget,
                            format!(
                                "{} headings read '{spec}' in {}: {}. Name the one you mean by its paragraph id in \"in\"",
                                paras.len(),
                                l.story.name,
                                paras.iter().map(|p| format!("p{}", p + 1)).collect::<Vec<_>>().join(", ")
                            ),
                        )
                        .at(format!("{field}.in"));
                        for p in paras.iter().take(8) {
                            r = r.with_option(FixOption::call(
                                format!("Read the section that starts at p{}", p + 1),
                                json!({"tool": "read", "target": format!("section:p{}", p + 1)}),
                            ));
                        }
                        return Err(r);
                    }
                }
            }
            any_scope |= !set.is_empty();
            scope.push(set);
        }
        if !any_scope && (!a.within.is_empty() || a.paragraph.is_some()) {
            let headings: Vec<String> = stories
                .iter()
                .flat_map(|l| l.headings.iter().map(|h| clip(&h.text, 50)))
                .take(25)
                .collect();
            let mut why = format!("nothing matches the scope {}", a.scope_words());
            if !a.within.is_empty() {
                why.push_str(": \"in\" must be a heading's text, the start of a paragraph, or a paragraph id");
                if !headings.is_empty() {
                    why.push_str(&format!(". Headings: {}", headings.join(" | ")));
                }
            }
            return Err(not_found(why, field).with_option(FixOption::call(
                "See the headings and stories",
                json!({"tool": "outline"}),
            )));
        }
        let mut hits = vec![];
        if let Some(needle) = &a.text {
            for (si, l) in stories.iter().enumerate() {
                for &pi in &scope[si] {
                    let text = l.model.paras[pi].text(view);
                    for (s, e) in find_all(&text, needle, a.mode) {
                        hits.push(Hit {
                            story: si,
                            para: pi,
                            start: s,
                            end: e,
                        });
                    }
                }
            }
        }
        Ok(Search {
            stories,
            scope,
            hits,
        })
    }

    /// Candidates for a refusal: each hit as an anchor that names only it.
    fn candidates(&self, a: &Anchor, s: &Search, view: View) -> Vec<Candidate> {
        s.hits
            .iter()
            .map(|h| {
                let l = s.loaded(h);
                let same_para: Vec<&Hit> = s
                    .hits
                    .iter()
                    .filter(|x| x.story == h.story && x.para == h.para)
                    .collect();
                let nth = same_para
                    .iter()
                    .position(|x| x.start == h.start)
                    .unwrap_or(0)
                    + 1;
                let mut anchor = a.clone();
                anchor.story = Some(l.story.name.clone());
                anchor.paragraph = Some(format!("p{}", h.para + 1));
                anchor.within.clear();
                anchor.occurrence = (same_para.len() > 1).then_some(nth);
                Candidate {
                    label: s.describe(h, view),
                    anchor,
                }
            })
            .collect()
    }

    /// Why an anchor found nothing, with whatever would have matched.
    pub(crate) fn not_found_refusal(&self, a: &Anchor, op: &Value, field: &str) -> Refusal {
        let text = a.text.clone().unwrap_or_default();
        let mut why = format!(
            "no {} match of '{}' in the current text of {}",
            a.mode.as_str(),
            clip(&text, 80),
            a.scope_words()
        );
        let mut r_options: Vec<FixOption> = vec![];
        let offer = |r_options: &mut Vec<FixOption>, cands: Vec<Candidate>, lead: &str| {
            for c in cands.into_iter().take(8) {
                let mut fixed = op.clone();
                fixed[field] = c.anchor.to_json();
                r_options.push(FixOption::ops(format!("{lead} {}", c.label), vec![fixed]));
            }
        };
        // 1. the same scope, folded
        if a.mode == MatchMode::Exact {
            let mut folded = a.clone();
            folded.mode = MatchMode::Normalized;
            if let Ok(s) = self.search(&folded, View::Current, field) {
                if !s.hits.is_empty() {
                    why.push_str(&format!(
                        "; {} place(s) match when letter case, spacing and dash or quote variants are ignored (\"match\": \"normalized\")",
                        s.hits.len()
                    ));
                    offer(
                        &mut r_options,
                        self.candidates(&folded, &s, View::Current),
                        "Use the normalized match at",
                    );
                }
            }
        }
        // 2. only in deleted text
        if let Ok(s) = self.search(a, View::Original, field) {
            if !s.hits.is_empty() {
                let at: Vec<String> = s
                    .hits
                    .iter()
                    .take(5)
                    .map(|h| s.loaded(h).address(h.para))
                    .collect();
                why.push_str(&format!(
                    "; the text does occur in pending deleted text ({}), which is not part of the current document and is never edited",
                    at.join(", ")
                ));
            }
        }
        // 3. outside the scope
        if r_options.is_empty()
            && (a.story.is_some() || !a.within.is_empty() || a.paragraph.is_some())
        {
            let mut wide = a.clone();
            wide.story = None;
            wide.within.clear();
            wide.paragraph = None;
            wide.occurrence = None;
            if let Ok(s) = self.search(&wide, View::Current, field) {
                if !s.hits.is_empty() {
                    why.push_str(&format!(
                        "; it occurs {} time(s) elsewhere in the document",
                        s.hits.len()
                    ));
                    offer(
                        &mut r_options,
                        self.candidates(&wide, &s, View::Current),
                        "Use the occurrence at",
                    );
                }
            }
        }
        let mut r = not_found(why, field);
        r.options = r_options;
        if r.options.is_empty() {
            r = r.with_option(FixOption::call(
                "Search the document for the text",
                json!({"tool": "find", "query": text, "options": {"match": "normalized"}}),
            ));
        }
        r
    }

    /// Resolve an anchor with text to exactly one match.
    pub fn resolve_text(&self, a: &Anchor, op: &Value, field: &str) -> Result<(Search, Hit)> {
        if a.text.is_none() {
            return Err(invalid(format!(
                "\"{field}\" needs \"text\": the words to find, e.g. {{\"text\": \"30 days\", \"in\": \"9. Service changes\"}}"
            ))
            .at(field.to_string()));
        }
        let s = self.search(a, View::Current, field)?;
        if s.hits.is_empty() {
            return Err(self.not_found_refusal(a, op, field));
        }
        if let Some(n) = a.occurrence {
            return match s.hits.get(n - 1).cloned() {
                Some(h) => Ok((s, h)),
                None => Err(not_found(
                    format!(
                        "occurrence {n} was asked for but '{}' occurs {} time(s) in {}",
                        clip(a.text.as_deref().unwrap_or_default(), 60),
                        s.hits.len(),
                        a.scope_words()
                    ),
                    field,
                )),
            };
        }
        if s.hits.len() == 1 {
            let h = s.hits[0].clone();
            return Ok((s, h));
        }
        let cands = self.candidates(a, &s, View::Current);
        let total = cands.len();
        let mut r = refuse(
            RefusalKind::AmbiguousTarget,
            format!(
                "'{}' occurs {total} times in {}; say which one (add \"in\", \"paragraph\" or \"occurrence\"){}",
                clip(a.text.as_deref().unwrap_or_default(), 60),
                a.scope_words(),
                if total > 12 { format!("; the first 12 of {total} are listed") } else { String::new() }
            ),
        )
        .at(field.to_string());
        for c in cands.into_iter().take(12) {
            let mut fixed = op.clone();
            fixed[field] = c.anchor.to_json();
            r = r.with_option(FixOption::ops(c.label, vec![fixed]));
        }
        Err(r)
    }

    /// Resolve an anchor to one paragraph: an address, or the paragraph that
    /// holds the anchor's text. Returns the loaded story and the paragraph index.
    pub fn resolve_paragraph(
        &self,
        a: &Anchor,
        op: &Value,
        field: &str,
    ) -> Result<(Loaded, usize)> {
        if a.text.is_some() {
            let (mut s, hit) = match self.resolve_text(a, op, field) {
                Ok(x) => x,
                Err(r) if r.kind == RefusalKind::AmbiguousTarget && a.occurrence.is_none() => {
                    // several matches inside one paragraph still name one paragraph
                    let s = self.search(a, View::Current, field)?;
                    let first = s.hits[0].clone();
                    if s.hits
                        .iter()
                        .all(|h| h.story == first.story && h.para == first.para)
                    {
                        (s, first)
                    } else {
                        return Err(r);
                    }
                }
                Err(r) => return Err(r),
            };
            return Ok((s.stories.swap_remove(hit.story), hit.para));
        }
        let mut s = self.search(a, View::Current, field)?;
        let picked: Vec<(usize, usize)> = s
            .scope
            .iter()
            .enumerate()
            .flat_map(|(si, set)| set.iter().map(move |&p| (si, p)))
            .collect();
        match picked.as_slice() {
            [(si, p)] => {
                let (si, p) = (*si, *p);
                Ok((s.stories.swap_remove(si), p))
            }
            [] => Err(not_found(format!("\"{field}\" names no paragraph"), field)),
            many => {
                let mut r = refuse(
                    RefusalKind::AmbiguousTarget,
                    format!(
                        "\"{field}\" names {} paragraphs ({}); one paragraph is needed",
                        many.len(),
                        a.scope_words()
                    ),
                )
                .at(field.to_string());
                for (si, p) in many.iter().take(10) {
                    let l = &s.stories[*si];
                    let mut fixed = op.clone();
                    fixed[field] = json!(l.address(*p));
                    r = r.with_option(FixOption::ops(
                        format!(
                            "{}: {}",
                            l.address(*p),
                            clip(&l.model.paras[*p].text(View::Current), 60)
                        ),
                        vec![fixed],
                    ));
                }
                Err(r)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses_parse() {
        let a = parse_address("p12").unwrap();
        assert_eq!((a.story, a.place), (None, Some(Place::Paras(12, 12))));
        let a = parse_address("header1/p2-p4").unwrap();
        assert_eq!(a.story.as_deref(), Some("header1"));
        assert_eq!(a.place, Some(Place::Paras(2, 4)));
        assert_eq!(
            parse_address("p3-5").unwrap().place,
            Some(Place::Paras(3, 5))
        );
        let a = parse_address("footnote:3").unwrap();
        assert_eq!((a.story.as_deref(), a.place), (Some("footnote:3"), None));
        let a = parse_address("t2/r1/c3/p1").unwrap();
        assert_eq!(
            a.place,
            Some(Place::Table(vec![('t', 2), ('r', 1), ('c', 3), ('p', 1)]))
        );
        assert!(parse_address("t2/c1").is_none());
        assert!(parse_address("t1/r1/c1/p1/p2").is_none());
        assert!(parse_address("p0").is_none());
        assert!(parse_address("p5-p2").is_none());
        assert!(parse_address("30 days").is_none());
        assert!(parse_address("payment").is_none());
        assert!(parse_address("body/nothing").is_none());
    }

    #[test]
    fn anchors_parse_strictly() {
        let a = Anchor::parse(&json!("p3"), "target").unwrap();
        assert_eq!((a.text, a.paragraph.as_deref()), (None, Some("p3")));
        let a = Anchor::parse(&json!("header2/p1"), "target").unwrap();
        assert_eq!(
            (a.story.as_deref(), a.paragraph.as_deref()),
            (Some("header2"), Some("p1"))
        );
        let a = Anchor::parse(&json!("30 days"), "target").unwrap();
        assert_eq!(a.text.as_deref(), Some("30 days"));
        let a = Anchor::parse(
            &json!({"text": "x", "in": ["A", "B"], "occurrence": 2, "match": "normalized", "paragraph": "comment:4/p1"}),
            "target",
        )
        .unwrap();
        assert_eq!(a.within, vec!["A", "B"]);
        assert_eq!(a.story.as_deref(), Some("comment:4"));
        assert_eq!(a.paragraph.as_deref(), Some("p1"));
        assert_eq!(a.to_json()["match"], "normalized");
        for bad in [
            json!({"text": "x", "where": "y"}),
            json!({"text": ""}),
            json!({"text": "x", "occurrence": 0}),
            json!({"text": "x", "match": "fuzzy"}),
            json!({"text": "x", "paragraph": "nope"}),
            json!({}),
            json!(7),
        ] {
            assert!(Anchor::parse(&bad, "target").is_err(), "{bad}");
        }
    }

    #[test]
    fn snippets_mark_the_match() {
        assert_eq!(snippet("one two three four", 4, 7, 4), "one [[two]] thr...");
        assert_eq!(snippet("\u{e9}t\u{e9} x", 6, 7, 2), "...\u{e9} [[x]]");
    }
}
