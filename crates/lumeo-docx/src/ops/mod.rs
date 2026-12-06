//! The op table.
//!
//! Every op is an [`OpSpec`] in the `OPS` list of one feature file. To add an
//! op: write its function in the file of its feature area and add its
//! `OpSpec` to that file's `OPS`. Nothing else needs to change: the
//! dispatcher, `schema`, the field check and the CLI help read [`GROUPS`].
//!
//! | file            | feature area                                          |
//! |-----------------|-------------------------------------------------------|
//! | `text.rs`       | `replace_text`                                        |
//! | `paragraphs.rs` | `insert_paragraph`, `delete_paragraph`                |
//! | `links.rs`      | `set_hyperlink_target`                                |
//! | `protect.rs`    | `set_protection`                                      |
//! | `revisions.rs`  | `accept_revisions`, `reject_revisions`, `compare`     |
//! | `review.rs`     | comments, notes, fields, captions, cross-references   |
//! | `structure.rs`  | table cells, rows, columns and merges; list numbering; `fill_control`, `set_custom_xml`; `replace_image` (files in `structure/`) |
//! | `authoring.rs`  | `insert_blocks`, `insert_from`, headers and footers (files in `authoring/`) |
//!
//! What the dispatcher does for every op, so an op function does not:
//! - rejects unknown and missing fields (`invalid_op`);
//! - applies the document's editing restriction ([`DocxEngine::guard`]),
//!   after the op ran, so the op's own refusals come first;
//! - keeps the fallback copy of an edited text box in step with it;
//! - refuses a content op that rewrites a locked or data-bound content
//!   control (`locked.rs`);
//! - warns when an untracked content edit lands in a document that has
//!   Track Changes switched on;
//! - writes edited parts back to the package (in `DocxEngine::apply`).

mod authoring;
pub(crate) mod links;
mod locked;
mod paragraphs;
mod protect;
mod review;
mod revisions;
mod structure;
mod text;

use crate::story::StoryKind;
use crate::track::Track;
use crate::{invalid, unsupported, DocxEngine};
use lumeo_core::xmltree::NodeId;
use lumeo_core::{Cause, FixOption, ItemChange, Receipt, Result};
use serde_json::{json, Value};

/// What an op changes, for the editing-restriction guard.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EditKind {
    /// Document content. Under a tracked-changes restriction it must be tracked.
    Content,
    /// Adds, answers, resolves or removes comments.
    Comment,
    /// Fills a form field or content control.
    FormFill,
    /// Accepts or rejects revisions.
    Review,
    /// Document settings, including the restriction itself.
    Settings,
}

pub struct OpSpec {
    pub name: &'static str,
    pub required: &'static [&'static str],
    /// Optional fields. List `"track"` here if the op can be tracked.
    pub optional: &'static [&'static str],
    pub kind: EditKind,
    pub run: fn(&mut DocxEngine, &Value, &mut OpCtx) -> Result<()>,
    /// One example op as JSON text (shown by `schema`).
    pub example: &'static str,
    /// The op's rules in a sentence or two, written for a model.
    pub note: &'static str,
}

/// Every op group. Each feature file owns one entry.
const GROUPS: &[&[OpSpec]] = &[
    text::OPS,
    paragraphs::OPS,
    links::OPS,
    protect::OPS,
    revisions::OPS,
    review::OPS,
    structure::OPS,
    authoring::OPS,
];

/// Fields every op takes besides its own.
const COMMON: &[&str] = &["op", "id", "acknowledge_protection"];

fn specs() -> impl Iterator<Item = &'static OpSpec> {
    GROUPS.iter().flat_map(|g| g.iter())
}

/// What an op function reports through.
pub struct OpCtx<'a> {
    /// Index of the op in the submitted list.
    pub index: usize,
    pub receipt: &'a mut Receipt,
}

