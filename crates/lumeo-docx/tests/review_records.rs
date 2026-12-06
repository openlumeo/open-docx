//! The record parts around comments: thread records, durable ids, people.

mod common;

use common::*;

use lumeo_core::Session;
use serde_json::json;

const MS: &str = "http://schemas.microsoft.com/office";

fn comment(id: u32, author: &str, para: &str, text: &str) -> String {
    format!(
        r#"<w:comment w:id="{id}" w:author="{author}"><w:p w14:paraId="{para}"><w:r><w:annotationRef/></w:r><w:r><w:t>{text}</w:t></w:r></w:p></w:comment>"#
    )
}

/// One comment with every record part Word writes. `extra` goes into the
/// thread part.
fn recorded(extra: &str) -> Session {
    let d = doc(r#"<w:p><w:commentRangeStart w:id="0"/><w:r><w:t>Scope</w:t></w:r><w:commentRangeEnd w:id="0"/><w:r><w:commentReference w:id="0"/></w:r></w:p>"#)
        .comments(&comment(0, "Alice Editor", "2000000A", "Check the scope."))
        .part("commentsExtended.xml", "t-ext", &format!(r#"{XML}<w15:commentsEx xmlns:w15="{MS}/word/2012/wordml"><w15:commentEx w15:paraId="2000000A" w15:done="0"/>{extra}</w15:commentsEx>"#))
        .part("commentsIds.xml", "t-ids", &format!(r#"{XML}<w16cid:commentsIds xmlns:w16cid="{MS}/word/2016/wordml/cid"><w16cid:commentId w16cid:paraId="2000000A" w16cid:durableId="5A5A5A5A"/></w16cid:commentsIds>"#))
        .part("commentsExtensible.xml", "t-cex", &format!(r#"{XML}<w16cex:commentsExtensible xmlns:w16cex="{MS}/word/2018/wordml/cex"><w16cex:commentExtensible w16cex:durableId="5A5A5A5A" w16cex:dateUtc="2026-07-01T09:00:00Z"/></w16cex:commentsExtensible>"#))
        .part("people.xml", "t-people", &format!(r#"{XML}<w15:people xmlns:w15="{MS}/word/2012/wordml"><w15:person w15:author="Alice Editor"><w15:presenceInfo w15:providerId="None" w15:userId="Alice Editor"/></w15:person></w15:people>"#));
    // the builder writes one relationship namespace: use Word's types
    let mut pkg = lumeo_core::Package::open_bytes(d.bytes()).unwrap();
    let base = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
    let rels = pkg
        .part_str("word/_rels/document.xml.rels")
        .unwrap()
        .replace(
            &format!("{base}/t-ext"),
            &format!("{MS}/2011/relationships/commentsExtended"),
        )
        .replace(
            &format!("{base}/t-ids"),
            &format!("{MS}/2016/09/relationships/commentsIds"),
        )
        .replace(
            &format!("{base}/t-cex"),
            &format!("{MS}/2018/08/relationships/commentsExtensible"),
        )
        .replace(
            &format!("{base}/t-people"),
            &format!("{MS}/2011/relationships/people"),
        );
    pkg.set_part("word/_rels/document.xml.rels", rels.into_bytes())
        .unwrap();
    session(pkg.to_bytes().unwrap())
}

fn status(s: &Session, name: &str) -> (String, Vec<String>) {
    let v = serde_json::to_value(s.verify().unwrap()).unwrap();
    let c = v["checks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["name"] == name)
        .cloned()
        .unwrap();
    (
        c["status"].as_str().unwrap().to_string(),
        c["locations"]
            .as_array()
            .map(|a| a.iter().map(|l| l.as_str().unwrap().to_string()).collect())
            .unwrap_or_default(),
    )
}

#[test]
fn every_record_part_follows_a_new_reply_and_a_deletion() {
    let mut s = recorded("");
    commit(
        &mut s,
        json!([
            {"op": "reply_comment", "comment": 0, "text": "Scope is fine.", "author": "Bob Reviewer", "date": "2026-07-13T09:00:00Z"},
            {"op": "edit_comment", "comment": 0, "append": "Also the annex."},
        ]),
    );
    // the first comment's records moved to its new last paragraph and its
    // durable id stayed; the reply got records of its own
    let ext = part(&s, "word/commentsExtended.xml");
    assert!(
        ext.contains(r#"<w15:commentEx w15:paraId="2000000C" w15:done="0"/><w15:commentEx w15:paraId="2000000B" w15:paraIdParent="2000000C" w15:done="0"/>"#),
        "{ext}"
    );
    let ids = part(&s, "word/commentsIds.xml");
    assert!(
        ids.contains(r#"<w16cid:commentId w16cid:paraId="2000000C" w16cid:durableId="5A5A5A5A"/><w16cid:commentId w16cid:paraId="2000000B" w16cid:durableId="5A5A5A5B"/>"#),
        "{ids}"
    );
    let cex = part(&s, "word/commentsExtensible.xml");
    assert!(
        cex.contains(r#"<w16cex:commentExtensible w16cex:durableId="5A5A5A5B" w16cex:dateUtc="2026-07-13T09:00:00Z"/>"#),
        "{cex}"
    );
    let people = part(&s, "word/people.xml");
    assert!(
        people.contains(r#"<w15:person w15:author="Bob Reviewer"><w15:presenceInfo w15:providerId="None" w15:userId="Bob Reviewer"/></w15:person></w15:people>"#),
        "{people}"
    );
    assert_eq!(people.matches("<w15:person ").count(), 2);
    assert_eq!(status(&s, "docx.comment_threads").0, "pass");
    verify_passes(&s);

    // an author who is already listed is not listed twice
    commit(
        &mut s,
        json!({"op": "reply_comment", "comment": 1, "text": "Thanks.", "author": "Alice Editor"}),
    );
    assert_eq!(
        part(&s, "word/people.xml").matches("<w15:person ").count(),
        2
    );
    // deleting the thread empties every record part
    commit(&mut s, json!({"op": "delete_comment", "comment": 0}));
    for name in [
        "word/comments.xml",
        "word/commentsExtended.xml",
        "word/commentsIds.xml",
        "word/commentsExtensible.xml",
    ] {
        let xml = part(&s, name);
        assert!(
            !xml.contains("paraId=") && !xml.contains("durableId="),
            "{name}: {xml}"
        );
    }
    assert!(!main(&s).contains("comment"));
    verify_passes(&s);
}

#[test]
fn verify_names_thread_records_that_point_at_nothing() {
    let s = recorded(
        r#"<w15:commentEx w15:paraId="2000000F" w15:paraIdParent="2000000A" w15:done="0"/><w15:commentEx w15:paraId="2000000A" w15:paraIdParent="20000009" w15:done="0"/>"#,
    );
    let (state, lines) = status(&s, "docx.comment_threads");
    assert_eq!(state, "fail");
    assert!(lines
        .iter()
        .any(|l| l.contains("thread record 2000000F belongs to no comment")));
    assert!(lines
        .iter()
        .any(|l| l.contains("answers 20000009, which is no comment")));
    assert!(lines
        .iter()
        .any(|l| l.contains("2 thread records share 2000000A")));
    // what was wrong before an edit is a warning after it, not a failure
    let mut s = s;
    commit(
        &mut s,
        json!({"op": "edit_comment", "comment": 0, "text": "Check the whole scope."}),
    );
    assert_eq!(status(&s, "docx.comment_threads").0, "warn");
    assert!(s.verify().unwrap().passed);
}

#[test]
fn a_paragraph_that_anchors_comments_and_notes_is_deleted_after_them() {
    let body = r#"<w:p><w:r><w:t>Keep this.</w:t></w:r></w:p><w:p><w:commentRangeStart w:id="0"/><w:commentRangeStart w:id="1"/><w:r><w:t>Drop this</w:t></w:r><w:commentRangeEnd w:id="0"/><w:r><w:commentReference w:id="0"/></w:r><w:commentRangeEnd w:id="1"/><w:r><w:commentReference w:id="1"/></w:r><w:r><w:footnoteReference w:id="1"/></w:r></w:p>"#;
    let d = doc(body)
        .comments(&format!(
            "{}{}",
            comment(0, "A", "3000000A", "Why?"),
            comment(1, "B", "3000000B", "Because.")
        ))
        .footnotes(r#"<w:footnote w:id="1"><w:p><w:r><w:footnoteRef/></w:r><w:r><w:t xml:space="preserve"> A note.</w:t></w:r></w:p></w:footnote>"#);
    let mut s = d.session();
    let r = refused(&mut s, json!({"op": "delete_paragraph", "target": "p2"}));
    assert_eq!(kind(&r), "unsupported_structure");
    // the fix removes what is anchored there first, each thing once
    let fix = r.options[0].ops.clone();
    assert_eq!(
        fix,
        [
            json!({"op": "delete_comment", "comment": 0}),
            json!({"op": "delete_comment", "comment": 1}),
            json!({"op": "delete_note", "note": "footnote:1"}),
            json!({"op": "delete_paragraph", "target": "p2"}),
        ]
    );
    commit(&mut s, json!(fix));
    assert_eq!(texts(&s, "body"), ["Keep this."]);
    assert!(!part(&s, "word/comments.xml").contains("<w:comment "));
    assert!(!part(&s, "word/footnotes.xml").contains(r#"w:id="1""#));
    verify_passes(&s);
}
