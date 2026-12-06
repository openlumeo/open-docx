//! Tracked changes: who, when, revision ids and the wrapper elements.
//!
//! An op is tracked when it carries `"track": {"author": "...", "date":
//! "2026-07-13T09:00:00Z"}`. The date is optional; when it is left out no
//! `w:date` is written (the engine never reads the clock, so the same ops on
//! the same file always give the same bytes).
//!
//! Revision ids (`w:id` on `w:ins`, `w:del`, the move and property-change
//! elements) are unique across the whole document: [`DocxEngine::next_revision_id`]
//! hands out ids above every id already used in any story part.

use crate::names::W;
use crate::story::live_descendants;
use crate::{invalid, DocxEngine};
use lumeo_core::xmltree::{NodeId, XmlDoc};
use lumeo_core::Result;
use serde_json::Value;

/// Elements that carry a revision id.
pub const REVISION_ELEMENTS: &[&str] = &[
    "ins",
    "del",
    "moveFrom",
    "moveTo",
    "rPrChange",
    "pPrChange",
    "sectPrChange",
    "tblPrChange",
    "tblPrExChange",
    "trPrChange",
    "tcPrChange",
    "tblGridChange",
    "numberingChange",
    "cellIns",
    "cellDel",
    "cellMerge",
    "moveFromRangeStart",
    "moveToRangeStart",
    "customXmlInsRangeStart",
    "customXmlDelRangeStart",
    "customXmlMoveFromRangeStart",
    "customXmlMoveToRangeStart",
];

/// True for an element that records a tracked change and has its own id.
pub fn is_revision(doc: &XmlDoc, id: NodeId) -> bool {
    doc.ns(id) == W && REVISION_ELEMENTS.contains(&doc.local(id))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Track {
    pub author: String,
    pub date: Option<String>,
    /// `"separate_revision": true`: record the edit as a revision of its own
    /// even inside a pending insertion by the same author, which Word would
    /// edit in place. Only on request, never by default.
    pub separate: bool,
}

fn valid_date(s: &str) -> bool {
    // 2026-07-13T09:00:00Z
    let b = s.as_bytes();
    b.len() == 20
        && b.iter().enumerate().all(|(i, &c)| match i {
            4 | 7 => c == b'-',
            10 => c == b'T',
            13 | 16 => c == b':',
            19 => c == b'Z',
            _ => c.is_ascii_digit(),
        })
        && (1..=12).contains(&s[5..7].parse::<u32>().unwrap_or(0))
        && (1..=31).contains(&s[8..10].parse::<u32>().unwrap_or(0))
        && s[11..13].parse::<u32>().unwrap_or(99) < 24
        && s[14..16].parse::<u32>().unwrap_or(99) < 60
        && s[17..19].parse::<u32>().unwrap_or(99) < 61
}

impl Track {
    /// The `track` field of an op: absent or `false` is untracked.
    pub fn parse(op: &Value) -> Result<Option<Track>> {
        let t = match op.get("track") {
            None | Some(Value::Null) | Some(Value::Bool(false)) => return Ok(None),
            Some(Value::Object(m)) => m,
            Some(_) => {
                return Err(invalid(
                    "\"track\" must be an object: {\"author\": \"Name\", \"date\": \"2026-07-13T09:00:00Z\"} (date optional)",
                )
                .at("track"))
            }
        };
        if let Some(k) = t
            .keys()
            .find(|k| !matches!(k.as_str(), "author" | "date" | "separate_revision"))
        {
            return Err(invalid(format!(
                "unknown field '{k}' in \"track\"; it takes author, date and separate_revision"
            ))
            .at(format!("track.{k}")));
        }
        let separate = match t.get("separate_revision") {
            None | Some(Value::Null) => false,
            Some(Value::Bool(b)) => *b,
            Some(other) => {
                return Err(invalid(format!(
                    "track.separate_revision must be true or false, got {other}"
                ))
                .at("track.separate_revision"))
            }
        };
        let author = t
            .get("author")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|a| !a.is_empty())
            .ok_or_else(|| {
                invalid("\"track\" needs an author: {\"author\": \"Name\"}").at("track.author")
            })?;
        let date = match t.get("date") {
            None | Some(Value::Null) => None,
            Some(Value::String(d)) if valid_date(d) => Some(d.clone()),
            Some(other) => {
                return Err(invalid(format!(
                    "track.date must be a UTC time like \"2026-07-13T09:00:00Z\", got {other}"
                ))
                .at("track.date"))
            }
        };
        Ok(Some(Track {
            author: author.to_string(),
            date,
            separate,
        }))
    }
}

