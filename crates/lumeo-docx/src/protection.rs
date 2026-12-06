//! Restrict Editing (`w:documentProtection` in the settings part) and the
//! guard every op passes before it runs.
//!
//! What an enforced restriction allows, as in Word:
//!
//! | `w:edit`         | content edit     | tracked content edit | comments | settings |
//! |------------------|------------------|----------------------|----------|----------|
//! | `trackedChanges` | refused          | allowed              | allowed  | allowed  |
//! | `comments`       | refused          | refused              | allowed  | allowed  |
//! | `forms`          | refused          | refused              | refused  | allowed  |
//! | `readOnly`       | refused          | refused              | refused  | allowed  |
//!
//! A refused op can be sent again with `"acknowledge_protection": true`: the
//! edit is then written and the protection itself is left as it is.

use crate::names::W;
use crate::ops::EditKind;
use crate::{refuse, DocxEngine};
use lumeo_core::xmltree::NodeId;
use lumeo_core::{FixOption, RefusalKind, Result};
use serde_json::{json, Value};

pub const MODES: &[&str] = &["trackedChanges", "comments", "forms", "readOnly", "none"];

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Protection {
    /// `w:edit`: trackedChanges, comments, forms, readOnly or none.
    pub mode: String,
    pub enforced: bool,
    /// A password hash is stored with the restriction.
    pub has_password: bool,
    /// `w:formatting`: formatting is restricted to a set of styles.
    pub formatting: bool,
}

impl Protection {
    pub fn to_json(&self) -> Value {
        json!({
            "mode": self.mode,
            "enforced": self.enforced,
            "password": self.has_password,
            "formatting_restricted": self.formatting,
        })
    }
}

fn on(v: Option<String>) -> bool {
    matches!(v.as_deref(), Some("1" | "true" | "on"))
}

impl DocxEngine {
    /// The settings part and its `w:documentProtection`, if any.
    pub(crate) fn protection_node(&self) -> Result<Option<(String, Option<NodeId>)>> {
        let Some(part) = self.main_related("settings") else {
            return Ok(None);
        };
        let doc = self.doc(&part)?;
        let node = doc.child(doc.root(), W, "documentProtection");
        Ok(Some((part, node)))
    }

    /// The document's editing restriction (`None`: no `w:documentProtection`).
    pub fn protection(&self) -> Result<Option<Protection>> {
        let Some((part, Some(node))) = self.protection_node()? else {
            return Ok(None);
        };
        let doc = self.doc(&part)?;
        let has = |local: &str| doc.attr(node, W, local).is_some();
        Ok(Some(Protection {
            mode: doc.attr(node, W, "edit").unwrap_or_else(|| "none".into()),
            enforced: on(doc.attr(node, W, "enforcement")),
            has_password: has("hash") || has("hashValue") || has("cryptProviderType"),
            formatting: on(doc.attr(node, W, "formatting")),
        }))
    }

    /// `w:trackRevisions` is on: Word records every edit as a revision.
    pub fn track_revisions_on(&self) -> Result<bool> {
        let Some(part) = self.main_related("settings") else {
            return Ok(false);
        };
        let doc = self.doc(&part)?;
        Ok(doc.child(doc.root(), W, "trackRevisions").is_some_and(|n| {
            !matches!(
                doc.attr(n, W, "val").as_deref(),
                Some("0" | "false" | "off")
            )
        }))
    }

    /// `w:updateFields` is on: Word updates every field when the file opens.
    pub fn update_fields_on_open(&self) -> Result<bool> {
        let Some(part) = self.main_related("settings") else {
            return Ok(false);
        };
        let doc = self.doc(&part)?;
        Ok(doc.child(doc.root(), W, "updateFields").is_some_and(|n| {
            !matches!(
                doc.attr(n, W, "val").as_deref(),
                Some("0" | "false" | "off")
            )
        }))
    }

