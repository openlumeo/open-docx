//! Changes that save a model steps on Word files, found by reading where
//! models spent their steps in pilot runs: several op schemas in one call,
//! `read footnotes` / `read endnotes`, the update-fields setting in the
//! outline, an insert_field that writes only the field asked for, and an
//! unfilled form field shown as `"filled": false`.

#![cfg(feature = "docx")]

use serde_json::{json, Value};
use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};

fn run(args: &[&str], stdin: Option<&str>) -> (i32, Value) {
    let mut child = Command::new(env!("CARGO_BIN_EXE_lumeo-docx"))
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    match stdin {
        Some(s) => child.stdin.take().unwrap().write_all(s.as_bytes()).unwrap(),
        None => drop(child.stdin.take()),
    }
    let out = child.wait_with_output().unwrap();
    let stdout = String::from_utf8(out.stdout).unwrap();
    (
        out.status.code().unwrap(),
        serde_json::from_str(stdout.trim()).unwrap_or(Value::Null),
    )
}

/// A new document with a bookmark, a footnote and an endnote.
fn sample(dir: &Path) -> String {
    let path = dir.join("notes.docx").display().to_string();
    let ops = json!([
        {"op": "insert_blocks", "at": "end", "blocks": [
            {"type": "heading", "level": 1, "text": "Opening hours"},
            {"type": "paragraph", "runs": [
                {"text": "The reading room", "footnote": "Closed on public holidays."},
                {"text": " opens at nine", "endnote": "Summer hours differ."}
            ]},
            "See the room:"
        ]},
        {"op": "add_bookmark", "target": {"text": "reading room"}, "name": "Room"}
    ]);
    let (code, v) = run(&["new", &path, "-"], Some(&ops.to_string()));
    assert_eq!(code, 0, "{v}");
    path
}

#[test]
fn schema_shows_several_ops_in_one_call() {
    let (code, v) = run(&["schema", "docx", "insert_field", "add_bookmark"], None);
    assert_eq!(code, 0, "{v}");
    let ops: Vec<&str> = v
        .as_array()
        .expect("an array, one entry per op")
        .iter()
        .map(|o| o["op"].as_str().unwrap())
        .collect();
    assert_eq!(ops, ["insert_field", "add_bookmark"]);
    // without the format word, as for one op
    let (code, v) = run(&["schema", "insert_field", "add_bookmark"], None);
    assert_eq!(code, 0, "{v}");
    assert_eq!(v.as_array().map(|a| a.len()), Some(2));
    // one op is still a single object, as before
    let (_, v) = run(&["schema", "docx", "insert_field"], None);
    assert_eq!(v["op"], "insert_field");
    // an unknown op among several is refused by name
    let (code, v) = run(&["schema", "docx", "insert_field", "nope"], None);
    assert_eq!(code, 2, "{v}");
    assert!(v["refusal"]["why"].as_str().unwrap().contains("'nope'"));
}

#[test]
fn footnotes_and_endnotes_are_read_targets() {
    let dir = tempfile::tempdir().unwrap();
    let doc = sample(dir.path());
    let (code, all) = run(&["read", &doc, "notes", "--full"], None);
    assert_eq!(code, 0, "{all}");
    assert_eq!(all["total"], 2);
    for (target, kind) in [("footnotes", "footnote"), ("endnotes", "endnote")] {
        let (code, v) = run(&["read", &doc, target, "--full"], None);
        assert_eq!(code, 0, "{v}");
        let notes = v["notes"].as_array().unwrap();
        assert_eq!(notes.len(), 1, "{v}");
        assert_eq!(notes[0]["kind"], kind);
    }
}

#[test]
fn the_outline_shows_that_fields_update_on_open() {
    let dir = tempfile::tempdir().unwrap();
    let doc = sample(dir.path());
    let (_, before) = run(&["outline", &doc], None);
    assert!(before.get("update_fields_on_open").is_none(), "{before}");
    let out = dir.path().join("out.docx").display().to_string();
    let (code, v) = run(
        &[
            "apply",
            &doc,
            r#"[{"op":"update_fields_on_open"}]"#,
            "--out",
            &out,
        ],
        None,
    );
    assert_eq!(code, 0, "{v}");
    let (_, after) = run(&["outline", &out], None);
    assert_eq!(after["update_fields_on_open"], true, "{after}");
}