impl OpCtx<'_> {
    fn item(
        &mut self,
        location: String,
        what: &str,
        before: Option<Value>,
        after: Option<Value>,
        cause: Cause,
    ) {
        self.receipt.items.push(ItemChange {
            location,
            what: what.to_string(),
            before,
            after,
            cause,
            op: Some(self.index),
        });
    }
    /// A change the op was asked to make.
    pub fn requested(
        &mut self,
        location: impl Into<String>,
        what: &str,
        before: Option<Value>,
        after: Option<Value>,
    ) {
        self.item(location.into(), what, before, after, Cause::Requested);
    }
    /// A change that follows from the requested one and deserves a look.
    pub fn side_effect(
        &mut self,
        location: impl Into<String>,
        what: &str,
        before: Option<Value>,
        after: Option<Value>,
    ) {
        self.item(location.into(), what, before, after, Cause::SideEffect);
    }
    /// Ids that now name something else (paragraphs after an insertion).
    pub fn shifted(
        &mut self,
        location: impl Into<String>,
        what: &str,
        before: Option<Value>,
        after: Option<Value>,
    ) {
        self.item(location.into(), what, before, after, Cause::Shifted);
    }
    pub fn warn(&mut self, message: impl Into<String>) {
        let m = message.into();
        if !self.receipt.warnings.contains(&m) {
            self.receipt.warnings.push(m);
        }
    }
}

fn distance(a: &str, b: &str) -> usize {
    let (a, b): (Vec<char>, Vec<char>) = (a.chars().collect(), b.chars().collect());
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for i in 1..=a.len() {
        let mut prev = row[0];
        row[0] = i;
        for j in 1..=b.len() {
            let cur = row[j];
            row[j] = (prev + usize::from(a[i - 1] != b[j - 1]))
                .min(row[j] + 1)
                .min(row[j - 1] + 1);
            prev = cur;
        }
    }
    row[b.len()]
}

fn example_of(spec: &OpSpec) -> Value {
    serde_json::from_str(spec.example).unwrap_or_else(|_| json!({"op": spec.name}))
}

fn check_fields(op: &Value) -> Result<&'static OpSpec> {
    let names = || specs().map(|s| s.name).collect::<Vec<_>>().join(", ");
    let obj = op.as_object().ok_or_else(|| {
        invalid("each op must be a JSON object like {\"op\": \"replace_text\", ...}")
    })?;
    let name = obj
        .get("op")
        .and_then(Value::as_str)
        .ok_or_else(|| invalid(format!("missing \"op\"; docx ops: {}", names())))?;
    let Some(spec) = specs().find(|s| s.name == name) else {
        let typed = name.to_ascii_lowercase().replace('-', "_");
        let near = specs()
            .map(|s| (distance(&typed, s.name), s))
            .filter(|(d, s)| *d <= 3 && d * 3 <= s.name.len())
            .min_by_key(|(d, _)| *d);
        return Err(match near {
            Some((_, s)) => {
                let fits = obj.keys().all(|k| {
                    COMMON.contains(&k.as_str())
                        || s.required.contains(&k.as_str())
                        || s.optional.contains(&k.as_str())
                });
                let mut r = invalid(format!("unknown op '{name}'. Did you mean '{}'?", s.name));
                if fits {
                    let mut fixed = op.clone();
                    fixed["op"] = json!(s.name);
                    r = r.with_option(FixOption::ops(format!("Use op '{}'", s.name), vec![fixed]));
                }
                r
            }
            None => invalid(format!("unknown op '{name}'. docx ops: {}", names())),
        }
        .at("op"));
    };
    let fields = || {
        spec.required
            .iter()
            .map(|f| f.to_string())
            .chain(spec.optional.iter().map(|f| format!("{f}?")))
            .collect::<Vec<_>>()
            .join(", ")
    };
    for k in obj.keys() {
        let k = k.as_str();
        if !(COMMON.contains(&k) || spec.required.contains(&k) || spec.optional.contains(&k)) {
            return Err(invalid(format!(
                "unknown field '{k}' for op '{name}'. Its fields: {}",
                fields()
            ))
            .at(k.to_string())
            .with_option(FixOption::call(
                format!("See op '{name}' with an example"),
                json!({"tool": "schema", "op": name}),
            )));
        }
    }
    for r in spec.required {
        if obj.get(*r).is_none_or(Value::is_null) {
            return Err(invalid(format!(
                "op '{name}' needs \"{r}\". Its fields: {}. Example: {}",
                fields(),
                example_of(spec)
            ))
            .at(r.to_string()));
        }
    }
    Ok(spec)
}

