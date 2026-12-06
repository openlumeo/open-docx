//! The outline: a map of the document that fits a token budget.
//!
//! It holds the stories, the heading tree and, for every read target that
//! has a `summary` (see `read/mod.rs`), that target's summary under its
//! name. A new listing target therefore shows up here without touching this
//! file. When the whole outline does not fit, the longest lists are cut
//! first (each cut says how many entries it left out), then whole sections.

use crate::read::{content, package, targets, ReadCtx};
use crate::{invalid, DocxEngine};
use lumeo_core::{FixOption, Result};
use serde_json::{json, Map, Value};

fn tokens(v: &Value) -> usize {
    serde_json::to_string(v).map_or(0, |s| s.len()).div_ceil(4)
}

/// The longest array in the outline (top-level, or `items` of a section).
fn longest_list(o: &Map<String, Value>) -> Option<(String, Option<&'static str>, usize)> {
    let mut best: Option<(String, Option<&'static str>, usize)> = None;
    let mut consider = |key: &str, inner: Option<&'static str>, v: &Value| {
        if let Some(a) = v.as_array().filter(|a| !a.is_empty()) {
            let size = serde_json::to_string(a).map_or(0, |s| s.len());
            if best.as_ref().is_none_or(|b| size > b.2) {
                best = Some((key.to_string(), inner, size));
            }
        }
    };
    for (k, v) in o {
        consider(k, None, v);
        if let Some(items) = v.get("items") {
            consider(k, Some("items"), items);
        }
    }
    best
}

/// The comment stories as one entry with their count, where the first one
/// was: their text is in the outline's `comments` summary, and listing each
/// one again would spend the budget twice on the same words.
fn comments_once(mut stories: Vec<Value>) -> Vec<Value> {
    let is_comment = |s: &Value| {
        s["name"]
            .as_str()
            .is_some_and(|n| n.starts_with("comment:"))
    };
    let Some(first) = stories.iter().position(is_comment) else {
        return stories;
    };
    let count = stories.iter().filter(|s| is_comment(s)).count();
    stories.retain(|s| !is_comment(s));
    stories.insert(first, json!({"name": "comment:ID", "count": count}));
    stories
}

pub(crate) fn outline(engine: &DocxEngine, budget_tokens: usize) -> Result<Value> {
    let ctx = ReadCtx::new(engine)?;
    let mut o = Map::new();
    o.insert("format".into(), json!("docx"));
    o.insert(
        "stories".into(),
        Value::Array(comments_once(package::stories(&ctx)?)),
    );
    let headings = content::headings(&ctx);
    if !headings.is_empty() {
        o.insert("headings".into(), Value::Array(headings));
    }
    for t in targets() {
        let Some(summary) = t.summary else { continue };
        let items = (t.list)(&ctx)?;
        if !items.is_empty() {
            o.insert(t.name.into(), summary(&items));
        }
    }
    if let Some(p) = engine.protection()? {
        o.insert("protection".into(), p.to_json());
    }
    if engine.track_revisions_on()? {
        o.insert("track_revisions".into(), json!(true));
    }
    if engine.update_fields_on_open()? {
        o.insert("update_fields_on_open".into(), json!(true));
    }
    o.insert(
        "hint".into(),
        json!("read FILE body | p4-p9 | section:HEADING | t1 | header1 | comments | revisions | ...; find FILE TEXT; paragraph ids (pN) are per story"),
    );

    let fits = |o: &Map<String, Value>| tokens(&Value::Object(o.clone())) <= budget_tokens;
    let mut cut = false;
    while !fits(&o) {
        let Some((key, inner, _)) = longest_list(&o) else {
            break;
        };
        cut = true;
        let slot = match inner {
            Some(i) => &mut o[&key][i],
            None => &mut o[&key],
        };
        let list = slot.as_array_mut().expect("longest_list returns arrays");
        let keep = list.len() / 2;
        let dropped = list.len() - keep;
        list.truncate(keep);
        let more_key = match inner {
            Some(_) => "items_omitted".to_string(),
            None => format!("{key}_omitted"),
        };
        let holder: &mut Map<String, Value> = match inner {
            Some(_) => o[&key].as_object_mut().expect("sections are objects"),
            None => &mut o,
        };
        let before = holder.get(&more_key).and_then(Value::as_u64).unwrap_or(0);
        holder.insert(more_key, json!(before + dropped as u64));
        o.insert("truncated".into(), json!(true));
    }
    // still too large: drop whole sections, last first, keeping the essentials
    let droppable: Vec<String> = o
        .keys()
        .filter(|k| {
            !matches!(
                k.as_str(),
                "format" | "stories" | "stories_omitted" | "truncated"
            )
        })
        .cloned()
        .collect();
    for k in droppable.iter().rev() {
        if fits(&o) {
            break;
        }
        cut = true;
        o.remove(k);
        o.insert("truncated".into(), json!(true));
    }
    if !fits(&o) {
        let minimal = json!({"format": "docx", "truncated": true});
        if tokens(&minimal) > budget_tokens {
            return Err(invalid(format!(
                "a budget of {budget_tokens} tokens is too small for any outline; use at least 200"
            ))
            .at("budget")
            .with_option(FixOption::call(
                "Ask again with a larger budget",
                json!({"tool": "outline", "budget": 2000}),
            )));
        }
        return Ok(minimal);
    }
    let _ = cut;
    Ok(Value::Object(o))
}