#[test]
fn insert_field_writes_the_field_asked_for_and_a_cross_reference_links() {
    let dir = tempfile::tempdir().unwrap();
    let doc = sample(dir.path());
    let out = dir.path().join("out.docx").display().to_string();
    let ops = json!([
        {"op": "insert_field", "field": "REF", "bookmark": "Room", "after": {"text": "See the room:"}, "text_before": " "},
        {"op": "insert_cross_reference", "to": "Room", "after": {"text": "opens at nine"}, "text_before": " "}
    ]);
    let (code, v) = run(&["apply", &doc, "-", "--out", &out], Some(&ops.to_string()));
    assert_eq!(code, 0, "{v}");
    let (_, fields) = run(&["read", &out, "fields", "--full"], None);
    let instrs: Vec<&str> = fields["fields"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| f["instr"].as_str().unwrap())
        .collect();
    // insert_field: a plain REF, as Word's Insert Field writes it
    assert!(instrs.contains(&"REF Room"), "{instrs:?}");
    // insert_cross_reference: Word's Cross-reference dialog links it
    assert!(instrs.contains(&"REF Room \\h"), "{instrs:?}");
}

#[test]
fn find_counts_what_an_op_matches_and_lists_near_variants_apart() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("terms.docx").display().to_string();
    let ops = json!([{"op": "insert_blocks", "at": "end", "blocks": [
        "Use the Member Desk for loans.",
        "The Member Desk opens at nine.",
        "Member desk staff answer the phone."
    ]}]);
    let (code, v) = run(&["new", &path, "-"], Some(&ops.to_string()));
    assert_eq!(code, 0, "{v}");
    // the default search: exact spellings counted, the case variant apart
    let (_, v) = run(&["find", &path, "Member Desk"], None);
    assert_eq!(v["count"], 2, "{v}");
    assert_eq!(v["matches"].as_array().unwrap().len(), 2);
    let variants = v["variants"].as_array().expect("variants listed");
    assert_eq!(variants.len(), 1);
    assert!(variants[0]["context"]
        .as_str()
        .unwrap()
        .contains("Member desk"));
    // and the count is what replace_text all changes
    let out = dir.path().join("out.docx").display().to_string();
    let (code, r) = run(
        &[
            "apply",
            &path,
            r#"[{"op":"replace_text","target":{"text":"Member Desk"},"with":"Help Desk","all":true}]"#,
            "--out",
            &out,
        ],
        None,
    );
    assert_eq!(code, 0, "{r}");
    let (_, after) = run(&["find", &out, "Member desk", "--match", "exact"], None);
    assert_eq!(
        after["count"], 1,
        "the case variant is left as it is: {after}"
    );
    // no exact match, only variants: the compact output keeps them
    let (_, v) = run(&["find", &path, "member desk"], None);
    assert_eq!(v["count"], 0, "{v}");
    assert_eq!(v["variants"].as_array().map(|a| a.len()), Some(3), "{v}");
}

#[test]
fn a_form_fill_lists_the_fields_still_unfilled() {
    let form = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/corpus/paper-evals/typed-content-control-fill--eval_fixture_03_structured_surfaces.docx")
        .display()
        .to_string();
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("out.docx").display().to_string();
    // one control left with its placeholder: named in a warning
    let (code, v) = run(
        &[
            "apply",
            &form,
            r#"[{"op":"fill_control","tag":"city-combo","value":"Lisbon"}]"#,
            "--out",
            &out,
        ],
        None,
    );
    assert_eq!(code, 0, "{v}");
    let w = v["warnings"].to_string();
    assert!(
        w.contains("still show their placeholder") && w.contains("client-placeholder"),
        "{v}"
    );
    // once it is filled, no such warning
    let (code, v) = run(
        &[
            "apply",
            &form,
            r#"[{"op":"fill_control","tag":"client-placeholder","value":"Ready"}]"#,
            "--out",
            &out,
        ],
        None,
    );
    assert_eq!(code, 0, "{v}");
    assert!(
        !v["warnings"]
            .to_string()
            .contains("still show their placeholder"),
        "{v}"
    );
    // an edit that fills no form says nothing about the form
    let (code, v) = run(
        &[
            "apply",
            &form,
            r#"[{"op":"set_protection","mode":"none"}]"#,
            "--out",
            &out,
        ],
        None,
    );
    assert_eq!(code, 0, "{v}");
    assert!(
        !v["warnings"]
            .to_string()
            .contains("still show their placeholder"),
        "{v}"
    );
}