/// A text box and what its two copies held before the op.
struct BoxState {
    name: String,
    part: String,
    root: NodeId,
    mirror: NodeId,
    xml: String,
    in_sync: bool,
}

fn box_states(engine: &DocxEngine) -> Result<Vec<BoxState>> {
    let mut out = vec![];
    for s in engine.stories()? {
        let (StoryKind::TextBox, Some(mirror)) = (s.kind, s.mirror) else {
            continue;
        };
        let doc = engine.doc(&s.part)?;
        let xml = doc.inner_xml(s.root);
        out.push(BoxState {
            in_sync: xml == doc.inner_xml(mirror),
            name: s.name,
            part: s.part,
            root: s.root,
            mirror,
            xml,
        });
    }
    Ok(out)
}

/// After an op: copy the content of every text box the op changed into the
/// box's fallback copy, as Word does when it saves.
fn sync_text_boxes(engine: &mut DocxEngine, before: Vec<BoxState>, ctx: &mut OpCtx) -> Result<()> {
    for b in before {
        let doc = engine.doc(&b.part)?;
        let attached = |n: NodeId| doc.is_ancestor_or_self(doc.document(), n);
        if !attached(b.root) || !attached(b.mirror) || doc.inner_xml(b.root) == b.xml {
            continue;
        }
        if !b.in_sync {
            return Err(unsupported(format!(
                "{} is stored twice in the file (a drawing and a fallback copy for older readers) and the two copies already differed before this edit, so the fallback cannot be kept in step safely",
                b.name
            ))
            .at(b.name));
        }
        drop(doc);
        let doc = engine.doc_mut(&b.part)?;
        for old in doc.children(b.mirror).to_vec() {
            doc.detach(old);
        }
        for kid in doc.children(b.root).to_vec() {
            let copy = doc.deep_clone(kid);
            doc.append(b.mirror, copy);
        }
        ctx.side_effect(
            b.name,
            "text_box_fallback",
            None,
            Some(json!("fallback copy updated to match")),
        );
    }
    Ok(())
}

/// A character XML 1.0 cannot hold: C0 controls other than TAB, LF and CR,
/// and U+FFFE / U+FFFF. A part holding one is not XML (Word refuses the file).
fn not_xml_char(c: char) -> bool {
    (c < ' ' && !matches!(c, '\t' | '\n' | '\r')) || matches!(c, '\u{fffe}' | '\u{ffff}')
}

/// The path of the first string in `v` that holds a character XML cannot hold.
fn find_not_xml(v: &Value, path: &str) -> Option<String> {
    match v {
        Value::String(s) => s.chars().any(not_xml_char).then(|| path.to_string()),
        Value::Array(a) => a
            .iter()
            .enumerate()
            .find_map(|(i, x)| find_not_xml(x, &format!("{path}[{i}]"))),
        Value::Object(m) => m.iter().find_map(|(k, x)| {
            let p = if path.is_empty() {
                k.clone()
            } else {
                format!("{path}.{k}")
            };
            find_not_xml(x, &p)
        }),
        _ => None,
    }
}

fn strip_not_xml(v: &Value) -> Value {
    match v {
        Value::String(s) => Value::String(s.chars().filter(|&c| !not_xml_char(c)).collect()),
        Value::Array(a) => Value::Array(a.iter().map(strip_not_xml).collect()),
        Value::Object(m) => Value::Object(
            m.iter()
                .map(|(k, x)| (k.clone(), strip_not_xml(x)))
                .collect(),
        ),
        other => other.clone(),
    }
}

fn find_cr(v: &Value) -> bool {
    match v {
        Value::String(s) => s.contains('\r'),
        Value::Array(a) => a.iter().any(find_cr),
        Value::Object(m) => m.values().any(find_cr),
        _ => false,
    }
}

fn crlf_to_lf(v: &Value) -> Value {
    match v {
        Value::String(s) => Value::String(s.replace("\r\n", "\n").replace('\r', "\n")),
        Value::Array(a) => Value::Array(a.iter().map(crlf_to_lf).collect()),
        Value::Object(m) => {
            Value::Object(m.iter().map(|(k, x)| (k.clone(), crlf_to_lf(x))).collect())
        }
        other => other.clone(),
    }
}

