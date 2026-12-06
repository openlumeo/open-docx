//! `read FILE comments` and `read FILE revisions` print short items: no
//! empty values, and a value every item on the page shares is
//! said once in `same_for_all`. Nothing an op needs is lost: every value of
//! the full page (`--full`) is still on the compact one.

#![cfg(feature = "docx")]

use serde_json::{json, Map, Value};
use std::path::Path;
use std::process::Command;

fn run(dir: &Path, args: &[&str]) -> (i32, Value) {
    let out = Command::new(env!("CARGO_BIN_EXE_lumeo-docx"))
        .args(args)
        .current_dir(dir)
        .output()
        .unwrap();
    let stdout = String::from_utf8(out.stdout).unwrap();
    let v = serde_json::from_str(stdout.trim()).unwrap_or(Value::Null);
    (out.status.code().unwrap(), v)
}

/// The printed line, keys in the order they were written.
fn stdout(dir: &Path, args: &[&str]) -> String {
    let out = Command::new(env!("CARGO_BIN_EXE_lumeo-docx"))
        .args(args)
        .current_dir(dir)
        .output()
        .unwrap();
    String::from_utf8(out.stdout).unwrap()
}

/// A document with comments by two authors on one date (plus a reply) and
/// tracked changes by two authors on one date.
fn reviewed(dir: &Path) {
    let date = "2031-03-02T09:00:00Z";
    let mut ops = vec![json!({"op": "insert_blocks", "at": "end", "blocks": [
        "The fee is fifty dollars.", "Payment is due in thirty days.", "Late payment adds a charge.", "Notices go by post."
    ]})];
    for (i, (word, author)) in [
        ("fee", "Ivo Brandt"),
        ("Payment", "Ivo Brandt"),
        ("charge", "Rowan Hale"),
    ]
    .iter()
    .enumerate()
    {
        ops.push(json!({"op": "add_comment", "target": {"text": word}, "text": format!("Remark {i}."), "author": author, "initials": "XY", "date": date}));
    }
    ops.push(json!({"op": "reply_comment", "comment": 0, "text": "Agreed.", "author": "Rowan Hale", "initials": "RH", "date": date}));
    for (from, to, author) in [
        ("fifty", "sixty", "Ivo Brandt"),
        ("thirty", "forty", "Rowan Hale"),
        ("post", "email", "Ivo Brandt"),
    ] {
        ops.push(json!({"op": "replace_text", "target": {"text": from}, "with": to, "track": {"author": author, "date": date}}));
    }
    std::fs::write(dir.join("ops.json"), serde_json::to_string(&ops).unwrap()).unwrap();
    let (code, v) = run(dir, &["new", "r.docx", "ops.json"]);
    assert_eq!(code, 0, "{v}");
}

/// Every non-empty value of every full item is on the
/// compact item or in `same_for_all` (a body address without its `body/`).
fn nothing_lost(full: &Value, compact: &Value, key: &str) {
    let same = compact
        .get("same_for_all")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    let (f, c) = (
        full[key].as_array().unwrap(),
        compact[key].as_array().unwrap(),
    );
    assert_eq!(f.len(), c.len());
    for (fi, ci) in f.iter().zip(c) {
        let ci: &Map<String, Value> = ci.as_object().unwrap();
        for (k, v) in fi.as_object().unwrap() {
            if v.is_null() || v == "" || v == &json!([]) {
                assert!(!ci.contains_key(k), "{k} in {ci:?}");
                continue;
            }
            let shown = ci
                .get(k)
                .or_else(|| same.get(k))
                .unwrap_or_else(|| panic!("{k} of {fi} is not on the compact page: {compact}"));
            match (k.as_str(), v.as_str()) {
                ("at", Some(a)) => assert_eq!(shown, a.strip_prefix("body/").unwrap_or(a)),
                _ => assert_eq!(shown, v, "{k}"),
            }
        }
    }
    for k in ["total", "next_offset", "offset"] {
        assert_eq!(full.get(k), compact.get(k), "{k}");
    }
}

#[test]
fn comment_and_revision_pages_say_shared_values_once() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    reviewed(d);

    let (_, full) = run(d, &["read", "r.docx", "comments", "--full"]);
    let (code, compact) = run(d, &["read", "r.docx", "comments"]);
    assert_eq!(code, 0, "{compact}");
    nothing_lost(&full, &compact, "comments");
    assert_eq!(
        compact["same_for_all"],
        json!({"date": "2031-03-02T09:00:00Z"})
    );
    // what an op names it by first, then who, where and what
    let raw = stdout(d, &["read", "r.docx", "comments"]);
    assert!(
        raw.contains(r#"{"id":"0","author":"Ivo Brandt","at":"p1","anchor":"fee","text":"Remark 0.","initials":"XY","replies":["3"]}"#),
        "{raw}"
    );
    assert!(full["comments"][0]["initials"].is_string());
    let reply = compact["comments"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c.get("reply_to").is_some())
        .unwrap();
    assert_eq!(reply["author"], "Rowan Hale");

    let (_, full) = run(d, &["read", "r.docx", "revisions", "--full"]);
    let (code, compact) = run(d, &["read", "r.docx", "revisions"]);
    assert_eq!(code, 0, "{compact}");
    nothing_lost(&full, &compact, "revisions");
    assert_eq!(
        compact["same_for_all"],
        json!({"date": "2031-03-02T09:00:00Z"})
    );
    let raw = stdout(d, &["read", "r.docx", "revisions"]);
    assert!(
        raw.contains(r#"{"id":"1","kind":"del","author":"Ivo Brandt","at":"p1","text":"fifty"}"#),
        "{raw}"
    );

    // a page of one item says everything on the item
    let (_, one) = run(d, &["read", "r.docx", "revisions", "--limit", "1"]);
    assert!(one.get("same_for_all").is_none(), "{one}");
    assert_eq!(one["revisions"][0]["date"], "2031-03-02T09:00:00Z");
    assert_eq!(one["next_offset"], 1);

    // the compact pages are shorter than the full ones (at least 10% on this
    // small page; comment initials stay, since requests name them)
    for t in ["comments", "revisions"] {
        let (_, f) = run(d, &["read", "r.docx", t, "--full"]);
        let (_, c) = run(d, &["read", "r.docx", t]);
        let (f, c) = (f[t].to_string().len(), c.to_string().len());
        assert!(c * 10 < f * 9, "{t}: {c} vs {f}");
    }
}
