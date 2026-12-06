//! The CLI on comments, notes, fields, captions and cross-references: the
//! review edits the eval tasks ask for, run on the MIT fixtures in
//! tests/corpus/paper-evals and checked without any grader, by reading the
//! result back and by which parts changed.

#![cfg(feature = "docx")]

use serde_json::{json, Value};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

fn corpus(name: &str) -> String {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/corpus/paper-evals")
        .join(name)
        .display()
        .to_string()
}

const THREADS: &str = "comment-thread-deletion--eval_fixture_02_edit_surgery.docx";
const REVIEW: &str = "comment-thread-lifecycle--eval_fixture_02_edit_surgery.docx";
const NOTES: &str = "footnote-endnote-authoring--eval_fixture_02_edit_surgery.docx";
const SURGERY: &str = "atomic-block-track-delete--eval_fixture_02_edit_surgery.docx";

/// Run the binary; returns (exit code, stdout, parsed stdout JSON or Null).
fn run(args: &[&str], stdin: Option<&str>) -> (i32, String, Value) {
    let mut child = Command::new(env!("CARGO_BIN_EXE_lumeo-docx"))
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    if let Some(s) = stdin {
        child.stdin.take().unwrap().write_all(s.as_bytes()).unwrap();
    } else {
        drop(child.stdin.take());
    }
    let out = child.wait_with_output().unwrap();
    let stdout = String::from_utf8(out.stdout).unwrap();
    let v = serde_json::from_str(stdout.trim()).unwrap_or(Value::Null);
    (out.status.code().unwrap(), stdout, v)
}

/// Apply ops to a fixture; returns the output path and the CLI's report.
fn apply(dir: &Path, fixture: &str, ops: Value) -> (String, Value) {
    let out = dir.join("out.docx").display().to_string();
    let (code, _, v) = run(
        &["apply", &corpus(fixture), "-", "--out", &out],
        Some(&ops.to_string()),
    );
    assert_eq!(code, 0, "{v}");
    assert_eq!(v["saved"], out);
    (out, v)
}

/// A refused plan: the refusal object.
fn refusal(fixture: &str, ops: Value) -> Value {
    let (code, _, v) = run(&["plan", &corpus(fixture), "-"], Some(&ops.to_string()));
    assert_eq!(code, 2, "{v}");
    v["refusal"].clone()
}

/// Parts that differ between a fixture and an output, by name.
fn changed(fixture: &str, out: &str) -> Vec<String> {
    let (code, _, v) = run(&["diff", &corpus(fixture), out], None);
    assert_eq!(code, 0);
    let mut names: Vec<String> = v["changes"]
        .as_array()
        .map(|a| {
            a.iter()
                .map(|l| l.as_str().unwrap().split(' ').nth(1).unwrap().to_string())
                .collect()
        })
        .unwrap_or_default();
    names.sort();
    names
}

/// Every entry of a list with every field the engine reports (`--full`: the
/// compact page leaves out initials and says a shared date once).
fn list(file: &str, target: &str) -> Vec<Value> {
    let (code, _, v) = run(&["read", file, target, "--limit", "200", "--full"], None);
    assert_eq!(code, 0, "{v}");
    v[target].as_array().unwrap().clone()
}

fn texts(file: &str, target: &str) -> Vec<String> {
    let (code, _, v) = run(&["read", file, target, "--limit", "500"], None);
    assert_eq!(code, 0, "{v}");
    v["paragraphs"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p["text"].as_str().unwrap().to_string())
        .collect()
}

#[test]
fn a_resolved_thread_is_deleted_and_the_other_thread_is_untouched() {
    let dir = tempfile::tempdir().unwrap();
    let before = list(&corpus(THREADS), "comments");
    assert_eq!(before.len(), 4);
    assert_eq!(before[0]["resolved"], true);
    assert_eq!(before[0]["replies"], json!(["1"]));
    assert_eq!(before[0]["anchor"], "annual fee is $24,000");
    let (out, v) = apply(
        dir.path(),
        THREADS,
        json!([{"op": "delete_comment", "comment": {"text": "confirm the renewal price"}}]),
    );
    assert_eq!(v["verify"], "passed", "{v}");
    assert_eq!(list(&out, "comments"), before[2..]);
    assert_eq!(texts(&out, "body"), texts(&corpus(THREADS), "body"));
    assert_eq!(
        changed(THREADS, &out),
        [
            "word/comments.xml",
            "word/commentsExtended.xml",
            "word/commentsExtensible.xml",
            "word/commentsIds.xml",
            "word/document.xml"
        ]
    );
}