/// Refuse an op whose strings hold a character XML 1.0 cannot hold, before
/// it can be written into a part.
fn check_xml_chars(op: &Value) -> Result<()> {
    let Some(path) = find_not_xml(op, "") else {
        return Ok(());
    };
    Err(invalid(format!(
        "\"{path}\" holds a control character (or U+FFFE / U+FFFF) that a Word file cannot store: XML allows only TAB, line feed and carriage return below U+0020. Remove it; for a line break use \\n, for a tab \\t"
    ))
    .at(path)
    .with_option(FixOption::ops(
        "The same op without those characters",
        vec![strip_not_xml(op)],
    )))
}

pub(crate) fn apply_op(
    engine: &mut DocxEngine,
    op: &Value,
    index: usize,
    receipt: &mut Receipt,
) -> Result<()> {
    let spec = check_fields(op)?;
    misplaced_fields(op, spec)?;
    check_xml_chars(op)?;
    // a carriage return cannot survive in XML text (readers turn CR LF and
    // CR into LF), and Word has no CR character in a run: a line break is
    // LF, as everywhere else in the ops
    let unix;
    let op = if find_cr(op) {
        unix = crlf_to_lf(op);
        &unix
    } else {
        op
    };
    let can_track = spec.optional.contains(&"track");
    let tracked = can_track && Track::parse(op)?.is_some();
    let boxes = box_states(engine)?;
    let controls = match spec.kind {
        EditKind::Content => Some(locked::guarded(engine)?),
        _ => None,
    };
    // comment ops keep the thread records themselves; any other op that
    // changes a comment story's paragraphs gets them re-keyed after it
    let comment_ids = match spec.kind {
        EditKind::Content => review::comment_paragraph_ids(engine)?,
        _ => vec![],
    };
    let mut ctx = OpCtx { index, receipt };
    // the op runs before the restriction is applied, so an op that is wrong
    // for another reason says so first, and the acknowledge_protection
    // option a restriction refusal offers is one that runs; a refusal
    // undoes the op (all ops apply or none)
    (spec.run)(engine, op, &mut ctx)?;
    review::sync_thread_keys(engine, &comment_ids, &mut ctx)?;
    engine.guard(op, spec.kind, tracked, can_track)?;
    if let Some(before) = controls {
        locked::check(engine, before, op)?;
    }
    sync_text_boxes(engine, boxes, &mut ctx)?;
    if spec.kind == EditKind::Content && !tracked && engine.track_revisions_on()? {
        ctx.warn(if can_track {
            "Track Changes is switched on in this document, but this edit was written without a revision record. Add \"track\": {\"author\": \"Name\", \"date\": \"...Z\"} to record it as a tracked change"
        } else {
            "Track Changes is switched on in this document; this op cannot be recorded as a revision, so the change was written directly"
        });
    }
    Ok(())
}

/// Every op with its required and optional field names (besides `op`, `id`
/// and `acknowledge_protection`).
pub fn op_fields() -> Vec<(&'static str, Vec<&'static str>, Vec<&'static str>)> {
    specs()
        .map(|s| (s.name, s.required.to_vec(), s.optional.to_vec()))
        .collect()
}