#[test]
fn a_comments_only_restriction_allows_editing_comments_and_says_when_to_override() {
    // the fixture enforces Restrict Editing: comments only
    let doc = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/corpus/paper-evals/comment-thread-lifecycle--eval_fixture_02_edit_surgery.docx")
        .display()
        .to_string();
    let (_, p) = run(&["read", &doc, "protection", "--full"], None);
    assert_eq!(p["protection"][0]["mode"], "comments", "{p}");
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("out.docx").display().to_string();
    // a paragraph added to a comment is a comment edit, as in Word
    let (code, v) = run(
        &[
            "apply",
            &doc,
            r#"[{"op":"insert_paragraph","after":"comment:0/p1","text":"Weekend cover is separate."}]"#,
            "--out",
            &out,
        ],
        None,
    );
    assert_eq!(code, 0, "{v}");
    // the body is still protected, and the override says when it applies
    let (code, v) = run(
        &[
            "plan",
            &doc,
            r#"[{"op":"insert_paragraph","after":"p2","text":"x"}]"#,
        ],
        None,
    );
    assert_eq!(code, 2, "{v}");
    assert_eq!(v["refusal"]["kind"], "protected_content");
    assert!(
        v["refusal"]["why"]
            .as_str()
            .unwrap()
            .contains("Only if the user asked"),
        "{v}"
    );
}

#[test]
fn small_refusals_that_cost_steps_now_fix_themselves() {
    let dir = tempfile::tempdir().unwrap();
    // a new document has one place: insert_blocks without one goes there
    let fresh = dir.path().join("fresh.docx").display().to_string();
    let (code, v) = run(
        &[
            "new",
            &fresh,
            r#"[{"op":"insert_blocks","blocks":["Opening hours"]}]"#,
        ],
        None,
    );
    assert_eq!(code, 0, "{v}");
    // a document with content: refused, with both edges as ready ops
    let (code, v) = run(
        &[
            "plan",
            &fresh,
            r#"[{"op":"insert_blocks","blocks":["More"]}]"#,
        ],
        None,
    );
    assert_eq!(code, 2, "{v}");
    let opts = v["refusal"]["options"].as_array().unwrap();
    assert_eq!(opts[0]["ops"][0]["at"], "end", "{v}");
    // an op field inside the anchor: the refusal hands back the op with it in place
    let (code, v) = run(
        &[
            "plan",
            &fresh,
            r#"[{"op":"replace_text","target":{"text":"hours","all":true},"with":"times"}]"#,
        ],
        None,
    );
    assert_eq!(code, 2, "{v}");
    let fixed = &v["refusal"]["options"][0]["ops"][0];
    assert_eq!(fixed["all"], true, "{v}");
    assert!(fixed["target"].get("all").is_none(), "{v}");
    let (code, _) = run(&["plan", &fresh, &json!([fixed]).to_string()], None);
    assert_eq!(code, 0, "the offered op runs");
    // schema for a command name says it is a command
    let (code, v) = run(&["schema", "docx", "new"], None);
    assert_eq!(code, 2);
    assert!(
        v["refusal"]["why"]
            .as_str()
            .unwrap()
            .contains("is a command"),
        "{v}"
    );
    // comment initials are on the short listing
    let out = dir.path().join("c.docx").display().to_string();
    let (code, v) = run(
        &[
            "apply",
            &fresh,
            r#"[{"op":"add_comment","target":{"text":"hours"},"text":"Check","author":"Ivo Brandt","initials":"IB"}]"#,
            "--out",
            &out,
        ],
        None,
    );
    assert_eq!(code, 0, "{v}");
    let (_, v) = run(&["read", &out, "comments"], None);
    let shown = v.to_string();
    assert!(shown.contains("\"initials\":\"IB\""), "{v}");
}