    /// Refuse an op the document's enforced restriction does not allow,
    /// unless the op carries `"acknowledge_protection": true`.
    pub(crate) fn guard(
        &self,
        op: &Value,
        kind: EditKind,
        tracked: bool,
        can_track: bool,
    ) -> Result<()> {
        let ack = match op.get("acknowledge_protection") {
            None | Some(Value::Null) => false,
            Some(Value::Bool(b)) => *b,
            Some(other) => {
                return Err(crate::invalid(format!(
                    "\"acknowledge_protection\" must be true or false, got {other}"
                ))
                .at("acknowledge_protection"))
            }
        };
        let Some(p) = self.protection()?.filter(|p| p.enforced) else {
            return Ok(());
        };
        let allowed = match (p.mode.as_str(), kind) {
            (_, EditKind::Settings) | ("none", _) => true,
            ("trackedChanges", EditKind::Content) => tracked,
            ("trackedChanges", EditKind::Comment) => true,
            ("trackedChanges", EditKind::Review) => false,
            ("comments", EditKind::Comment) => true,
            // Word lets a reviewer edit comments themselves under a
            // comments-only restriction: a content op aimed only at comment
            // stories is a comment edit
            ("comments", EditKind::Content) => only_comment_stories(op),
            ("forms", EditKind::FormFill) => true,
            _ => false,
        };
        if allowed || ack {
            return Ok(());
        }
        let what = match p.mode.as_str() {
            "trackedChanges" if kind == EditKind::Review => {
                "the document enforces tracked changes: accepting or rejecting revisions is not allowed while the restriction is on".to_string()
            }
            "trackedChanges" if can_track => {
                "the document enforces tracked changes (Restrict Editing): an edit must be recorded as a revision. Add \"track\": {\"author\": \"Name\", \"date\": \"2026-07-13T09:00:00Z\"} to the op".to_string()
            }
            "trackedChanges" => {
                "the document enforces tracked changes (Restrict Editing) and this op cannot be recorded as a revision".to_string()
            }
            "comments" => "the document is restricted to comments: its content cannot be edited".to_string(),
            "forms" => "the document is restricted to filling in forms: only form fields and content controls can be changed".to_string(),
            "readOnly" => "the document is restricted to read only".to_string(),
            other => format!("the document enforces the '{other}' editing restriction"),
        };
        let mut with_ack = op.clone();
        with_ack["acknowledge_protection"] = json!(true);
        Err(refuse(
            RefusalKind::ProtectedContent,
            format!("{what}. Only if the user asked for this edit despite the restriction: send the op with \"acknowledge_protection\": true (the restriction stays as it is). Otherwise the restriction is the answer: leave this content as it is"),
        )
        .at("documentProtection")
        .with_option(FixOption::ops(
            "Only if the user asked for this edit despite the restriction: make it anyway (the restriction stays)",
            vec![with_ack],
        ))
        .with_option(FixOption::call(
            "See the restriction",
            json!({"tool": "read", "target": "protection"}),
        )))
    }
}

/// Every place a content op names (its anchors and addresses) is in a comment
/// story (`comment:N` / `comment:N/p2`, or an anchor with `"story": "comment:N"`),
/// and at least one is named. An op with no place, or one that may reach the
/// body (an anchor without a story, `all` over the document), is not.
fn only_comment_stories(op: &Value) -> bool {
    let in_comment = |s: &str| s.trim().starts_with("comment:");
    let mut named = 0;
    for key in ["target", "after", "before", "from", "to", "at"] {
        let Some(v) = op.get(key) else { continue };
        named += 1;
        let ok = match v {
            Value::String(s) => in_comment(s),
            Value::Object(m) => {
                m.get("story")
                    .and_then(Value::as_str)
                    .is_some_and(in_comment)
                    || m.get("paragraph")
                        .and_then(Value::as_str)
                        .is_some_and(in_comment)
            }
            _ => false,
        };
        if !ok {
            return false;
        }
    }
    named > 0
}