pub fn op_schema() -> Value {
    let ops: Vec<Value> = specs()
        .map(|s| {
            let mut e = example_of(s);
            e["note"] = json!(s.note);
            e
        })
        .collect();
    let lists: serde_json::Map<String, Value> = crate::read::targets()
        .map(|t| (t.name.to_string(), json!(t.about)))
        .collect();
    json!({
        "format": "docx",
        "editable": true,
        "ops": ops,
        "targets": {
            "address": ["p12", "p3-p9", "header1/p2", "footnote:3", "t2", "t2/r1/c3", "t2/r1/c3/p1"],
            "anchor": {"text": "words to find", "in": "Heading text | start of a paragraph | p12 | [list, narrowing]", "story": "body", "paragraph": "p12", "occurrence": 2, "match": "exact | normalized"},
            "stories": ["body", "headerN", "footerN", "footnote:ID", "endnote:ID", "comment:ID", "textbox:N"],
            "read": {
                "content": ["body (a story)", "p12", "p3-p9", "header1/p2", "section:HEADING TEXT", "t2", "t2/r1/c3", "original:TARGET (the text before the pending revisions)", "part:NAME"],
                "lists": lists,
            },
        },
        "common": {
            "id": "optional string; a retry with the same id is skipped",
            "track": "{\"author\": \"Name\", \"date\": \"2026-07-13T09:00:00Z\"} records the edit as a tracked change (date optional). Ops that list track? take it. \"separate_revision\": true in it records the edit as its own revision even inside the same author's pending insertion (default: refused, as Word edits its own insertion in place)",
            "acknowledge_protection": "true writes the edit although the document's editing restriction (Restrict Editing) does not allow it; the restriction itself is left unchanged",
        },
        "notes": (["? = optional. Every op takes id? and acknowledge_protection? (documents with Restrict Editing). An anchor is {\"text\": words, \"in\"?: heading text or start of a paragraph, \"story\"?, \"paragraph\"?: p12, \"occurrence\"?: n, \"match\"?: \"exact\"|\"normalized\"} or an address string (p12, header1/p2, t2/r1/c3); it must name exactly one place, else the refusal lists the candidates as ready-to-run ops. Text is matched against the current text: pending deletions are never matched or edited. One op with an example and its rules: ", lumeo_core::program(), " schema docx OP"].concat()),
    })
}

/// An op field written inside an anchor (`"target": {"text": "x", "all": true}`)
/// is refused with the op that has it in its place, ready to run.
fn misplaced_fields(op: &Value, spec: &OpSpec) -> Result<()> {
    const ANCHOR: [&str; 6] = ["text", "in", "story", "paragraph", "occurrence", "match"];
    for field in ["target", "after", "before", "from", "to"] {
        let Some(Value::Object(m)) = op.get(field) else {
            continue;
        };
        let moved: Vec<&String> = m
            .keys()
            .filter(|k| {
                !ANCHOR.contains(&k.as_str())
                    && (spec.optional.contains(&k.as_str()) || spec.required.contains(&k.as_str()))
                    && op.get(k.as_str()).is_none()
            })
            .collect();
        if moved.is_empty() {
            continue;
        }
        let mut fixed = op.clone();
        let mut anchor = m.clone();
        for k in &moved {
            if let Some(v) = anchor.remove(k.as_str()) {
                fixed[k.as_str()] = v;
            }
        }
        fixed[field] = Value::Object(anchor);
        let names: Vec<String> = moved.iter().map(|k| format!("\"{k}\"")).collect();
        return Err(invalid(format!(
            "{} belongs to the op, not inside \"{field}\" (an anchor takes {})",
            names.join(", "),
            ANCHOR.join(", ")
        ))
        .at(format!("{field}.{}", moved[0]))
        .with_option(FixOption::ops(
            "The same op with it in its place",
            vec![fixed],
        )));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_op_has_a_valid_example_that_passes_its_own_field_check() {
        let mut seen = std::collections::BTreeSet::new();
        for s in specs() {
            assert!(seen.insert(s.name), "duplicate op {}", s.name);
            let e: Value = serde_json::from_str(s.example)
                .unwrap_or_else(|err| panic!("{}: example is not JSON: {err}", s.name));
            assert_eq!(e["op"], s.name);
            assert!(std::ptr::eq(check_fields(&e).unwrap(), s), "{}", s.name);
            assert!(!s.note.is_empty());
            for f in s.required.iter().chain(s.optional) {
                assert!(!COMMON.contains(f), "{}: {f} is a common field", s.name);
            }
        }
    }

    #[test]
    fn unknown_ops_and_fields_are_refused_with_help() {
        let r = check_fields(&json!({"op": "replace_txt", "target": "a", "with": "b"}))
            .err()
            .unwrap();
        assert!(r.why.contains("replace_text"), "{}", r.why);
        assert_eq!(r.options[0].ops[0]["op"], "replace_text");
        let r =
            check_fields(&json!({"op": "replace_text", "target": "a", "with": "b", "colour": 1}))
                .err()
                .unwrap();
        assert!(r.why.contains("unknown field 'colour'"));
        let r = check_fields(&json!({"op": "replace_text", "target": "a"}))
            .err()
            .unwrap();
        assert!(r.why.contains("needs \"with\""));
        assert!(check_fields(&json!("x")).is_err());
        assert!(check_fields(&json!({"target": 1})).is_err());
    }
}