#[test]
fn a_fill_names_other_fields_still_showing_the_value_it_replaced() {
    let form = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/corpus/paper-evals/data-bound-control-sync--bound-control-source.docx")
        .display()
        .to_string();
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("out.docx").display().to_string();
    // two fields show the same name: filling one names the other
    let (code, v) = run(
        &[
            "apply",
            &form,
            r#"[{"op":"fill_control","tag":"company-name","value":"Acme Ltd"}]"#,
            "--out",
            &out,
        ],
        None,
    );
    assert_eq!(code, 0, "{v}");
    let w = v["warnings"].to_string();
    assert!(
        w.contains("still shown by 1 other control") && w.contains("company-legal-name"),
        "{v}"
    );
    // both filled: nothing to say
    let (code, v) = run(
        &[
            "apply",
            &form,
            r#"[{"op":"fill_control","tag":"company-name","value":"Acme Ltd"},{"op":"fill_control","tag":"company-legal-name","value":"Acme Ltd"}]"#,
            "--out",
            &out,
        ],
        None,
    );
    assert_eq!(code, 0, "{v}");
    assert!(!v["warnings"].to_string().contains("still shown by"), "{v}");
}

#[test]
fn hidden_characters_are_written_as_visible_escapes() {
    let dir = tempfile::tempdir().unwrap();
    let doc = dir.path().join("nbsp.docx").display().to_string();
    let ops = json!([{"op": "insert_blocks", "at": "end", "blocks": ["Ring Main\u{a0}Office or the soft\u{ad}ware desk."]}]);
    let (code, v) = run(&["new", &doc, "-"], Some(&ops.to_string()));
    assert_eq!(code, 0, "{v}");
    let out = Command::new(env!("CARGO_BIN_EXE_lumeo-docx"))
        .args(["read", &doc, "p1"])
        .output()
        .unwrap();
    let raw = String::from_utf8(out.stdout).unwrap();
    // the output shows the escapes, not characters that look like a space or nothing
    assert!(
        raw.contains("Main\\u00a0Office") && raw.contains("soft\\u00adware"),
        "{raw}"
    );
    assert!(!raw.contains('\u{a0}') && !raw.contains('\u{ad}'), "{raw}");
    // and it is the same JSON value
    let v: Value = serde_json::from_str(raw.trim()).unwrap();
    assert_eq!(
        v["paragraphs"][0]["text"],
        "Ring Main\u{a0}Office or the soft\u{ad}ware desk."
    );
}

#[test]
fn read_data_lists_stored_values_the_controls_showing_them_and_repeats() {
    let form = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/corpus/paper-evals/data-bound-control-sync--bound-control-source.docx")
        .display()
        .to_string();
    let (code, v) = run(&["read", &form, "data", "--full"], None);
    assert_eq!(code, 0, "{v}");
    let items = v["data"].as_array().unwrap();
    let at = |path: &str| {
        items
            .iter()
            .find(|i| i["path"] == path)
            .unwrap_or_else(|| panic!("{path} in {v}"))
    };
    // each bound value names the control that shows it
    assert_eq!(at("/root/name")["shown_by"][0]["tag"], "company-name");
    assert_eq!(
        at("/root/client/@name")["shown_by"][0]["tag"],
        "company-legal-name"
    );
    // a value stored twice says where else it is
    assert_eq!(
        at("/root/name")["same_value_at"],
        json!(["/root/client/@name"])
    );
    assert!(at("/root/client/@code").get("same_value_at").is_none());
    // and the outline counts it
    let (_, o) = run(&["outline", &form], None);
    assert_eq!(o["data"]["shown_by_controls"], 3, "{o}");
}

#[test]
fn set_custom_xml_takes_the_paths_read_data_prints() {
    let form = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/corpus/paper-evals/data-bound-control-sync--bound-control-source.docx")
        .display()
        .to_string();
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("out.docx").display().to_string();
    // the local-name path from `read data`, no prefixes
    let (code, v) = run(
        &[
            "apply",
            &form,
            r#"[{"op":"set_custom_xml","xpath":"/root/client/@name","value":"Acme Ltd"}]"#,
            "--out",
            &out,
        ],
        None,
    );
    assert_eq!(code, 0, "{v}");
    let (_, c) = run(&["read", &out, "controls", "--full"], None);
    let legal = c["controls"]
        .as_array()
        .unwrap()
        .iter()
        .find(|x| x["tag"] == "company-legal-name")
        .unwrap()
        .clone();
    assert_eq!(
        legal["text"], "Acme Ltd",
        "the bound control follows its data: {c}"
    );
    // a path that selects nothing still says so, and offers read data
    let (code, v) = run(
        &[
            "plan",
            &form,
            r#"[{"op":"set_custom_xml","xpath":"/root/nope","value":"x"}]"#,
        ],
        None,
    );
    assert_eq!(code, 2, "{v}");
    assert!(
        v["refusal"]["options"].to_string().contains(" data\""),
        "{v}"
    );
}