/// Author of a revision element.
pub fn author_of(doc: &XmlDoc, rev: NodeId) -> String {
    doc.attr(rev, W, "author").unwrap_or_default()
}

/// A new, detached `w:ins` / `w:del` (or any revision element) for `track`.
pub fn new_revision(
    doc: &mut XmlDoc,
    context: NodeId,
    local: &str,
    id: u64,
    track: &Track,
) -> NodeId {
    let n = doc.new_element(context, W, local, "w");
    doc.set_attr(n, W, "id", "w", &id.to_string());
    doc.set_attr(n, W, "author", "w", &track.author);
    if let Some(d) = &track.date {
        doc.set_attr(n, W, "date", "w", d);
    }
    n
}

/// Turn the text of a run into deleted text: `w:t` becomes `w:delText` and
/// `w:instrText` becomes `w:delInstrText`. The run must then sit in a `w:del`.
pub fn mark_run_deleted(doc: &mut XmlDoc, run: NodeId) {
    let kids: Vec<NodeId> = doc.elements(run).collect();
    for k in kids {
        if doc.is(k, W, "t") {
            doc.rename_local(k, "delText");
        } else if doc.is(k, W, "instrText") {
            doc.rename_local(k, "delInstrText");
        }
    }
}

impl DocxEngine {
    /// A revision id no element of the document uses yet.
    pub fn next_revision_id(&mut self) -> Result<u64> {
        let next = match self.next_revision_id {
            Some(n) => n,
            None => {
                let mut max: u64 = 0;
                let mut parts: Vec<String> = self.stories()?.into_iter().map(|s| s.part).collect();
                parts.sort();
                parts.dedup();
                for part in parts {
                    let doc = self.doc(&part)?;
                    for n in live_descendants(&doc, doc.document()) {
                        if is_revision(&doc, n) {
                            // ids beyond a 32-bit integer are not Word's: they
                            // cannot collide with the small ids written here
                            if let Some(id) = doc
                                .attr(n, W, "id")
                                .and_then(|v| v.parse::<u64>().ok())
                                .filter(|&v| v <= i32::MAX as u64)
                            {
                                max = max.max(id);
                            }
                        }
                    }
                }
                max + 1
            }
        };
        self.next_revision_id = Some(next + 1);
        Ok(next)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn track_is_parsed_strictly() {
        assert_eq!(Track::parse(&json!({})).unwrap(), None);
        let t = Track::parse(&json!({"track": {"author": " A ", "date": "2026-07-13T09:00:00Z"}}))
            .unwrap()
            .unwrap();
        assert_eq!(t.author, "A");
        assert_eq!(t.date.as_deref(), Some("2026-07-13T09:00:00Z"));
        assert!(!t.separate);
        let t = Track::parse(&json!({"track": {"author": "A", "separate_revision": true}}))
            .unwrap()
            .unwrap();
        assert!(t.separate);
        for bad in [
            json!({"track": true}),
            json!({"track": {"author": ""}}),
            json!({"track": {"author": "A", "date": "2026-07-13"}}),
            json!({"track": {"author": "A", "date": "2026-13-13T09:00:00Z"}}),
            json!({"track": {"author": "A", "when": "x"}}),
            json!({"track": {"author": "A", "separate_revision": "yes"}}),
        ] {
            assert!(Track::parse(&bad).is_err(), "{bad}");
        }
    }
}
