//! `find`: where a text occurs, in every story unless told otherwise.
//!
//! Options (all optional):
//! - `story`: one story (`body`, `header1`, `footnote:3`...);
//! - `section`: a heading's text, the start of a paragraph or a paragraph id
//!   (what an anchor calls `in`);
//! - `match`: `normalized` (default: case, spacing, dash and quote variants
//!   are found too, but listed apart under `variants`; `count` and `matches`
//!   hold only the hits spelled exactly like the query, which is what an op
//!   with this text changes) or `exact`; `case_sensitive: true` is `exact`;
//! - `view`: `current` (default) or `original` (the text before the pending
//!   revisions, which includes deleted text);
//! - `limit`: hits to return (default 50).

use crate::anchor::{clip, snippet, Anchor};
use crate::model::View;
use crate::normalize::MatchMode;
use crate::{invalid, DocxEngine};
use lumeo_core::Result;
use serde_json::{json, Map, Value};

const KNOWN: [&str; 7] = [
    "story",
    "section",
    "match",
    "view",
    "limit",
    "case_sensitive",
    "in",
];

pub(crate) fn find(engine: &DocxEngine, query: &str, options: &Value) -> Result<Value> {
    if query.is_empty() {
        return Err(invalid("the search query is empty").at("query"));
    }
    let empty = Map::new();
    let opts = match options {
        Value::Null => &empty,
        Value::Object(m) => m,
        _ => return Err(invalid("find options must be a JSON object").at("options")),
    };
    if let Some(k) = opts.keys().find(|k| !KNOWN.contains(&k.as_str())) {
        return Err(invalid(format!(
            "unknown find option '{k}'; docx options: story, section, match, view, limit, case_sensitive"
        ))
        .at(format!("options.{k}")));
    }
    let text = |k: &str| -> Result<Option<&str>> {
        match opts.get(k) {
            None | Some(Value::Null) => Ok(None),
            Some(Value::String(s)) => Ok(Some(s.as_str())),
            Some(other) => Err(
                invalid(format!("options.{k} must be a string, got {other}"))
                    .at(format!("options.{k}")),
            ),
        }
    };
    let mut mode = match text("match")? {
        None => MatchMode::Normalized,
        Some(m) => MatchMode::parse(m).ok_or_else(|| {
            invalid(format!(
                "options.match must be \"exact\" or \"normalized\", not \"{m}\""
            ))
            .at("options.match")
        })?,
    };
    if opts.get("case_sensitive") == Some(&json!(true)) {
        mode = MatchMode::Exact;
    }
    let view = match text("view")? {
        None => View::Current,
        Some(v) => View::parse(v).ok_or_else(|| {
            invalid(format!(
                "options.view must be \"current\" or \"original\", not \"{v}\""
            ))
            .at("options.view")
        })?,
    };
    // `in` is the workbook option values|formulas|both: accepted, means nothing here
    let limit = opts
        .get("limit")
        .and_then(Value::as_u64)
        .map_or(50, |n| n as usize)
        .max(1);
    let anchor = Anchor {
        text: Some(query.to_string()),
        story: text("story")?.map(str::to_string),
        within: text("section")?.map(str::to_string).into_iter().collect(),
        paragraph: None,
        occurrence: None,
        mode,
    };
    let s = engine.search(&anchor, view, "options")?;
    // `matches` are what an op with this text changes (ops match exactly
    // unless told "normalized"); near-misses in case, spacing, dashes or
    // quotes are listed apart as `variants`, so a count is never inflated by
    // text an op would leave alone
    let spelled = |h: &crate::anchor::Hit| {
        let l = s.loaded(h);
        let para = l.model.paras[h.para].text(view);
        para[h.start..h.end] == *query
    };
    let (exact, near): (Vec<_>, Vec<_>) = if mode == MatchMode::Normalized {
        s.hits.iter().partition(|h| spelled(h))
    } else {
        (s.hits.iter().collect(), vec![])
    };
    let render = |h: &crate::anchor::Hit| {
        let l = s.loaded(h);
        let para = l.model.paras[h.para].text(view);
        let mut m = Map::new();
        m.insert("at".into(), json!(l.address(h.para)));
        if let Some(hd) = l.heading_of(h.para) {
            m.insert("section".into(), json!(clip(&hd.text, 50)));
        }
        if let Some(host) = &l.story.host {
            m.insert("in".into(), json!(host));
        }
        m.insert("context".into(), json!(snippet(&para, h.start, h.end, 40)));
        Value::Object(m)
    };
    let matches: Vec<Value> = exact.iter().take(limit).map(|h| render(h)).collect();
    let mut out = json!({"count": exact.len(), "matches": matches});
    if !near.is_empty() {
        let variants: Vec<Value> = near.iter().take(limit).map(|h| render(h)).collect();
        out["variants"] = json!(variants);
        out["variants_note"] = json!(
            "spelled differently (case, spacing, dashes or quotes): an op with this text leaves them as they are; it changes one only with \"match\": \"normalized\""
        );
    }
    if view == View::Original {
        out["view"] = json!("original");
    }
    if exact.len() > limit || near.len() > limit {
        out["truncated"] = json!(true);
    }
    if s.hits.is_empty() && view == View::Current {
        // say so when the text exists only in what the pending revisions removed
        if let Ok(o) = engine.search(&anchor, View::Original, "options") {
            if !o.hits.is_empty() {
                out["note"] = json!(format!(
                    "not in the current text; {} match(es) in the original view (text that pending revisions delete)",
                    o.hits.len()
                ));
            }
        }
    }
    Ok(out)
}
