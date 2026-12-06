//! .docx and .docm open with the Word engine through the facade.
#![cfg(feature = "docx")]

use lumeo_office::{commit, op_schema, open, open_bytes, Limits, RefusalKind};
use serde_json::json;
use std::path::PathBuf;

fn corpus(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/corpus/paper-evals")
        .join(name)
}

const AGREEMENT: &str = "multi-edit-contract-amendment--services-agreement.docx";

#[test]
fn a_word_file_is_edited_saved_and_reopened() {
    let dir = tempfile::tempdir().unwrap();
    let copy = dir.path().join("agreement.docx");
    std::fs::copy(corpus(AGREEMENT), &copy).unwrap();
    let mut s = open(&copy, Limits::default()).unwrap();
    assert_eq!(s.engine().format(), "docx");
    assert_eq!(s.engine().op_schema()["editable"], true);
    let op = json!({"op": "replace_text", "target": {"text": "30 days", "in": "9. Service changes"}, "with": "45 days"});
    // a plan changes nothing
    let plan = s.plan(std::slice::from_ref(&op)).unwrap();
    assert!(plan.dry_run);
    assert_eq!(plan.parts.len(), 1);
    assert_eq!(s.engine().find("45 days", &json!({})).unwrap()["count"], 0);
    let revision = s.revision();
    let receipt = commit(&mut s, &[op], Some(&revision)).unwrap();
    assert_eq!(receipt.parts[0].part, "word/document.xml");
    assert_eq!(receipt.items[0].before, Some(json!("30 days")));
    assert!(s.verify().unwrap().passed);
    // undo and redo by committing again
    s.undo(1).unwrap();
    assert_eq!(s.engine().find("45 days", &json!({})).unwrap()["count"], 0);
    let again = json!({"id": "notice", "op": "replace_text", "target": {"text": "30 days", "in": "9. Service changes"}, "with": "45 days"});
    commit(&mut s, std::slice::from_ref(&again), None).unwrap();
    // the same id is not applied twice
    let dup = commit(&mut s, &[again], None).unwrap();
    assert_eq!(dup.skipped_duplicate_ops, ["notice"]);
    s.save(None).unwrap();

    let reopened = open(&copy, Limits::default()).unwrap();
    let hits = reopened.engine().find("45 days", &json!({})).unwrap();
    assert_eq!(hits["count"], 1);
    assert_eq!(hits["matches"][0]["section"], "9. Service changes");
    assert_eq!(
        reopened.engine().find("30 days", &json!({})).unwrap()["count"],
        5
    );
}

#[test]
fn bytes_are_sniffed_and_the_schema_is_the_engine_s() {
    let bytes = std::fs::read(corpus(AGREEMENT)).unwrap();
    let mut s = open_bytes(bytes, "").unwrap();
    assert_eq!(s.engine().format(), "docx");
    let r = commit(
        &mut s,
        &[json!({"op": "set_value", "target": "Sheet1!B5", "value": 5})],
        None,
    )
    .unwrap_err();
    assert_eq!(r.kind, RefusalKind::InvalidOp);
    assert!(r.why.contains("replace_text"), "{}", r.why);
    for ext in ["docx", "docm", ".DOCX"] {
        let schema = op_schema(ext).unwrap();
        assert_eq!(schema["format"], "docx");
        assert!(schema["ops"].as_array().unwrap().len() >= 5);
    }
}
