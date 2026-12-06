//! The CLI on tracked changes: listing them, accepting and rejecting a
//! selection, a revision of one's own insertion, and a redline of two
//! documents. Run on the MIT fixtures in tests/corpus/paper-evals and
//! checked without any grader.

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

const HYGIENE: &str = "filtered-revision-resolution--eval_fixture_04_review_and_hygiene.docx";
const DECISIONS: &str = "review-decisions-with-dependent-content--review-decisions.docx";
const SURGERY: &str = "same-author-tracked-layering--eval_fixture_02_edit_surgery.docx";
const ORIGINAL: &str = "compare-redline-algebra--eval_fixture_compare_original.docx";
const REVISED: &str = "compare-redline-algebra--eval_fixture_compare_revised.docx";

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

fn apply(file: &str, out: &Path, ops: Value) -> (i32, Value) {
    let (code, _, v) = run(
        &["apply", file, "-", "--out", &out.display().to_string()],
        Some(&ops.to_string()),
    );
    (code, v)
}

/// Every revision with every field the engine reports (`--full`: the compact
/// page says a shared date or author once and shows body addresses as pN).
fn revisions(file: &str) -> Vec<Value> {
    let (code, _, v) = run(
        &["read", file, "revisions", "--limit", "500", "--full"],
        None,
    );
    assert_eq!(code, 0, "{v}");
    v["revisions"].as_array().unwrap().clone()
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

fn changed(a: &str, b: &str) -> Vec<String> {
    let (code, _, v) = run(&["diff", a, b], None);
    assert_eq!(code, 0);
    v["changes"]
        .as_array()
        .map(|a| {
            a.iter()
                .map(|l| l.as_str().unwrap().split(' ').nth(1).unwrap().to_string())
                .collect()
        })
        .unwrap_or_default()
}

#[test]
fn the_ops_are_listed_with_their_fields_and_rules() {
    let (code, stdout, _) = run(&["schema", "docx"], None);
    assert_eq!(code, 0);
    for op in [
        "accept_revisions {all?, author?, kind?, ids?, in?}",
        "reject_revisions {all?, author?, kind?, ids?, in?}",
        "compare {original, track?}",
    ] {
        assert!(stdout.contains(op), "{op}: {stdout}");
    }
    let (code, stdout, v) = run(&["schema", "docx", "reject_revisions"], None);
    assert_eq!(code, 0, "{stdout}");
    assert!(
        v.to_string().contains("comments and notes anchored in it"),
        "{v}"
    );
    let (_, _, v) = run(&["schema", "docx", "compare"], None);
    assert!(v.to_string().contains("REVISED"), "{v}");
    let (_, help, _) = run(&["--help"], None);
    assert!(
        help.contains("accept_revisions reject_revisions compare"),
        "{help}"
    );
}

#[test]
fn the_listing_says_what_each_revision_is_and_what_hangs_on_it() {
    let listed = revisions(&corpus(DECISIONS));
    assert_eq!(listed.len(), 5);
    assert_eq!(
        listed[0],
        json!({"id": "40", "kind": "ins", "author": "Morgan Finance", "date": "2026-07-10T09:00:00Z",
            "at": "body/p4", "text": "An additional $500 surcharge applies to each weekend callout.",
            "depends": {"footnotes": ["2"], "removed_when": "rejected"}})
    );
    assert_eq!(
        listed[2]["depends"],
        json!({"comments": ["0", "1"], "removed_when": "accepted"})
    );
    let hygiene = revisions(&corpus(HYGIENE));
    let by_id = |id: &str| hygiene.iter().find(|r| r["id"] == id).unwrap();
    assert_eq!(by_id("62")["move"], "move1");
    assert_eq!(by_id("64")["move"], "move1");
    assert_eq!(by_id("4802")["inside"], "4801");
    assert_eq!(by_id("91")["was"], "i, sz=28");
    assert_eq!(by_id("4700")["text"], "Filing fee | $100");
    assert_eq!(by_id("4901")["at"], "body/p25 (table)");
    // the outline counts them by author
    let (_, _, outline) = run(&["outline", &corpus(HYGIENE)], None);
    assert!(outline.to_string().contains("Casey Approver"), "{outline}");
}

#[test]
fn one_authors_revisions_are_accepted_and_the_rest_stay_pending() {
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("accepted.docx");
    let file = corpus(HYGIENE);
    let op = json!([{"op": "accept_revisions", "author": "Alice Editor"}]);
    // the document enforces tracked changes: a review decision must be acknowledged
    let (code, v) = apply(&file, &out, op.clone());
    assert_eq!(code, 2, "{v}");
    assert_eq!(v["refusal"]["kind"], "protected_content");
    assert!(!out.exists());
    let fixed = v["refusal"]["options"][0]["ops"].clone();
    assert_eq!(fixed[0]["acknowledge_protection"], true);
    let (code, v) = apply(&file, &out, fixed);
    assert_eq!(code, 0, "{v}");
    let o = out.display().to_string();
    assert_eq!(changed(&file, &o), ["word/document.xml"]);
    let left = revisions(&o);
    assert_eq!(left.len(), 13);
    assert!(left.iter().all(|r| r["author"] != "Alice Editor"));
    assert_eq!(texts(&o, "body"), texts(&file, "body"));
    // the report names each decision
    let accepted = v["changed"]["requested"]["revision_accepted"]
        .as_array()
        .unwrap();
    assert_eq!(accepted.len(), 10);
    assert!(
        accepted[0].as_str().unwrap().ends_with("-> accepted"),
        "{accepted:?}"
    );
    // verify passed; what the fixture already had wrong is a warning, not a failure
    assert_eq!(v["verify"]["passed"], true, "{v}");
}

#[test]
fn rejecting_and_accepting_take_the_footnote_and_the_comment_thread_along() {
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("decided.docx");
    let file = corpus(DECISIONS);
    let (code, v) = apply(
        &file,
        &out,
        json!([
            {"op": "reject_revisions", "author": "Morgan Finance"},
            {"op": "accept_revisions", "kind": "deletion", "author": "Alice Editor"}
        ]),
    );
    assert_eq!(code, 0, "{v}");
    let o = out.display().to_string();
    let effects = v["changed"]["side_effects"].to_string();
    for gone in ["footnote:2", "comment:0", "comment:1"] {
        assert!(effects.contains(gone), "{gone}: {effects}");
    }
    let mut parts = changed(&file, &o);
    parts.sort();
    assert_eq!(
        parts,
        [
            "word/comments.xml",
            "word/commentsExtended.xml",
            "word/commentsExtensible.xml",
            "word/commentsIds.xml",
            "word/document.xml",
            "word/footnotes.xml"
        ]
    );
    assert_eq!(revisions(&o).len(), 2, "Bob's change is still pending");
    let (_, _, comments) = run(&["read", &o, "comments"], None);
    assert_eq!(comments["total"], 2, "{comments}");
    let (_, _, notes) = run(&["read", &o, "notes"], None);
    assert_eq!(notes["total"], 1, "{notes}");
    let (code, _, v) = run(&["verify", &o], None);
    assert_eq!(code, 0, "{v}");
    // a filter that names nothing writes nothing and says what exists
    let none = dir.path().join("none.docx");
    let (code, v) = apply(
        &file,
        &none,
        json!([{"op": "accept_revisions", "author": "Nobody"}]),
    );
    assert_eq!(code, 2);
    assert_eq!(v["refusal"]["kind"], "target_not_found");
    assert!(
        v["refusal"]["why"]
            .as_str()
            .unwrap()
            .contains("Bob Reviewer (2)"),
        "{v}"
    );
    assert!(!none.exists());
}

#[test]
fn a_correction_of_ones_own_insertion_is_a_revision_only_when_asked() {
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("layered.docx");
    let file = corpus(SURGERY);
    let op = json!([{"op": "replace_text",
        "target": {"text": "provisional", "in": "Pending amendments"}, "with": "final",
        "track": {"author": "Alice Editor", "date": "2026-07-13T09:00:00Z"}}]);
    let (code, v) = apply(&file, &out, op);
    assert_eq!(code, 2, "{v}");
    assert_eq!(v["refusal"]["kind"], "unsupported_structure");
    let options = v["refusal"]["options"].as_array().unwrap();
    assert_eq!(options.len(), 2);
    let (code, v) = apply(&file, &out, options[1]["ops"].clone());
    assert_eq!(code, 0, "{v}");
    let o = out.display().to_string();
    let before = revisions(&file);
    let after = revisions(&o);
    assert_eq!(after.len(), before.len() + 2);
    let new: Vec<&Value> = after
        .iter()
        .filter(|r| !before.iter().any(|b| b["id"] == r["id"]))
        .collect();
    assert_eq!(new.len(), 2);
    assert!(new
        .iter()
        .all(|r| r["inside"] == "501" && r["author"] == "Alice Editor"));
    // rejecting the correction gives back the first wording; both stay pending under 501
    let back = dir.path().join("back.docx");
    let ids: Vec<&Value> = new.iter().map(|r| &r["id"]).collect();
    let (code, v) = apply(&o, &back, json!([{"op": "reject_revisions", "ids": ids}]));
    assert_eq!(code, 0, "{v}");
    assert_eq!(
        texts(&back.display().to_string(), "body"),
        texts(&file, "body")
    );
    assert_eq!(revisions(&back.display().to_string()), before);
}

#[test]
fn a_redline_of_two_documents_resolves_to_either_of_them() {
    let dir = tempfile::tempdir().unwrap();
    let redline = dir.path().join("redline.docx");
    let (original, revised) = (corpus(ORIGINAL), corpus(REVISED));
    let op = json!([{"op": "compare", "original": original,
        "track": {"author": "Review Lead", "date": "2026-07-13T09:00:00Z"}}]);
    let (code, v) = apply(&revised, &redline, op);
    assert_eq!(code, 0, "{v}");
    assert_eq!(v["verify"], "passed", "{v}");
    let r = redline.display().to_string();
    // both inputs are as they were; only the main document differs from the revised one
    assert_eq!(changed(&revised, &r), ["word/document.xml"]);
    let listed = revisions(&r);
    assert!(listed
        .iter()
        .all(|x| x["author"] == "Review Lead" && x["date"] == "2026-07-13T09:00:00Z"));
    let kinds: Vec<&str> = listed.iter().map(|x| x["kind"].as_str().unwrap()).collect();
    for k in [
        "ins",
        "del",
        "paragraph_mark_ins",
        "paragraph_mark_del",
        "row_ins",
        "row_del",
    ] {
        assert!(kinds.contains(&k), "{k}: {kinds:?}");
    }
    // unchanged clauses carry no marks: the two untouched notice clauses read plainly
    let (_, _, clause) = run(&["read", &r, "section:Service schedules"], None);
    let plain: Vec<&Value> = clause["paragraphs"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|p| p["text"] == "Either party must give 30 days of written notice.")
        .collect();
    assert_eq!(plain.len(), 2);
    assert!(plain.iter().all(|p| p.get("rich").is_none()), "{plain:?}");

    let accepted = dir.path().join("accepted.docx");
    let rejected = dir.path().join("rejected.docx");
    for (out, op) in [
        (&accepted, "accept_revisions"),
        (&rejected, "reject_revisions"),
    ] {
        let (code, v) = apply(&r, out, json!([{"op": op, "all": true}]));
        assert_eq!(code, 0, "{v}");
        assert!(revisions(&out.display().to_string()).is_empty());
    }
    assert_eq!(
        texts(&accepted.display().to_string(), "body"),
        texts(&revised, "body")
    );
    assert_eq!(
        texts(&rejected.display().to_string(), "body"),
        texts(&original, "body")
    );

    // compared with itself there is nothing to mark, and the report says so
    let same = dir.path().join("same.docx");
    let (code, v) = apply(
        &revised,
        &same,
        json!([{"op": "compare", "original": revised, "track": {"author": "R"}}]),
    );
    assert_eq!(code, 0, "{v}");
    assert!(v.to_string().contains("no revision was written"), "{v}");
    // a document with pending revisions is refused, with the way out
    let (code, v) = apply(
        &r,
        &same,
        json!([{"op": "compare", "original": original, "track": {"author": "R"}}]),
    );
    assert_eq!(code, 2);
    assert_eq!(v["refusal"]["kind"], "unsupported_structure");
    assert_eq!(
        v["refusal"]["options"][0]["ops"][0]["op"],
        "accept_revisions"
    );
}