#[test]
fn a_thread_is_extended_answered_and_resolved_under_a_comments_only_restriction() {
    let dir = tempfile::tempdir().unwrap();
    let (out, v) = apply(
        dir.path(),
        REVIEW,
        json!([
            {"op": "edit_comment", "comment": 0, "append": "The fee includes weekday support; weekend cover is billed separately."},
            {"op": "reply_comment", "comment": 0, "text": "Finance has approved the payment schedule.", "author": "Casey Approver", "initials": "CA", "date": "2026-07-13T09:00:00Z"},
            {"op": "resolve_comment", "comment": 0},
        ]),
    );
    assert_eq!(v["verify"], "passed", "{v}");
    let c = list(&out, "comments");
    assert_eq!(c.len(), 4);
    assert_eq!(
        c[0]["text"],
        "Please confirm the fee and payment schedule.\nThe fee includes weekday support; weekend cover is billed separately."
    );
    assert_eq!(c[0]["author"], "Alice Editor");
    assert_eq!(c[0]["resolved"], true);
    assert_eq!(c[0]["replies"], json!(["1", "3"]));
    assert_eq!(
        c[0]["anchor"],
        "The annual fee covers support.Payment is due within 30 days."
    );
    assert_eq!(c[3]["author"], "Casey Approver");
    assert_eq!(c[3]["initials"], "CA");
    assert_eq!(c[3]["date"], "2026-07-13T09:00:00Z");
    assert_eq!(c[3]["reply_to"], "0");
    // the unrelated thread is as it was
    assert_eq!(c[2], list(&corpus(REVIEW), "comments")[2]);
    // nothing but the comment parts and the marks in the text: the
    // restriction, the styles and the relationships are untouched
    assert_eq!(
        changed(REVIEW, &out),
        [
            "word/comments.xml",
            "word/commentsExtended.xml",
            "word/commentsExtensible.xml",
            "word/commentsIds.xml",
            "word/document.xml"
        ]
    );
    assert_eq!(texts(&out, "body"), texts(&corpus(REVIEW), "body"));
    // content edits are still refused by the restriction
    let r = refusal(
        REVIEW,
        json!([{"op": "add_note", "kind": "footnote", "after": {"text": "liability cap"}, "text": "n"}]),
    );
    assert_eq!(r["kind"], "protected_content");
}

#[test]
fn notes_are_added_next_to_the_words_they_annotate() {
    let dir = tempfile::tempdir().unwrap();
    let (out, v) = apply(
        dir.path(),
        NOTES,
        json!([
            {"op": "add_note", "kind": "footnote", "after": {"text": "renewal approval"}, "text": "Finance approved the renewal on July 10, 2026."},
            {"op": "add_note", "kind": "endnote", "after": {"text": "notice requirements"}, "text": "Source: the signed services agreement."},
        ]),
    );
    assert!(
        v["verify"] == "passed" || v["verify"].to_string().contains("present before the edit"),
        "{v}"
    );
    let notes = list(&out, "notes");
    assert_eq!(notes.len(), 4);
    let find = |story: &str| notes.iter().find(|n| n["story"] == story).unwrap().clone();
    assert_eq!(
        find("footnote:2"),
        json!({"story": "footnote:2", "kind": "footnote", "text": "Finance approved the renewal on July 10, 2026.", "referenced_at": "body/p69"})
    );
    assert_eq!(find("endnote:2")["referenced_at"], "body/p27");
    assert_eq!(
        find("footnote:1")["text"],
        "The original agreement remains on file."
    );
    // the text of the document did not change, only two parts and the body
    assert_eq!(texts(&out, "body"), texts(&corpus(NOTES), "body"));
    assert_eq!(
        changed(NOTES, &out),
        [
            "word/document.xml",
            "word/endnotes.xml",
            "word/footnotes.xml"
        ]
    );
    // a note can be rewritten and removed again
    let dir2 = tempfile::tempdir().unwrap();
    let out2 = dir2.path().join("out2.docx").display().to_string();
    let ops = json!([
        {"op": "edit_note", "note": "endnote:1", "text": "Source: the archive."},
        {"op": "delete_note", "note": "footnote:2"},
    ]);
    let (code, _, v) = run(
        &["apply", &out, "-", "--out", &out2],
        Some(&ops.to_string()),
    );
    assert_eq!(code, 0, "{v}");
    let notes = list(&out2, "notes");
    assert_eq!(notes.len(), 3);
    assert!(notes.iter().any(|n| n["text"] == "Source: the archive."));
    assert_eq!(texts(&out2, "p69"), ["renewal approval"]);
}

