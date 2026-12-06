//! Comments, notes, fields, captions, cross-references and bookmarks on
//! generated documents.

mod common;

use common::*;

use lumeo_core::Session;
use serde_json::{json, Value};

const REL_EXT: &str = "http://schemas.microsoft.com/office/2011/relationships";

fn changed(s: &Session) -> Vec<String> {
    s.engine()
        .package()
        .parts_info()
        .into_iter()
        .filter(|p| p.state != "original")
        .map(|p| p.name)
        .collect::<std::collections::BTreeSet<_>>()
        .into_iter()
        .collect()
}

fn list(s: &Session, target: &str) -> Vec<Value> {
    read(s, target)[target].as_array().unwrap().clone()
}

fn check(s: &Session, name: &str) -> Value {
    let v = serde_json::to_value(s.verify().unwrap()).unwrap();
    v["checks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["name"] == name)
        .cloned()
        .unwrap_or_else(|| panic!("no check {name}"))
}

fn count(hay: &str, needle: &str) -> usize {
    hay.matches(needle).count()
}

// ---------------------------------------------------------------- comments

fn plain() -> Doc {
    doc(&format!(
        "{}{}{}",
        heading(1, "Terms"),
        p("The annual fee is $24,000 and is payable in advance."),
        p("The liability cap remains one year of fees."),
    ))
    .styles()
}

fn comment(id: u32, author: &str, para: &str, text: &str) -> String {
    format!(
        r#"<w:comment w:id="{id}" w:author="{author}" w:initials="X" w:date="2026-07-01T09:00:00Z"><w:p w14:paraId="{para}"><w:pPr><w:pStyle w:val="CommentText"/></w:pPr><w:r><w:rPr><w:rStyle w:val="CommentReference"/></w:rPr><w:annotationRef/></w:r><w:r><w:t>{text}</w:t></w:r></w:p></w:comment>"#
    )
}

fn reference(id: u32) -> String {
    format!(
        r#"<w:r><w:rPr><w:rStyle w:val="CommentReference"/></w:rPr><w:commentReference w:id="{id}"/></w:r>"#
    )
}

/// Two threads: 0 (Alice) with reply 1 (Bob) on "annual fee", resolved;
/// 2 (Casey) on "liability cap", open.
fn threads() -> Doc {
    let body = format!(
        r#"<w:p><w:r><w:t xml:space="preserve">The </w:t></w:r><w:commentRangeStart w:id="0"/><w:commentRangeStart w:id="1"/><w:r><w:t>annual fee</w:t></w:r><w:commentRangeEnd w:id="0"/>{}<w:commentRangeEnd w:id="1"/>{}<w:r><w:t xml:space="preserve"> is fixed.</w:t></w:r></w:p><w:p><w:r><w:t xml:space="preserve">The </w:t></w:r><w:commentRangeStart w:id="2"/><w:r><w:t>liability cap</w:t></w:r><w:commentRangeEnd w:id="2"/>{}<w:r><w:t xml:space="preserve"> stays.</w:t></w:r></w:p>"#,
        reference(0),
        reference(1),
        reference(2)
    );
    doc(&body)
        .comments(&format!(
            "{}{}{}",
            comment(0, "Alice Editor", "1000000A", "Please confirm the price."),
            comment(1, "Bob Reviewer", "1000000B", "Finance approved it."),
            comment(2, "Casey Approver", "1000000C", "Legal review is pending."),
        ))
        .part(
            "commentsExtended.xml",
            "x-commentsExtended",
            &format!(
                r#"{XML}<w15:commentsEx xmlns:w15="http://schemas.microsoft.com/office/word/2012/wordml"><w15:commentEx w15:paraId="1000000A" w15:done="1"/><w15:commentEx w15:paraId="1000000B" w15:paraIdParent="1000000A" w15:done="0"/><w15:commentEx w15:paraId="1000000C" w15:done="0"/></w15:commentsEx>"#
            ),
        )
}

/// `threads()` with the relationship type Word uses for the extended part.
fn threads_session() -> Session {
    let bytes = threads().bytes();
    // the builder writes one relationship namespace; patch the type
    let pkg = lumeo_core::Package::open_bytes(bytes).unwrap();
    let mut pkg = pkg;
    let rels = pkg.part_str("word/_rels/document.xml.rels").unwrap();
    let fixed = rels.replace(
        "http://schemas.openxmlformats.org/officeDocument/2006/relationships/x-commentsExtended",
        &format!("{REL_EXT}/commentsExtended"),
    );
    assert_ne!(rels, fixed);
    pkg.set_part("word/_rels/document.xml.rels", fixed.into_bytes())
        .unwrap();
    session(pkg.to_bytes().unwrap())
}

#[test]
fn a_first_comment_creates_the_parts_and_covers_exactly_the_words() {
    let mut s = plain().session();
    let before = main(&s);
    let r = commit(
        &mut s,
        json!({"op": "add_comment", "target": {"text": "annual fee"}, "text": "Please confirm.\nThe board asked.", "author": "Casey Approver"}),
    );
    let after = main(&s);
    assert!(after.contains(
        r#"<w:t xml:space="preserve">The </w:t></w:r><w:commentRangeStart w:id="0"/><w:r><w:t xml:space="preserve">annual fee</w:t></w:r><w:commentRangeEnd w:id="0"/><w:r><w:rPr><w:rStyle w:val="CommentReference"/></w:rPr><w:commentReference w:id="0"/></w:r><w:r><w:t xml:space="preserve"> is $24,000"#
    ), "{after}");
    // the text of the document is what it was
    assert_eq!(texts(&s, "body"), texts(&plain().session(), "body"));
    assert_ne!(before, after);
    let comments = part(&s, "word/comments.xml");
    assert!(comments.contains(r#"<w:comment w:id="0" w:author="Casey Approver" w:initials="CA">"#));
    assert!(!comments.contains("w:date"), "no date was given");
    assert_eq!(count(&comments, "<w:p>"), 2, "one paragraph per line");
    assert_eq!(count(&comments, "<w:annotationRef/>"), 1);
    let types = part(&s, "[Content_Types].xml");
    assert!(types.contains(r#"<Override PartName="/word/comments.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.comments+xml"/>"#));
    let rels = part(&s, "word/_rels/document.xml.rels");
    assert!(rels.contains("relationships/comments\" Target=\"comments.xml\""));
    // the comment styles were missing and were added
    let styles = part(&s, "word/styles.xml");
    assert!(styles.contains(r#"w:styleId="CommentText""#));
    assert!(styles.contains(r#"w:styleId="CommentReference""#));
    assert!(r.items.iter().any(|i| i.what == "part"));
    // a plain comment needs no thread records: none are invented
    assert_eq!(
        changed(&s),
        [
            "[Content_Types].xml",
            "word/_rels/document.xml.rels",
            "word/comments.xml",
            "word/document.xml",
            "word/styles.xml"
        ]
    );
    verify_passes(&s);
    let c = &list(&s, "comments")[0];
    assert_eq!(c["author"], "Casey Approver");
    assert_eq!(c["anchor"], "annual fee");
    assert_eq!(c["at"], "body/p2");
    assert_eq!(c["text"], "Please confirm.\nThe board asked.");
    assert!(c.get("resolved").is_none());

    // resolving it is what needs a record: the part and the paragraph id
    // it hangs on are written then
    commit(&mut s, json!({"op": "resolve_comment", "comment": 0}));
    let ext = part(&s, "word/commentsExtended.xml");
    assert!(
        ext.ends_with(r#"<w15:commentEx w15:paraId="00000001" w15:done="1"/></w15:commentsEx>"#),
        "{ext}"
    );
    assert!(part(&s, "word/comments.xml").contains(r#"<w:p w14:paraId="00000001"><w:pPr><w:pStyle w:val="CommentText"/></w:pPr><w:r><w:t>The board asked.</w:t></w:r></w:p></w:comment>"#));
    assert!(part(&s, "[Content_Types].xml").contains("wordprocessingml.commentsExtended+xml"));
    assert!(
        part(&s, "word/_rels/document.xml.rels").contains("2011/relationships/commentsExtended")
    );
    assert_eq!(list(&s, "comments")[0]["resolved"], true);
    verify_passes(&s);
    // a second comment now gets its record with it
    commit(
        &mut s,
        json!({"op": "add_comment", "target": {"text": "liability cap"}, "text": "And this?", "author": "Casey Approver"}),
    );
    assert_eq!(
        count(&part(&s, "word/commentsExtended.xml"), "<w15:commentEx "),
        2
    );
    verify_passes(&s);
}

#[test]
fn a_comment_can_cover_whole_paragraphs_and_is_refused_in_a_header() {
    let d = doc(&format!("{}{}{}", p("One."), p("Two."), p("Three."))).header(1, &p("Header text"));
    let mut s = d.session();
    commit(
        &mut s,
        json!({"op": "add_comment", "target": "p2-p3", "text": "Both.", "author": "A", "date": "2026-07-13T09:00:00Z"}),
    );
    let after = main(&s);
    assert!(after.contains(r#"<w:p><w:commentRangeStart w:id="0"/><w:r><w:t xml:space="preserve">Two.</w:t></w:r></w:p>"#), "{after}");
    assert!(after.contains(r#"Three.</w:t></w:r><w:commentRangeEnd w:id="0"/><w:r><w:commentReference w:id="0"/></w:r></w:p>"#), "{after}");
    assert_eq!(list(&s, "comments")[0]["anchor"], "Two.Three.");
    assert!(part(&s, "word/comments.xml").contains(r#"w:date="2026-07-13T09:00:00Z""#));
    verify_passes(&s);
    let r = refused(
        &mut s,
        json!({"op": "add_comment", "target": {"text": "Header text"}, "text": "x", "author": "A"}),
    );
    assert_eq!(kind(&r), "unsupported_structure");
    for bad in [
        json!({"op": "add_comment", "target": "p1", "text": "x", "author": "A", "date": "13 July"}),
        json!({"op": "add_comment", "target": "p1", "text": "x", "author": " "}),
        json!({"op": "add_comment", "target": "p1", "text": "", "author": "A"}),
    ] {
        assert_eq!(kind(&refused(&mut s, bad)), "invalid_op");
    }
}

#[test]
fn a_reply_joins_the_thread_and_resolving_marks_its_first_comment() {
    let mut s = threads_session();
    let untouched = comment(0, "Alice Editor", "1000000A", "Please confirm the price.");
    commit(
        &mut s,
        json!([
            {"op": "reply_comment", "comment": {"text": "legal review"}, "text": "Legal signed off.", "author": "Dana Counsel", "initials": "DC", "date": "2026-07-13T09:00:00Z"},
            {"op": "resolve_comment", "comment": 2},
        ]),
    );
    let comments = part(&s, "word/comments.xml");
    assert!(
        comments.contains(&untouched),
        "other comments keep every byte"
    );
    assert!(comments.contains(r#"<w:comment w:id="3" w:author="Dana Counsel" w:date="2026-07-13T09:00:00Z" w:initials="DC"><w:p w14:paraId="1000000D"><w:pPr><w:pStyle w:val="CommentText"/></w:pPr>"#), "{comments}");
    let ext = part(&s, "word/commentsExtended.xml");
    assert!(
        ext.contains(r#"<w15:commentEx w15:paraId="1000000C" w15:done="1"/>"#),
        "{ext}"
    );
    assert!(ext.contains(
        r#"<w15:commentEx w15:paraId="1000000D" w15:paraIdParent="1000000C" w15:done="0"/>"#
    ));
    // the reply has its own marks, around the same words
    let body = main(&s);
    assert!(body.contains(r#"<w:commentRangeStart w:id="2"/><w:commentRangeStart w:id="3"/><w:r><w:t>liability cap</w:t></w:r><w:commentRangeEnd w:id="2"/><w:commentRangeEnd w:id="3"/>"#), "{body}");
    assert!(body.contains(&format!("{}{}", reference(2), reference(3))));
    let all = list(&s, "comments");
    assert_eq!(all[2]["replies"], json!(["3"]));
    assert_eq!(all[2]["resolved"], true);
    assert_eq!(all[3]["reply_to"], "2");
    assert_eq!(
        all[3]["resolved"], true,
        "a reply is resolved with its thread"
    );
    // no styles were touched: the new comment is written like the others
    assert_eq!(
        changed(&s),
        [
            "word/comments.xml",
            "word/commentsExtended.xml",
            "word/document.xml"
        ]
    );
    verify_passes(&s);

    // an answer to a reply joins the same thread; reopening works on a reply
    let r = commit(
        &mut s,
        json!([
            {"op": "reply_comment", "comment": 3, "text": "Noted.", "author": "Casey Approver"},
            {"op": "resolve_comment", "comment": 3, "resolved": false},
        ]),
    );
    assert!(r.warnings.iter().any(|w| w.contains("is a reply")));
    let all = list(&s, "comments");
    assert_eq!(all[4]["reply_to"], "2");
    assert!(all[2].get("resolved").is_none());
    assert_eq!(
        kind(&refused(
            &mut s,
            json!({"op": "resolve_comment", "comment": 2, "resolved": false})
        )),
        "invalid_op"
    );
    verify_passes(&s);
}

#[test]
fn editing_a_comment_keeps_its_thread_attached() {
    let mut s = threads_session();
    let r = commit(
        &mut s,
        json!({"op": "edit_comment", "comment": 0, "append": "Weekend cover is extra."}),
    );
    assert_eq!(r.items[0].what, "comment_text");
    let comments = part(&s, "word/comments.xml");
    assert!(comments.contains(r#"<w:t>Please confirm the price.</w:t></w:r></w:p><w:p w14:paraId="1000000D"><w:pPr><w:pStyle w:val="CommentText"/></w:pPr><w:r><w:t>Weekend cover is extra.</w:t></w:r></w:p></w:comment>"#), "{comments}");
    // thread records follow the comment's last paragraph
    let ext = part(&s, "word/commentsExtended.xml");
    assert!(
        ext.contains(r#"<w15:commentEx w15:paraId="1000000D" w15:done="1"/>"#),
        "{ext}"
    );
    assert!(ext.contains(r#"w15:paraId="1000000B" w15:paraIdParent="1000000D""#));
    let all = list(&s, "comments");
    assert_eq!(all[0]["replies"], json!(["1"]));
    assert_eq!(all[0]["resolved"], true);
    assert_eq!(
        changed(&s),
        ["word/comments.xml", "word/commentsExtended.xml"]
    );
    verify_passes(&s);

    // replacing the text collapses it to what was asked for
    commit(
        &mut s,
        json!({"op": "edit_comment", "comment": {"text": "weekend cover"}, "text": "Please confirm the fee."}),
    );
    let all = list(&s, "comments");
    assert_eq!(all[0]["text"], "Please confirm the fee.");
    assert_eq!(all[0]["replies"], json!(["1"]));
    assert_eq!(all[0]["author"], "Alice Editor");
    let ext = part(&s, "word/commentsExtended.xml");
    assert!(
        ext.contains(r#"<w15:commentEx w15:paraId="1000000A" w15:done="1"/>"#),
        "{ext}"
    );
    verify_passes(&s);
    for bad in [
        json!({"op": "edit_comment", "comment": 0}),
        json!({"op": "edit_comment", "comment": 0, "text": "a", "append": "b"}),
        json!({"op": "edit_comment", "comment": 0, "text": "Please confirm the fee."}),
    ] {
        assert_eq!(kind(&refused(&mut s, bad)), "invalid_op");
    }
}

#[test]
fn deleting_a_thread_takes_its_replies_marks_and_records() {
    let mut s = threads_session();
    let kept = comment(2, "Casey Approver", "1000000C", "Legal review is pending.");
    let r = commit(&mut s, json!({"op": "delete_comment", "comment": 0}));
    assert_eq!(r.items.len(), 2, "the comment and its reply");
    let comments = part(&s, "word/comments.xml");
    assert!(comments.ends_with(&format!("{kept}</w:comments>")));
    assert!(!comments.contains("Alice Editor") && !comments.contains("Bob Reviewer"));
    let body = main(&s);
    assert!(body.contains(r#"<w:p><w:r><w:t xml:space="preserve">The </w:t></w:r><w:r><w:t>annual fee</w:t></w:r><w:r><w:t xml:space="preserve"> is fixed.</w:t></w:r></w:p>"#), "{body}");
    assert!(body.contains(r#"<w:commentRangeStart w:id="2"/><w:r><w:t>liability cap</w:t></w:r><w:commentRangeEnd w:id="2"/>"#));
    assert_eq!(
        part(&s, "word/commentsExtended.xml")
            .split("<w15:commentEx ")
            .count()
            - 1,
        1
    );
    assert_eq!(list(&s, "comments").len(), 1);
    verify_passes(&s);
}

#[test]
fn a_single_reply_can_be_deleted_and_a_thread_is_never_left_headless() {
    let mut s = threads_session();
    let r = refused(
        &mut s,
        json!({"op": "delete_comment", "comment": 0, "thread": false}),
    );
    assert_eq!(kind(&r), "unsupported_structure");
    assert_eq!(r.options[0].ops[0]["thread"], true);
    commit(&mut s, json!({"op": "delete_comment", "comment": 1}));
    let all = list(&s, "comments");
    assert_eq!(all.len(), 2);
    assert!(all[0].get("replies").is_none());
    assert_eq!(all[0]["resolved"], true);
    let body = main(&s);
    assert!(body.contains(r#"<w:commentRangeStart w:id="0"/><w:r><w:t>annual fee</w:t></w:r><w:commentRangeEnd w:id="0"/>"#), "{body}");
    verify_passes(&s);
    // a reply with "thread": true takes the whole thread
    let mut s = threads_session();
    commit(
        &mut s,
        json!({"op": "delete_comment", "comment": {"author": "Bob Reviewer"}, "thread": true}),
    );
    assert_eq!(list(&s, "comments").len(), 1);
    verify_passes(&s);
}

#[test]
fn a_comment_is_named_by_id_or_by_its_words_and_never_guessed() {
    let mut s = threads_session();
    let r = refused(&mut s, json!({"op": "delete_comment", "comment": 9}));
    assert_eq!(kind(&r), "target_not_found");
    assert!(r
        .options
        .iter()
        .any(|o| !o.ops.is_empty() && o.ops[0]["comment"] == 2));
    let r = refused(
        &mut s,
        json!({"op": "resolve_comment", "comment": {"text": "e"}}),
    );
    assert_eq!(kind(&r), "ambiguous_target");
    // three comments contain "e", but two are in a thread that is already
    // resolved: only the option that would run is offered
    assert_eq!(r.options.len(), 1, "{:?}", r.options);
    assert_eq!(r.options[0].ops[0]["comment"], 2);
    let r = refused(
        &mut s,
        json!({"op": "resolve_comment", "comment": {"text": "price", "colour": 1}}),
    );
    assert_eq!(kind(&r), "invalid_op");
    // "comment:2" and "2" are the id
    commit(
        &mut s,
        json!({"op": "resolve_comment", "comment": "comment:2"}),
    );
    assert_eq!(list(&s, "comments")[2]["resolved"], true);
}

#[test]
fn comment_ops_pass_a_comments_only_restriction_and_notes_do_not() {
    let d = plain().settings(r#"<w:documentProtection w:edit="comments" w:enforcement="1"/>"#);
    let mut s = d.session();
    commit(
        &mut s,
        json!({"op": "add_comment", "target": {"text": "liability cap"}, "text": "Check.", "author": "A"}),
    );
    let r = refused(
        &mut s,
        json!({"op": "add_note", "kind": "footnote", "after": {"text": "liability cap"}, "text": "n"}),
    );
    assert_eq!(kind(&r), "protected_content");
    let r = refused(
        &mut s,
        json!({"op": "add_bookmark", "target": {"text": "liability cap"}, "name": "Cap"}),
    );
    assert_eq!(kind(&r), "protected_content");
    // a setting is not content
    commit(&mut s, json!({"op": "update_fields_on_open"}));
}

#[test]
fn verify_reports_comments_and_notes_that_lost_their_other_half() {
    let d = doc(&p("Text."))
        .comments(&comment(4, "A", "1000000A", "Orphan."))
        .footnotes(r#"<w:footnote w:id="1"><w:p><w:r><w:footnoteRef/></w:r><w:r><w:t> Lost.</w:t></w:r></w:p></w:footnote>"#);
    let s = d.session();
    let c = check(&s, "docx.comments");
    assert_eq!(c["status"], "fail");
    assert!(c["locations"][0].as_str().unwrap().contains("comment 4"));
    let c = check(&s, "docx.notes");
    assert_eq!(c["status"], "fail");
    assert!(c["locations"][0].as_str().unwrap().contains("footnote:1"));
    // stale thread records
    let mut s = threads_session();
    assert_eq!(check(&s, "docx.comment_threads")["status"], "pass");
    commit(&mut s, json!({"op": "delete_comment", "comment": 2}));
    assert_eq!(check(&s, "docx.comment_threads")["status"], "pass");
}

// ---------------------------------------------------------------- notes

#[test]
fn a_first_footnote_creates_the_part_its_separators_and_its_styles() {
    let d = plain().settings("");
    let mut s = d.session();
    let r = commit(
        &mut s,
        json!({"op": "add_note", "kind": "footnote", "after": {"text": "annual fee"}, "text": "Agreed on July 10."}),
    );
    let body = main(&s);
    assert!(body.contains(r#"<w:r><w:t xml:space="preserve">The annual fee</w:t></w:r><w:r><w:rPr><w:rStyle w:val="FootnoteReference"/></w:rPr><w:footnoteReference w:id="1"/></w:r><w:r><w:t xml:space="preserve"> is $24,000"#), "{body}");
    let notes = part(&s, "word/footnotes.xml");
    assert!(notes.contains(r#"<w:footnote w:type="separator" w:id="-1">"#));
    assert!(notes.contains(r#"<w:footnote w:type="continuationSeparator" w:id="0">"#));
    assert!(notes.contains(r#"<w:footnote w:id="1"><w:p><w:pPr><w:pStyle w:val="FootnoteText"/></w:pPr><w:r><w:rPr><w:rStyle w:val="FootnoteReference"/></w:rPr><w:footnoteRef/></w:r><w:r><w:t xml:space="preserve"> Agreed on July 10.</w:t></w:r></w:p></w:footnote>"#), "{notes}");
    assert!(part(&s, "[Content_Types].xml").contains("wordprocessingml.footnotes+xml"));
    assert!(part(&s, "word/_rels/document.xml.rels")
        .contains("relationships/footnotes\" Target=\"footnotes.xml\""));
    let styles = part(&s, "word/styles.xml");
    assert!(
        styles.contains(r#"w:styleId="FootnoteText""#)
            && styles.contains(r#"w:styleId="FootnoteReference""#)
    );
    // the settings name the separators, in schema order
    let settings = part(&s, "word/settings.xml");
    assert!(settings.contains(r#"<w:defaultTabStop w:val="720"/><w:footnotePr><w:footnote w:id="-1"/><w:footnote w:id="0"/></w:footnotePr></w:settings>"#), "{settings}");
    assert_eq!(r.items.last().unwrap().location, "body/p2");
    let n = &list(&s, "notes")[0];
    assert_eq!(n["story"], "footnote:1");
    assert_eq!(n["kind"], "footnote");
    assert_eq!(n["text"], "Agreed on July 10.");
    assert_eq!(n["referenced_at"], "body/p2");
    verify_passes(&s);

    // an endnote next to it, by paragraph address: at the paragraph's end
    commit(
        &mut s,
        json!({"op": "add_note", "kind": "endnote", "after": "p3", "text": "Source: the agreement."}),
    );
    assert!(main(&s).contains(r#"one year of fees.</w:t></w:r><w:r><w:rPr><w:rStyle w:val="EndnoteReference"/></w:rPr><w:endnoteReference w:id="1"/></w:r></w:p>"#));
    assert!(part(&s, "word/endnotes.xml").contains("<w:endnoteRef/>"));
    verify_passes(&s);
}

fn noted() -> Doc {
    doc(&format!(
        "{}{}",
        r#"<w:p><w:r><w:t>Original agreement</w:t></w:r><w:r><w:rPr><w:vertAlign w:val="superscript"/></w:rPr><w:footnoteReference w:id="1"/></w:r><w:r><w:t xml:space="preserve"> dated January 2025.</w:t></w:r></w:p>"#,
        p("The renewal approval is on file."),
    ))
    .styles()
    .footnotes(r#"<w:footnote w:id="1"><w:p><w:r><w:footnoteRef/></w:r><w:r><w:t xml:space="preserve"> The original remains on file.</w:t></w:r></w:p></w:footnote>"#)
}

#[test]
fn a_new_note_is_written_like_the_notes_the_document_has() {
    let mut s = noted().session();
    commit(
        &mut s,
        json!({"op": "add_note", "kind": "footnote", "after": {"text": "renewal approval"}, "text": "Finance approved it."}),
    );
    let body = main(&s);
    assert!(body.contains(r#"<w:r><w:t xml:space="preserve">The renewal approval</w:t></w:r><w:r><w:rPr><w:vertAlign w:val="superscript"/></w:rPr><w:footnoteReference w:id="2"/></w:r><w:r><w:t xml:space="preserve"> is on file.</w:t></w:r>"#), "{body}");
    let notes = part(&s, "word/footnotes.xml");
    assert!(notes.ends_with(r#"<w:footnote w:id="2"><w:p><w:r><w:footnoteRef/></w:r><w:r><w:t xml:space="preserve"> Finance approved it.</w:t></w:r></w:p></w:footnote></w:footnotes>"#), "{notes}");
    // nothing but the two parts: no style was added
    assert_eq!(changed(&s), ["word/document.xml", "word/footnotes.xml"]);
    verify_passes(&s);
    assert_eq!(list(&s, "notes").len(), 2);
}

#[test]
fn a_tracked_note_is_an_insertion_in_the_text_and_in_the_note() {
    let mut s = noted().session();
    let r = commit(
        &mut s,
        json!({"op": "add_note", "kind": "footnote", "after": {"text": "on file.", "story": "body"}, "text": "Tracked.", "track": {"author": "Rae", "date": "2026-07-13T09:00:00Z"}}),
    );
    let body = main(&s);
    assert!(body.contains(r#"<w:ins w:id="1" w:author="Rae" w:date="2026-07-13T09:00:00Z"><w:r><w:rPr><w:vertAlign w:val="superscript"/></w:rPr><w:footnoteReference w:id="2"/></w:r></w:ins></w:p>"#), "{body}");
    let notes = part(&s, "word/footnotes.xml");
    assert!(notes.contains(r#"<w:footnote w:id="2"><w:p><w:ins w:id="2" w:author="Rae" w:date="2026-07-13T09:00:00Z"><w:r><w:footnoteRef/></w:r><w:r><w:t xml:space="preserve"> Tracked.</w:t></w:r></w:ins></w:p></w:footnote>"#), "{notes}");
    assert_eq!(
        r.items[0].after.as_ref().unwrap()["revisions"],
        json!([1, 2])
    );
    verify_passes(&s);
}

#[test]
fn a_note_is_edited_in_place_and_deleted_with_its_reference() {
    let mut s = noted().session();
    commit(
        &mut s,
        json!({"op": "edit_note", "note": "footnote:1", "text": "The original stays on file."}),
    );
    assert!(part(&s, "word/footnotes.xml").contains(r#"<w:r><w:footnoteRef/></w:r><w:r><w:t xml:space="preserve"> The original stays on file.</w:t></w:r>"#));
    assert_eq!(
        kind(&refused(
            &mut s,
            json!({"op": "edit_note", "note": "footnote:1", "text": "The original stays on file."})
        )),
        "invalid_op"
    );
    assert_eq!(
        kind(&refused(
            &mut s,
            json!({"op": "edit_note", "note": "footnote:7", "text": "x"})
        )),
        "target_not_found"
    );
    assert_eq!(
        kind(&refused(
            &mut s,
            json!({"op": "edit_note", "note": "the first", "text": "x"})
        )),
        "invalid_op"
    );
    assert_eq!(
        kind(&refused(
            &mut s,
            json!({"op": "edit_note", "note": "footnote:1", "text": "two\nlines"})
        )),
        "unsupported_structure"
    );
    // tracked: a deletion and an insertion of the words that differ
    commit(
        &mut s,
        json!({"op": "edit_note", "note": "footnote:1", "text": "The original stays in the archive.", "track": {"author": "Rae"}}),
    );
    let notes = part(&s, "word/footnotes.xml");
    assert!(
        notes.contains("<w:delText xml:space=\"preserve\">on file</w:delText>")
            || notes.contains("<w:delText>on file</w:delText>"),
        "{notes}"
    );
    assert_eq!(
        list(&s, "notes")[0]["text"],
        "The original stays in the archive."
    );
    verify_passes(&s);

    let mut s = noted().session();
    let r = commit(&mut s, json!({"op": "delete_note", "note": "footnote:1"}));
    assert_eq!(
        r.items[0].before,
        Some(json!("The original remains on file."))
    );
    assert!(main(&s).contains(r#"<w:r><w:t>Original agreement</w:t></w:r><w:r><w:t xml:space="preserve"> dated January 2025.</w:t></w:r>"#));
    assert!(!part(&s, "word/footnotes.xml").contains(r#"w:id="1""#));
    assert!(list(&s, "notes").is_empty());
    verify_passes(&s);

    // tracked: the reference is a pending deletion, the note stays
    let mut s = noted().session();
    commit(
        &mut s,
        json!({"op": "delete_note", "note": "footnote:1", "track": {"author": "Rae"}}),
    );
    assert!(main(&s).contains(r#"<w:del w:id="1" w:author="Rae"><w:r><w:rPr><w:vertAlign w:val="superscript"/></w:rPr><w:footnoteReference w:id="1"/></w:r></w:del>"#));
    assert_eq!(list(&s, "notes").len(), 1);
    verify_passes(&s);
    assert_eq!(
        kind(&refused(
            &mut s,
            json!({"op": "delete_note", "note": "footnote:1", "track": {"author": "Rae"}})
        )),
        "invalid_op"
    );
}

// ---------------------------------------------------------------- fields

const FIELD: &str = r#"<w:p><w:r><w:t xml:space="preserve">Field result: </w:t></w:r><w:r><w:fldChar w:fldCharType="begin"/></w:r><w:r><w:instrText xml:space="preserve"> REF Term </w:instrText></w:r><w:r><w:fldChar w:fldCharType="separate"/></w:r><w:r><w:t>master term</w:t></w:r><w:r><w:fldChar w:fldCharType="end"/></w:r><w:r><w:t xml:space="preserve"> follows.</w:t></w:r></w:p>"#;

fn fielded() -> Doc {
    doc(&format!(
        "{}{}{}{}{}{}",
        heading(1, "Report"),
        FIELD,
        r#"<w:p><w:r><w:t xml:space="preserve">Defined term: </w:t></w:r><w:bookmarkStart w:id="7" w:name="Term"/><w:r><w:rPr><w:b/></w:rPr><w:t>master term</w:t></w:r><w:bookmarkEnd w:id="7"/></w:p>"#,
        p("Current page:"),
        r#"<w:p><w:r><w:t xml:space="preserve">Pages: </w:t></w:r><w:fldSimple w:instr=" NUMPAGES "><w:r><w:t>3</w:t></w:r></w:fldSimple><w:r><w:t>.</w:t></w:r></w:p>"#,
        p("Contents"),
    ))
    .styles()
    .settings("")
}

#[test]
fn text_next_to_a_field_is_edited_without_touching_the_field() {
    let mut s = fielded().session();
    commit(
        &mut s,
        json!({"op": "replace_text", "target": {"text": "Field result:"}, "with": "Cross-reference result:"}),
    );
    let body = main(&s);
    assert!(
        body.contains(&FIELD.replace("Field result: ", "Cross-reference result: ")),
        "{body}"
    );
    // an edit that reaches into the stored result names the field
    let r = refused(
        &mut s,
        json!({"op": "replace_text", "target": {"text": "result: master"}, "with": "outcome - main"}),
    );
    assert_eq!(kind(&r), "unsupported_structure");
    assert!(
        r.why
            .contains("REF field (REF Term; it now shows 'master term')"),
        "{}",
        r.why
    );
    assert!(r.why.contains("set_field_result"));
    assert!(r.options.iter().any(|o| o.call.is_some()));
    // inside the result alone the edit is allowed, with a warning
    let r = commit(
        &mut s,
        json!({"op": "replace_text", "target": {"text": "master term", "paragraph": "p2"}, "with": "main term"}),
    );
    assert!(r
        .warnings
        .iter()
        .any(|w| w.contains("stored result of a REF field")));
}

#[test]
fn a_stored_field_result_is_set_only_when_asked() {
    let mut s = fielded().session();
    let before = main(&s);
    let r = commit(
        &mut s,
        json!({"op": "set_field_result", "field": {"paragraph": "p2"}, "result": "chief term"}),
    );
    assert_eq!(r.items[0].before, Some(json!("master term")));
    assert_eq!(
        main(&s),
        before.replacen(
            "<w:t>master term</w:t></w:r><w:r><w:fldChar",
            "<w:t>chief term</w:t></w:r><w:r><w:fldChar",
            1
        )
    );
    assert!(r.warnings.iter().any(|w| w.contains("Word replaces it")));
    // a simple field, by id
    commit(
        &mut s,
        json!({"op": "set_field_result", "field": "f2", "result": "12"}),
    );
    assert!(main(&s)
        .contains(r#"<w:fldSimple w:instr=" NUMPAGES "><w:r><w:t>12</w:t></w:r></w:fldSimple>"#));
    let f = list(&s, "fields");
    assert_eq!(f[0]["id"], "f1");
    assert_eq!(f[0]["result"], "chief term");
    assert_eq!(f[1]["result"], "12");
    for (op, k) in [
        (
            json!({"op": "set_field_result", "field": "f2", "result": "12"}),
            "invalid_op",
        ),
        (
            json!({"op": "set_field_result", "field": "f9", "result": "x"}),
            "target_not_found",
        ),
        (
            json!({"op": "set_field_result", "field": {"story": "body"}, "result": "x"}),
            "ambiguous_target",
        ),
        (
            json!({"op": "set_field_result", "field": "third", "result": "x"}),
            "invalid_op",
        ),
    ] {
        let r = refused(&mut s, op);
        assert_eq!(kind(&r), k, "{}", r.why);
    }
    let r = refused(
        &mut s,
        json!({"op": "set_field_result", "field": {"story": "body"}, "result": "x"}),
    );
    assert_eq!(r.options[0].ops[0]["field"], "f1");
    verify_passes(&s);
}

#[test]
fn fields_are_inserted_complete_dirty_and_outside_other_fields() {
    let mut s = fielded().session();
    let r = commit(
        &mut s,
        json!([
            {"op": "insert_field", "after": {"text": "Current page:"}, "field": "PAGE", "text_before": " "},
            {"op": "insert_field", "before": {"text": "Defined term:"}, "field": "DATE", "format": "MMMM d, yyyy", "result": "July 13, 2026"},
            {"op": "insert_field", "after": {"text": "master term", "paragraph": "p2"}, "field": "ref", "bookmark": "term"},
        ]),
    );
    let body = main(&s);
    let field = |instr: &str, result: &str| {
        format!(
            r#"<w:r><w:fldChar w:fldCharType="begin" w:dirty="true"/></w:r><w:r><w:instrText xml:space="preserve"> {instr} </w:instrText></w:r><w:r><w:fldChar w:fldCharType="separate"/></w:r>{}<w:r><w:fldChar w:fldCharType="end"/></w:r>"#,
            if result.is_empty() {
                String::new()
            } else {
                format!("<w:r><w:t>{result}</w:t></w:r>")
            }
        )
    };
    assert!(body.contains(&format!(
        r#"<w:r><w:t xml:space="preserve">Current page:</w:t></w:r><w:r><w:t xml:space="preserve"> </w:t></w:r>{}</w:p>"#,
        field("PAGE", "1")
    )), "{body}");
    assert!(
        body.contains(&format!(
            r#"<w:p>{}<w:r><w:t xml:space="preserve">Defined term: </w:t></w:r>"#,
            field(r#"DATE \@ "MMMM d, yyyy""#, "July 13, 2026")
        )),
        "{body}"
    );
    // after the end of a field's result: behind the field, not inside it;
    // the stored result is the bookmark's text; the field is the one asked
    // for, a plain REF (no \h switch), as Word's Insert Field writes it
    assert!(body.contains(&format!(
        r#"<w:r><w:t>master term</w:t></w:r><w:r><w:fldChar w:fldCharType="end"/></w:r>{}<w:r><w:t xml:space="preserve"> follows.</w:t></w:r>"#,
        field("REF Term", "master term")
    )), "{body}");
    assert_eq!(r.items[2].after.as_ref().unwrap()["field"], "REF Term");
    let f = list(&s, "fields");
    assert_eq!(f.len(), 5);
    assert_eq!(f[1]["dirty"], true);
    assert!(f[0].get("dirty").is_none());
    verify_passes(&s);

    for (op, k) in [
        // the middle of a stored result
        (
            json!({"op": "insert_field", "after": {"text": "master", "paragraph": "p2", "occurrence": 1}, "field": "PAGE"}),
            "unsupported_structure",
        ),
        (
            json!({"op": "insert_field", "after": "p4", "field": "REF", "bookmark": "Nope"}),
            "target_not_found",
        ),
        (
            json!({"op": "insert_field", "after": "p4", "field": "REF"}),
            "invalid_op",
        ),
        (
            json!({"op": "insert_field", "after": "p4", "field": "PAGENUMBER"}),
            "invalid_op",
        ),
        (
            json!({"op": "insert_field", "after": "p4", "field": "PAGE", "format": "MMMM"}),
            "invalid_op",
        ),
        (
            json!({"op": "insert_field", "after": "p4", "field": "REF Nope \\h"}),
            "target_not_found",
        ),
        (json!({"op": "insert_field", "field": "PAGE"}), "invalid_op"),
        (
            json!({"op": "insert_field", "after": "p4", "before": "p4", "field": "PAGE"}),
            "invalid_op",
        ),
        (
            json!({"op": "insert_field", "after": "p4", "field": "TOC", "levels": "3-1"}),
            "invalid_op",
        ),
    ] {
        let r = refused(&mut s, op.clone());
        assert_eq!(kind(&r), k, "{op}: {}", r.why);
    }
    let r = refused(
        &mut s,
        json!({"op": "insert_field", "after": "p4", "field": "REF", "bookmark": "Nope"}),
    );
    assert!(r
        .options
        .iter()
        .any(|o| !o.ops.is_empty() && o.ops[0]["bookmark"] == "Term"));
}

#[test]
fn a_table_of_contents_is_a_paragraph_of_its_own() {
    let mut s = fielded().session();
    let r = commit(
        &mut s,
        json!([
            {"op": "insert_field", "after": {"text": "Contents"}, "field": "TOC", "levels": "1-2"},
            {"op": "insert_field", "after": {"text": "Pages:"}, "field": "STYLEREF \"heading 1\"", "track": {"author": "Rae"}},
            {"op": "update_fields_on_open"},
        ]),
    );
    let body = main(&s);
    assert!(body.contains(r#"Contents</w:t></w:r></w:p><w:p><w:r><w:fldChar w:fldCharType="begin" w:dirty="true"/></w:r><w:r><w:instrText xml:space="preserve"> TOC \o "1-2" \h \z \u </w:instrText></w:r><w:r><w:fldChar w:fldCharType="separate"/></w:r><w:r><w:t>Update this field to build the table of contents.</w:t></w:r><w:r><w:fldChar w:fldCharType="end"/></w:r></w:p>"#), "{body}");
    assert_eq!(r.items[0].location, "body/p7");
    // a tracked field is one insertion
    assert!(body.contains(r#"<w:r><w:t xml:space="preserve">Pages:</w:t></w:r><w:ins w:id="1" w:author="Rae"><w:r><w:fldChar w:fldCharType="begin" w:dirty="true"/></w:r><w:r><w:instrText xml:space="preserve"> STYLEREF "heading 1" </w:instrText></w:r><w:r><w:fldChar w:fldCharType="separate"/></w:r><w:r><w:fldChar w:fldCharType="end"/></w:r></w:ins><w:r><w:t xml:space="preserve"> </w:t></w:r><w:fldSimple"#), "{body}");
    assert!(r.warnings.iter().any(|w| w.contains("no stored result")));
    // the setting sits where the schema wants it
    let settings = part(&s, "word/settings.xml");
    assert!(
        settings.contains(
            r#"<w:defaultTabStop w:val="720"/><w:updateFields w:val="true"/></w:settings>"#
        ),
        "{settings}"
    );
    verify_passes(&s);
    assert_eq!(
        kind(&refused(&mut s, json!({"op": "update_fields_on_open"}))),
        "invalid_op"
    );
    commit(
        &mut s,
        json!({"op": "update_fields_on_open", "enabled": false}),
    );
    assert!(!part(&s, "word/settings.xml").contains("updateFields"));
    // a multi-paragraph field's result is left to Word
    let d = doc(
        r#"<w:p><w:r><w:fldChar w:fldCharType="begin"/></w:r><w:r><w:instrText> TOC \o "1-3" </w:instrText></w:r><w:r><w:fldChar w:fldCharType="separate"/></w:r><w:r><w:t>One</w:t></w:r></w:p><w:p><w:r><w:t>Two</w:t></w:r><w:r><w:fldChar w:fldCharType="end"/></w:r></w:p>"#,
    );
    let mut s = d.session();
    let r = refused(
        &mut s,
        json!({"op": "set_field_result", "field": "f1", "result": "x"}),
    );
    assert_eq!(kind(&r), "unsupported_structure");
    assert_eq!(r.options[0].ops[0]["op"], "update_fields_on_open");
    let r = refused(
        &mut s,
        json!({"op": "add_note", "kind": "footnote", "after": {"text": "One"}, "text": "n"}),
    );
    assert_eq!(kind(&r), "unsupported_structure");
}

// ---------------------------------------------------------------- captions

fn seq(n: u32) -> String {
    format!(
        r#"<w:p><w:pPr><w:pStyle w:val="Caption"/></w:pPr><w:r><w:t xml:space="preserve">Figure </w:t></w:r><w:fldSimple w:instr=" SEQ Figure \* ARABIC "><w:r><w:t>{n}</w:t></w:r></w:fldSimple><w:r><w:t>: Old {n}</w:t></w:r></w:p>"#
    )
}

fn figures() -> Doc {
    doc(&format!(
        "{}{}{}{}{}{}",
        p("First picture:"),
        seq(1),
        p("Supplier badge picture:"),
        p("Last picture:"),
        seq(2),
        r#"<w:tbl><w:tr><w:tc><w:p><w:r><w:t>A</w:t></w:r></w:p></w:tc></w:tr></w:tbl><w:p/>"#,
    ))
    .styles()
}

#[test]
fn a_caption_is_numbered_after_those_before_it_and_renumbers_the_rest() {
    let mut s = figures().session();
    let r = commit(
        &mut s,
        json!({"op": "add_caption", "target": {"text": "Supplier badge picture:"}, "label": "Figure", "text": "Supplier badge"}),
    );
    let body = main(&s);
    assert!(body.contains(r#"Supplier badge picture:</w:t></w:r></w:p><w:p><w:pPr><w:pStyle w:val="Caption"/></w:pPr><w:r><w:t xml:space="preserve">Figure </w:t></w:r><w:r><w:fldChar w:fldCharType="begin" w:dirty="true"/></w:r><w:r><w:instrText xml:space="preserve"> SEQ Figure \* ARABIC </w:instrText></w:r><w:r><w:fldChar w:fldCharType="separate"/></w:r><w:r><w:t>2</w:t></w:r><w:r><w:fldChar w:fldCharType="end"/></w:r><w:r><w:t>: Supplier badge</w:t></w:r></w:p>"#), "{body}");
    // the caption that followed is now number 3
    assert!(body.contains(r#"<w:fldSimple w:instr=" SEQ Figure \* ARABIC "><w:r><w:t>3</w:t></w:r></w:fldSimple><w:r><w:t>: Old 2</w:t></w:r>"#), "{body}");
    let made = r.items.iter().find(|i| i.what == "caption").unwrap();
    assert_eq!(made.location, "body/p4");
    assert_eq!(
        made.after.as_ref().unwrap()["text"],
        "Figure 2: Supplier badge"
    );
    assert!(r.items.iter().any(|i| i.what == "style"));
    let renumbered = r.items.iter().find(|i| i.what == "caption_number").unwrap();
    assert_eq!(renumbered.location, "body/p6");
    assert_eq!(
        (renumbered.before.clone(), renumbered.after.clone()),
        (Some(json!("2")), Some(json!("3")))
    );
    // the Caption style was missing in this style sheet and was added
    assert!(part(&s, "word/styles.xml").contains(r#"<w:style w:type="paragraph" w:styleId="Caption"><w:name w:val="caption"/><w:basedOn w:val="Normal"/>"#));
    verify_passes(&s);

    // a table takes its caption above, and Table captions count on their own
    let r = commit(
        &mut s,
        json!({"op": "add_caption", "target": "t1", "label": "Table", "text": "Values", "track": {"author": "Rae"}}),
    );
    let body = main(&s);
    assert!(
        body.contains(r#"<w:t>: Values</w:t></w:r></w:ins></w:p><w:tbl>"#),
        "{body}"
    );
    assert!(body.contains(r#"<w:pPr><w:pStyle w:val="Caption"/><w:rPr><w:ins w:id="1" w:author="Rae"/></w:rPr></w:pPr><w:ins w:id="2" w:author="Rae"><w:r><w:t xml:space="preserve">Table </w:t></w:r>"#), "{body}");
    assert_eq!(r.items[0].after.as_ref().unwrap()["number"], 1);
    verify_passes(&s);
    for bad in [
        json!({"op": "add_caption", "target": "t1", "label": "Fig. 1"}),
        json!({"op": "add_caption", "target": "t1", "label": "Table", "position": "left"}),
    ] {
        assert_eq!(kind(&refused(&mut s, bad)), "invalid_op");
    }
    assert_eq!(
        kind(&refused(
            &mut s,
            json!({"op": "add_caption", "target": "t4", "label": "Table"})
        )),
        "target_not_found"
    );
}

#[test]
fn a_cross_reference_to_a_caption_bookmarks_its_label_and_number() {
    let mut s = figures().session();
    let r = commit(
        &mut s,
        json!([
            {"op": "add_caption", "target": {"text": "Supplier badge picture:"}, "label": "Figure", "text": "Supplier badge"},
            {"op": "insert_cross_reference", "after": {"text": "Last picture:"}, "to": {"caption": "Supplier badge"}, "text_before": " see "},
        ]),
    );
    let body = main(&s);
    // the bookmark covers "Figure 2", not the description
    assert!(body.contains(r#"<w:pPr><w:pStyle w:val="Caption"/></w:pPr><w:bookmarkStart w:id="0" w:name="_Ref100000001"/><w:r><w:t xml:space="preserve">Figure </w:t></w:r>"#), "{body}");
    assert!(body.contains(r#"<w:r><w:t>2</w:t></w:r><w:r><w:fldChar w:fldCharType="end"/></w:r><w:bookmarkEnd w:id="0"/><w:r><w:t>: Supplier badge</w:t></w:r>"#), "{body}");
    assert!(body.contains(r#"<w:r><w:t xml:space="preserve"> see </w:t></w:r><w:r><w:fldChar w:fldCharType="begin" w:dirty="true"/></w:r><w:r><w:instrText xml:space="preserve"> REF _Ref100000001 \h </w:instrText></w:r><w:r><w:fldChar w:fldCharType="separate"/></w:r><w:r><w:t>Figure 2</w:t></w:r>"#), "{body}");
    assert!(r
        .items
        .iter()
        .any(|i| i.what == "bookmark" && i.after.as_ref().unwrap()["text"] == "Figure 2"));
    verify_passes(&s);
    // a second reference uses the same bookmark; "page" gives a PAGEREF
    commit(
        &mut s,
        json!({"op": "insert_cross_reference", "before": {"text": "First picture:"}, "to": {"caption": "Figure 2"}, "show": "page"}),
    );
    let body = main(&s);
    assert_eq!(count(&body, "<w:bookmarkStart "), 1);
    assert!(body.contains(r"PAGEREF _Ref100000001 \h"));
    let marks = list(&s, "bookmarks");
    assert_eq!(marks[0]["name"], "_Ref100000001");
    assert_eq!(marks[0]["text"], "Figure 2");
    assert_eq!(marks[0]["referenced_by"], 2);
    assert_eq!(marks[0]["hidden"], true);
    // an existing simple-field caption gets its bookmark around the field
    commit(
        &mut s,
        json!({"op": "insert_cross_reference", "after": "p8", "to": {"caption": "Old 1"}}),
    );
    let body = main(&s);
    assert!(body.contains(r#"<w:bookmarkStart w:id="1" w:name="_Ref100000002"/><w:r><w:t xml:space="preserve">Figure </w:t></w:r><w:fldSimple w:instr=" SEQ Figure \* ARABIC "><w:r><w:t>1</w:t></w:r></w:fldSimple><w:bookmarkEnd w:id="1"/>"#), "{body}");
    verify_passes(&s);
    for (op, k) in [
        (
            json!({"op": "insert_cross_reference", "after": "p1", "to": {"caption": "Figure"}}),
            "ambiguous_target",
        ),
        (
            json!({"op": "insert_cross_reference", "after": "p1", "to": {"caption": "Chart 9"}}),
            "target_not_found",
        ),
        (
            json!({"op": "insert_cross_reference", "after": "p1", "to": "Missing"}),
            "target_not_found",
        ),
        (
            json!({"op": "insert_cross_reference", "after": "p1", "to": 3}),
            "invalid_op",
        ),
        (
            json!({"op": "insert_cross_reference", "after": "p1", "to": "_Ref100000001", "show": "number"}),
            "invalid_op",
        ),
    ] {
        let r = refused(&mut s, op.clone());
        assert_eq!(kind(&r), k, "{op}: {}", r.why);
    }
}

#[test]
fn a_bookmark_wraps_the_words_it_names() {
    let mut s = fielded().session();
    commit(
        &mut s,
        json!([
            {"op": "add_bookmark", "target": {"text": "follows"}, "name": "Follows"},
            {"op": "add_bookmark", "target": "p4", "name": "PageLine"},
            {"op": "insert_cross_reference", "after": {"text": "Contents"}, "to": "follows", "text_before": ": "},
        ]),
    );
    let body = main(&s);
    assert!(body.contains(r#"<w:r><w:t xml:space="preserve"> </w:t></w:r><w:bookmarkStart w:id="8" w:name="Follows"/><w:r><w:t xml:space="preserve">follows</w:t></w:r><w:bookmarkEnd w:id="8"/><w:r><w:t xml:space="preserve">.</w:t></w:r>"#), "{body}");
    assert!(body.contains(r#"<w:p><w:bookmarkStart w:id="9" w:name="PageLine"/><w:r><w:t xml:space="preserve">Current page:</w:t></w:r><w:bookmarkEnd w:id="9"/></w:p>"#), "{body}");
    // the name is matched as Word matches it and written as it is stored
    assert!(body.contains(r"REF Follows \h"));
    assert!(body.contains("<w:r><w:t>follows</w:t></w:r><w:r><w:fldChar w:fldCharType=\"end\"/>"));
    let marks = list(&s, "bookmarks");
    let names: Vec<&str> = marks.iter().map(|m| m["name"].as_str().unwrap()).collect();
    assert_eq!(names, ["Follows", "Term", "PageLine"]);
    assert_eq!(marks[1]["referenced_by"], 1);
    verify_passes(&s);
    for bad in [
        json!({"op": "add_bookmark", "target": "p4", "name": "term"}),
        json!({"op": "add_bookmark", "target": "p4", "name": "2nd"}),
        json!({"op": "add_bookmark", "target": "p4", "name": "two words"}),
    ] {
        assert_eq!(kind(&refused(&mut s, bad)), "invalid_op");
    }
    // the outline names what the review ops work on
    let o = s.engine().outline(4000).unwrap();
    assert_eq!(
        o["bookmarks"]["items"],
        json!(["Follows", "Term", "PageLine"])
    );
    assert_eq!(o["fields"]["count"], 3);
}

#[test]
fn a_broken_reference_is_reported_by_the_field_listing() {
    let d = doc(
        r#"<w:p><w:fldSimple w:instr=" REF Gone \h "><w:r><w:t>old</w:t></w:r></w:fldSimple></w:p>"#,
    );
    let s = d.session();
    let f = list(&s, "fields");
    assert_eq!(f[0]["broken"], "no bookmark named Gone");
    assert_eq!(
        s.engine().outline(2000).unwrap()["fields"]["broken_targets"],
        1
    );
}

// ------------------------------------------------ thread keys after paragraph ops

fn record_keys(s: &Session) -> Vec<(String, Option<String>)> {
    let ext = part(s, "word/commentsExtended.xml");
    let mut out = vec![];
    for rec in ext.split("<w15:commentEx ").skip(1) {
        let attr = |name: &str| {
            rec.split(&format!("w15:{name}=\""))
                .nth(1)
                .map(|v| v.split('"').next().unwrap_or_default().to_string())
        };
        out.push((attr("paraId").unwrap_or_default(), attr("paraIdParent")));
    }
    out
}

fn last_para_id(s: &Session, comment: &str) -> String {
    let xml = part(s, "word/comments.xml");
    let c = xml
        .split(&format!(r#"<w:comment w:id="{comment}""#))
        .nth(1)
        .expect("comment")
        .split("</w:comment>")
        .next()
        .expect("end");
    c.rsplit("w14:paraId=\"")
        .next()
        .and_then(|v| v.split('"').next())
        .expect("a paragraph id")
        .to_string()
}

#[test]
fn a_paragraph_inserted_into_a_comment_takes_its_thread_records_along() {
    let mut s = threads_session();
    let r = commit(
        &mut s,
        json!([{"op": "insert_paragraph", "after": "comment:0/p1", "text": "Weekend cover is separate."}]),
    );
    let key = last_para_id(&s, "0");
    assert_ne!(key, "1000000A", "the new last paragraph has its own id");
    let recs = record_keys(&s);
    assert!(recs.iter().any(|(p, _)| *p == key), "{recs:?}");
    assert!(!recs.iter().any(|(p, _)| p == "1000000A"), "{recs:?}");
    // the reply still answers comment 0
    assert!(
        recs.iter()
            .any(|(p, parent)| p == "1000000B" && parent.as_deref() == Some(key.as_str())),
        "{recs:?}"
    );
    assert!(
        format!("{r:?}").contains("thread_records"),
        "the re-keying is in the receipt"
    );
    verify_passes(&s);
    // a later reply joins the same thread
    commit(
        &mut s,
        json!([{"op": "reply_comment", "comment": 0, "text": "Agreed.", "author": "Ivo Brandt"}]),
    );
    let replies = list(&s, "comments")[0]["replies"].clone();
    assert_eq!(replies, json!(["1", "3"]));
    verify_passes(&s);
}

#[test]
fn deleting_a_comments_last_paragraph_moves_its_records_back() {
    let mut s = threads_session();
    commit(
        &mut s,
        json!([{"op": "edit_comment", "comment": 0, "append": "Second line."}]),
    );
    let two = last_para_id(&s, "0");
    commit(
        &mut s,
        json!([{"op": "delete_paragraph", "target": "comment:0/p2"}]),
    );
    assert_eq!(last_para_id(&s, "0"), "1000000A");
    let recs = record_keys(&s);
    assert!(
        !recs
            .iter()
            .any(|(p, parent)| *p == two || parent.as_deref() == Some(two.as_str())),
        "{recs:?}"
    );
    assert!(recs.iter().any(|(p, _)| p == "1000000A"), "{recs:?}");
    verify_passes(&s);
}

#[test]
fn verify_flags_thread_records_keyed_to_a_paragraph_that_is_not_last() {
    // comment 0 has two paragraphs, but its record keeps the first one's id
    let body = format!(
        r#"<w:p><w:commentRangeStart w:id="0"/><w:r><w:t>annual fee</w:t></w:r><w:commentRangeEnd w:id="0"/>{}</w:p>"#,
        reference(0)
    );
    let two = r#"<w:comment w:id="0" w:author="Alice Editor"><w:p w14:paraId="1000000A"><w:r><w:t>One.</w:t></w:r></w:p><w:p w14:paraId="1000000D"><w:r><w:t>Two.</w:t></w:r></w:p></w:comment>"#;
    let bytes = doc(&body)
        .comments(two)
        .part(
            "commentsExtended.xml",
            "x-commentsExtended",
            &format!(
                r#"{XML}<w15:commentsEx xmlns:w15="http://schemas.microsoft.com/office/word/2012/wordml"><w15:commentEx w15:paraId="1000000A" w15:done="0"/></w15:commentsEx>"#
            ),
        )
        .bytes();
    let pkg = lumeo_core::Package::open_bytes(bytes).unwrap();
    let mut pkg = pkg;
    let rels = pkg.part_str("word/_rels/document.xml.rels").unwrap();
    let fixed = rels.replace(
        "http://schemas.openxmlformats.org/officeDocument/2006/relationships/x-commentsExtended",
        &format!("{REL_EXT}/commentsExtended"),
    );
    pkg.set_part("word/_rels/document.xml.rels", fixed.into_bytes())
        .unwrap();
    let s = session(pkg.to_bytes().unwrap());
    let c = check(&s, "docx.comment_threads");
    assert_eq!(c["status"], "fail", "{c}");
    assert!(c.to_string().contains("not the last of its comment"), "{c}");
}
