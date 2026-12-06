//! Content controls a content op must not rewrite: those locked against
//! editing (`w:lock` contentLocked / sdtContentLocked) and those whose text
//! is the value of custom XML they are bound to (`w:dataBinding`).
//!
//! The dispatcher takes their text before a content op and compares after:
//! a locked control whose text changed refuses the op (`protected_content`,
//! as Word and `fill_control` refuse it); a bound control whose text changed
//! refuses it with `fill_control` as the fix, which changes the text and the
//! data together. A control removed whole with its paragraph or row is not
//! an edit of its content.

use crate::names::W;
use crate::read::structure::controls::{Control, Kind};
use crate::{refuse, unsupported, DocxEngine};
use lumeo_core::xmltree::NodeId;
use lumeo_core::{FixOption, RefusalKind, Result};
use serde_json::{json, Value};
use std::collections::BTreeSet;

pub(crate) struct Guarded {
    part: String,
    node: NodeId,
    text: String,
    control: Control,
}

/// Every locked or bound control of the document with its current text.
pub(crate) fn guarded(engine: &DocxEngine) -> Result<Vec<Guarded>> {
    let mut out = vec![];
    let mut parts = BTreeSet::new();
    for s in engine.stories()? {
        if !parts.insert(s.part.clone()) {
            continue;
        }
        let doc = engine.doc(&s.part)?;
        for n in doc.descendants(doc.document()) {
            if !doc.is(n, W, "sdt") {
                continue;
            }
            let control = Control::of(&doc, n);
            if control.content_locked() || control.binding.is_some() {
                out.push(Guarded {
                    part: s.part.clone(),
                    node: n,
                    text: control.text(&doc),
                    control,
                });
            }
        }
    }
    Ok(out)
}

/// The op field a refusal points at.
fn field_of(op: &Value) -> &'static str {
    [
        "target", "table", "after", "before", "at", "from", "original",
    ]
    .into_iter()
    .find(|k| op.get(*k).is_some())
    .unwrap_or("op")
}

/// After a content op: refuse it when it changed the text of a guarded control.
pub(crate) fn check(engine: &DocxEngine, before: Vec<Guarded>, op: &Value) -> Result<()> {
    for g in before {
        let doc = engine.doc(&g.part)?;
        if !doc.is_ancestor_or_self(doc.document(), g.node) {
            continue;
        }
        let now = Control::of(&doc, g.node).text(&doc);
        if now == g.text {
            continue;
        }
        let label = g.control.label();
        if g.control.content_locked() {
            // as set_cell and fill_control: refused unless acknowledged
            if op.get("acknowledge_protection") == Some(&Value::Bool(true)) {
                continue;
            }
            let mut with_ack = op.clone();
            with_ack["acknowledge_protection"] = json!(true);
            return Err(refuse(
                RefusalKind::ProtectedContent,
                format!(
                    "{label} is locked against editing its content (w:lock {}), and this edit changes its text. To write the change anyway and leave the lock as it is, send the op with \"acknowledge_protection\": true",
                    g.control.lock.as_deref().unwrap_or("contentLocked")
                ),
            )
            .at(field_of(op))
            .with_option(FixOption::ops(
                "Make the change anyway; the lock stays as it is",
                vec![with_ack],
            )));
        }
        let xpath = g
            .control
            .binding
            .as_ref()
            .map(|b| b.xpath.clone())
            .unwrap_or_default();
        let mut r = unsupported(format!(
            "{label} shows the value stored in custom XML at {xpath}; changing only its text would leave the text and the data out of step (Word shows the data again). fill_control changes both"
        ))
        .at(field_of(op));
        if matches!(g.control.kind, Kind::Text | Kind::RichText | Kind::ComboBox) {
            let mut fill = json!({"op": "fill_control", "value": now});
            match (&g.control.tag, &g.control.alias, &g.control.id) {
                (Some(t), _, _) => fill["tag"] = json!(t),
                (None, Some(a), _) => fill["title"] = json!(a),
                (None, None, Some(i)) => fill["control_id"] = json!(i),
                _ => {}
            }
            if g.control.tag.is_some() || g.control.alias.is_some() || g.control.id.is_some() {
                r = r.with_option(FixOption::ops(
                    "Fill the control with the new text (its data follows)",
                    vec![fill],
                ));
            }
        }
        return Err(r);
    }
    Ok(())
}