#[test]
fn fields_are_authored_next_to_labels_and_the_existing_field_is_left_alone() {
    let dir = tempfile::tempdir().unwrap();
    let before = list(&corpus(SURGERY), "fields");
    let (out, v) = apply(
        dir.path(),
        SURGERY,
        json!([
            {"op": "replace_text", "target": {"text": "Field result:"}, "with": "Cross-reference result:"},
            {"op": "insert_field", "after": {"text": "Current page:"}, "field": "PAGE", "text_before": " "},
            {"op": "insert_field", "after": {"text": "Total pages:"}, "field": "NUMPAGES", "text_before": " "},
            {"op": "insert_field", "after": {"text": "Report date:"}, "field": "DATE", "format": "MMMM d, yyyy", "text_before": " "},
            {"op": "insert_cross_reference", "after": {"text": "Defined term reference:"}, "to": "EvalDependent", "text_before": " "},
            {"op": "insert_field", "after": {"text": "Contents"}, "field": "TOC", "levels": "1-3"},
            {"op": "update_fields_on_open"},
        ]),
    );
    assert_eq!(
        changed(SURGERY, &out),
        ["word/document.xml", "word/settings.xml"]
    );
    let after = list(&out, "fields");
    assert_eq!(after.len(), before.len() + 5);
    // the field next to the edited label is exactly what it was
    assert_eq!(after[0], before[0]);
    assert_eq!(
        texts(&out, "p14"),
        ["Cross-reference result: batch omega token"]
    );
    let by_at = |at: &str| after.iter().find(|f| f["at"] == at).unwrap().clone();
    assert_eq!(by_at("body/p60")["instr"], "PAGE");
    assert_eq!(by_at("body/p60")["dirty"], true);
    assert_eq!(by_at("body/p62")["instr"], "DATE \\@ \"MMMM d, yyyy\"");
    assert_eq!(by_at("body/p63")["instr"], "REF EvalDependent \\h");
    assert_eq!(by_at("body/p63")["result"], "dependent master term");
    assert_eq!(by_at("body/p65")["kind"], "TOC");
    assert_eq!(
        texts(&out, "p60-p64"),
        [
            "Current page: 1",
            "Total pages: 1",
            "Report date: ",
            "Defined term reference: dependent master term",
            "Contents"
        ]
    );
    // warnings say what Word still has to compute
    let warnings = v["warnings"].to_string();
    assert!(warnings.contains("DATE field has no stored result"), "{v}");
    assert!(
        warnings.contains("table of contents holds a placeholder"),
        "{v}"
    );
    // what a reader of the file is told about its broken reference: in
    // the listing, and when fields are set to update on open
    assert_eq!(before[0]["broken"], "no bookmark named BatchResult");
    assert!(
        warnings.contains("1 field(s) point at a bookmark that does not exist: f1 at body/p14"),
        "{v}"
    );

    // an edit that reaches into the field is refused with the field named
    let r = refusal(
        SURGERY,
        json!([{"op": "replace_text", "target": {"text": "result: batch"}, "with": "outcome - lot"}]),
    );
    assert_eq!(r["kind"], "unsupported_structure");
    assert!(
        r["why"]
            .as_str()
            .unwrap()
            .contains("REF field (REF BatchResult"),
        "{r}"
    );
    assert!(r["options"][0]["call"]["command"]
        .as_str()
        .unwrap()
        .ends_with(" fields"));
    let r = refusal(
        SURGERY,
        json!([{"op": "insert_field", "after": {"text": "Contents"}, "field": "REF", "bookmark": "Missing"}]),
    );
    assert_eq!(r["kind"], "target_not_found");
    assert_eq!(r["options"][2]["ops"][0]["bookmark"], "EvalDependent");
}

#[test]
fn a_figure_gets_a_caption_and_a_reference_to_it() {
    let dir = tempfile::tempdir().unwrap();
    let (out, v) = apply(
        dir.path(),
        SURGERY,
        json!([
            {"op": "add_caption", "target": {"text": "Current supplier badge:"}, "label": "Figure", "text": "Supplier badge"},
            {"op": "insert_paragraph", "after": {"text": "Figure 1: Supplier badge"}, "text": "See dependent term: ", "style": "Normal"},
            {"op": "insert_cross_reference", "after": {"text": "See dependent term:"}, "to": "EvalDependent"},
            {"op": "insert_paragraph", "after": {"text": "See dependent term:"}, "text": "The badge is shown in ", "style": "Normal"},
            {"op": "insert_cross_reference", "after": {"text": "The badge is shown in"}, "to": {"caption": "Supplier badge"}},
            {"op": "update_fields_on_open"},
        ]),
    );
    assert_eq!(
        changed(SURGERY, &out),
        ["word/document.xml", "word/settings.xml"]
    );
    assert_eq!(
        texts(&out, "p74-p77"),
        [
            "Current supplier badge: ",
            "Figure 1: Supplier badge",
            "See dependent term: dependent master term",
            "The badge is shown in Figure 1"
        ]
    );
    let (_, _, p) = run(&["read", &out, "p75"], None);
    assert_eq!(p["paragraphs"][0]["style"], "caption");
    let marks = list(&out, "bookmarks");
    let made = marks.iter().find(|b| b["hidden"] == true).unwrap();
    assert_eq!(made["text"], "Figure 1");
    assert_eq!(made["at"], "body/p75");
    assert_eq!(made["referenced_by"], 1);
    let dependent = marks.iter().find(|b| b["name"] == "EvalDependent").unwrap();
    assert_eq!(dependent["referenced_by"], 4);
    assert_eq!(
        v["changed"]["side_effects"][0], "bookmark body/p75 name=_Ref100000001 text=Figure 1",
        "{v}"
    );
    // the outline shows the review surfaces
    let (_, _, o) = run(&["outline", &out, "--budget", "4000"], None);
    assert_eq!(o["fields"]["kinds"]["SEQ"], 1);
    assert!(o["bookmarks"]["items"]
        .to_string()
        .contains("EvalDependent"));
}
