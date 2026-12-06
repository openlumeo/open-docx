//! `set_protection`: Word's Restrict Editing.

use super::{EditKind, OpCtx, OpSpec};
use crate::names::W;
use crate::protection::MODES;
use crate::{invalid, refuse, unsupported, DocxEngine};
use lumeo_core::{FixOption, RefusalKind, Result};
use serde_json::{json, Value};

pub(super) const OPS: &[OpSpec] = &[OpSpec {
    name: "set_protection",
    required: &["mode"],
    optional: &["enforce"],
    kind: EditKind::Settings,
    run: set_protection,
    example: r#"{"op":"set_protection","mode":"trackedChanges","enforce":true}"#,
    note: "Restrict Editing. mode: trackedChanges (every edit is recorded as a revision), comments (comments only), forms (form fields and content controls only), readOnly, or none. enforce (default true; false for mode none) switches the restriction on. mode none with enforce false removes the restriction. A restriction stored with a password is changed only with \"acknowledge_protection\": true; the password is kept unless the restriction is removed.",
}];

/// Children of `w:settings` that come before `w:documentProtection`.
const BEFORE: &[&str] = &[
    "writeProtection",
    "view",
    "zoom",
    "removePersonalInformation",
    "removeDateAndTime",
    "doNotDisplayPageBoundaries",
    "displayBackgroundShape",
    "printPostScriptOverText",
    "printFractionalCharacterWidth",
    "printFormsData",
    "embedTrueTypeFonts",
    "embedSystemFonts",
    "saveSubsetFonts",
    "saveFormsData",
    "mirrorMargins",
    "alignBordersAndEdges",
    "bordersDoNotSurroundHeader",
    "bordersDoNotSurroundFooter",
    "gutterAtTop",
    "hideSpellingErrors",
    "hideGrammaticalErrors",
    "activeWritingStyle",
    "proofState",
    "formsDesign",
    "attachedTemplate",
    "linkStyles",
    "stylePaneFormatFilter",
    "stylePaneSortMethod",
    "documentType",
    "mailMerge",
    "revisionView",
    "trackRevisions",
    "doNotTrackMoves",
    "doNotTrackFormatting",
];

fn set_protection(engine: &mut DocxEngine, op: &Value, ctx: &mut OpCtx) -> Result<()> {
    let mode = op["mode"]
        .as_str()
        .filter(|m| MODES.contains(m))
        .ok_or_else(|| {
            invalid(format!(
                "\"mode\" must be one of {}, got {}",
                MODES.join(", "),
                op["mode"]
            ))
            .at("mode")
        })?;
    let enforce = match op.get("enforce") {
        None | Some(Value::Null) => mode != "none",
        Some(Value::Bool(b)) => *b,
        Some(other) => {
            return Err(
                invalid(format!("\"enforce\" must be true or false, got {other}")).at("enforce"),
            )
        }
    };
    let Some((part, node)) = engine.protection_node()? else {
        return Err(unsupported(
            "the document has no settings part (word/settings.xml), where the editing restriction is stored",
        ));
    };
    let before = engine.protection()?;
    if before.as_ref().is_some_and(|p| p.has_password)
        && op.get("acknowledge_protection") != Some(&json!(true))
    {
        let mut ack = op.clone();
        ack["acknowledge_protection"] = json!(true);
        return Err(refuse(
            RefusalKind::ProtectedContent,
            "the current restriction is stored with a password, which cannot be checked here. To change it anyway send the op with \"acknowledge_protection\": true",
        )
        .at("documentProtection")
        .with_option(FixOption::ops("Change the restriction anyway", vec![ack])));
    }
    let remove = mode == "none" && !enforce;
    let same = match &before {
        Some(p) => !remove && p.mode == mode && p.enforced == enforce,
        None => remove,
    };
    if same {
        return Err(invalid(match &before {
            Some(_) => format!(
                "the document already has mode {mode} with enforcement {}",
                if enforce { "on" } else { "off" }
            ),
            None => "the document has no editing restriction to remove".to_string(),
        })
        .at("mode"));
    }
    let doc = engine.doc_mut(&part)?;
    let root = doc.root();
    match (node, remove) {
        (Some(n), true) => doc.detach(n),
        (Some(n), false) => {
            doc.set_attr(n, W, "edit", "w", mode);
            doc.set_attr(n, W, "enforcement", "w", if enforce { "1" } else { "0" });
        }
        (None, _) => {
            let n = doc.new_element(root, W, "documentProtection", "w");
            doc.set_attr(n, W, "edit", "w", mode);
            doc.set_attr(n, W, "enforcement", "w", if enforce { "1" } else { "0" });
            let last_before = doc
                .elements(root)
                .rfind(|&c| doc.ns(c) == W && BEFORE.contains(&doc.local(c)));
            match last_before {
                Some(b) => doc.insert_after(b, n),
                None => doc.insert(root, 0, n),
            }
        }
    }
    ctx.requested(
        "settings/documentProtection",
        "protection",
        before.map(|p| {
            json!(format!(
                "{} ({})",
                p.mode,
                if p.enforced {
                    "enforced"
                } else {
                    "not enforced"
                }
            ))
        }),
        (!remove).then(|| {
            json!(format!(
                "{mode} ({})",
                if enforce { "enforced" } else { "not enforced" }
            ))
        }),
    );
    Ok(())
}
