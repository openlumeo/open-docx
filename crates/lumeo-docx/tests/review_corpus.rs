//! The review ops on every MIT eval fixture in tests/corpus/paper-evals:
//! whatever the document looks like, an op either is refused cleanly or
//! leaves a document that verifies, reopens and reads back what was written.

mod common;

use common::*;
use lumeo_core::{Package, Session};
use lumeo_docx::DocxEngine;
use serde_json::{json, Value};
use std::path::PathBuf;

fn fixtures() -> Vec<PathBuf> {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tests/corpus/paper-evals");
    let mut v: Vec<PathBuf> = std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().is_some_and(|e| e == "docx"))
        .collect();
    v.sort();
    assert!(v.len() >= 14, "docx fixtures: {}", v.len());
    v
}

fn list(s: &Session, target: &str) -> Vec<Value> {
    s.engine().read(target, 0, 500).unwrap()[target]
        .as_array()
        .unwrap()
        .clone()
}

/// The first body paragraph outside tables that reads as plain prose, and
/// its first words.
fn prose(s: &Session) -> Option<(String, String)> {
    let page = s.engine().read("body", 0, 500).unwrap();
    page["paragraphs"].as_array().unwrap().iter().find_map(|p| {
        let text = p["text"].as_str()?;
        let plain = p.get("rich").is_none() && p.get("cell").is_none();
        let words: Vec<&str> = text.split(' ').take(2).collect();
        (plain && words.len() == 2 && text.len() > 12 && text.is_ascii())
            .then(|| (p["id"].as_str().unwrap().to_string(), words.join(" ")))
    })
}

/// Verify, looking past one thing that is not the review ops' doing: a
/// fixture comes with duplicate revision ids, and that problem is listed
/// with a paragraph address, so it reads as new once a paragraph is added
/// before it.
fn verifies(s: &Session) -> bool {
    let report = serde_json::to_value(s.verify().unwrap()).unwrap();
    let failed: Vec<&Value> = report["checks"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|c| c["status"] == "fail" && c["name"] != "docx.revision_ids")
        .collect();
    if !failed.is_empty() {
        eprintln!("{}", serde_json::to_string(&failed).unwrap());
    }
    failed.is_empty()
}

/// Commit one op; `None` when the document's restriction refuses it.
fn attempt(s: &mut Session, name: &str, op: Value) -> Option<()> {
    match s.commit(std::slice::from_ref(&op), None) {
        Ok(_) => {
            assert!(verifies(s), "{name}: {op}");
            // what was written reopens as a document
            let bytes = s.engine().to_bytes().unwrap();
            DocxEngine::from_package(Package::open_bytes(bytes).unwrap())
                .unwrap_or_else(|e| panic!("{name}: {op}: {e}"));
            Some(())
        }
        Err(r) => {
            assert_eq!(kind(&r), "protected_content", "{name}: {op}: {}", r.why);
            None
        }
    }
}

#[test]
fn review_ops_leave_every_fixture_valid() {
    let mut ran = 0;
    for path in fixtures() {
        let name = path.file_name().unwrap().to_string_lossy().to_string();
        let mut s = session(std::fs::read(&path).unwrap());
        let Some((para, words)) = prose(&s) else {
            continue;
        };
        let at = json!({"text": words, "paragraph": para});
        let before = (
            list(&s, "comments").len(),
            list(&s, "notes").len(),
            list(&s, "fields").len(),
            list(&s, "bookmarks").len(),
        );
        let text = texts(&s, &para)[0].clone();

        if attempt(&mut s, &name, json!({"op": "add_comment", "target": at, "text": "A question.", "author": "Rae Reviewer", "date": "2026-07-13T09:00:00Z"})).is_some() {
            let all = list(&s, "comments");
            assert_eq!(all.len(), before.0 + 1, "{name}");
            let new = all.last().unwrap();
            assert_eq!(new["anchor"], words, "{name}");
            let id = new["id"].clone();
            attempt(&mut s, &name, json!({"op": "reply_comment", "comment": id, "text": "An answer.", "author": "Sam Author"})).unwrap();
            attempt(&mut s, &name, json!({"op": "resolve_comment", "comment": id})).unwrap();
            attempt(&mut s, &name, json!({"op": "edit_comment", "comment": id, "append": "And one more thing."})).unwrap();
            let all = list(&s, "comments");
            let root = all.iter().find(|c| c["id"] == id).unwrap();
            assert_eq!(root["resolved"], true, "{name}");
            assert_eq!(root["replies"].as_array().unwrap().len(), 1, "{name}");
            assert_eq!(root["text"], "A question.\nAnd one more thing.", "{name}");
            attempt(&mut s, &name, json!({"op": "delete_comment", "comment": id})).unwrap();
            assert_eq!(list(&s, "comments").len(), before.0, "{name}");
        }
        for kind in ["footnote", "endnote"] {
            if attempt(
                &mut s,
                &name,
                json!({"op": "add_note", "kind": kind, "after": at, "text": "A source."}),
            )
            .is_some()
            {
                let notes = list(&s, "notes");
                let new = notes
                    .iter()
                    .find(|n| n["text"] == "A source." && n["kind"] == kind)
                    .unwrap();
                assert_eq!(new["referenced_at"], format!("body/{para}"), "{name}");
                let story = new["story"].clone();
                attempt(
                    &mut s,
                    &name,
                    json!({"op": "edit_note", "note": story, "text": "A better source."}),
                )
                .unwrap();
                attempt(&mut s, &name, json!({"op": "delete_note", "note": story})).unwrap();
            }
        }
        assert_eq!(list(&s, "notes").len(), before.1, "{name}");
        if attempt(
            &mut s,
            &name,
            json!({"op": "add_bookmark", "target": at, "name": "ReviewProbe"}),
        )
        .is_some()
        {
            assert_eq!(list(&s, "bookmarks").len(), before.3 + 1, "{name}");
            attempt(&mut s, &name, json!({"op": "insert_cross_reference", "after": para, "to": "ReviewProbe", "text_before": " "})).unwrap();
            attempt(
                &mut s,
                &name,
                json!({"op": "insert_field", "before": para, "field": "PAGE"}),
            )
            .unwrap();
            let fields = list(&s, "fields");
            assert_eq!(fields.len(), before.2 + 2, "{name}");
            let made = fields
                .iter()
                .find(|f| f["instr"] == "REF ReviewProbe \\h")
                .unwrap();
            assert_eq!(made["result"], words, "{name}");
            assert_eq!(made["dirty"], true, "{name}");
            // the paragraph reads as before, plus the two stored results
            assert_eq!(texts(&s, &para)[0], format!("1{text} {words}"), "{name}");
            attempt(
                &mut s,
                &name,
                json!({"op": "add_caption", "target": para, "label": "Figure", "text": "Probe"}),
            )
            .unwrap();
            attempt(
                &mut s,
                &name,
                json!({"op": "insert_cross_reference", "after": "p1", "to": {"caption": "Probe"}}),
            )
            .unwrap();
        }
        // some fixtures have the setting already
        if let Err(r) = s.commit(&[json!({"op": "update_fields_on_open"})], None) {
            assert!(r.why.contains("already on"), "{name}: {}", r.why);
        }
        assert!(verifies(&s), "{name}");
        ran += 1;
    }
    assert!(ran >= 12, "fixtures exercised: {ran}");
}
