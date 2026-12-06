//! Where review marks and new inline content land: around links, pending
//! insertions and fields, in headers, in old comment parts and in Strict
//! documents.

mod common;

use common::*;

use lumeo_core::Session;
use serde_json::{json, Value};

fn changed(s: &Session) -> Vec<String> {
    s.engine()
        .package()
        .parts_info()
        .into_iter()
        .filter(|p| p.state != "original")
        .map(|p| p.name)
        .collect()
}

fn list(s: &Session, target: &str) -> Vec<Value> {
    read(s, target)[target].as_array().unwrap().clone()
}

const LINKED: &str = r#"<w:p><w:r><w:t xml:space="preserve">See </w:t></w:r><w:hyperlink r:id="rIdL"><w:r><w:rPr><w:rStyle w:val="Hyperlink"/></w:rPr><w:t>the policy</w:t></w:r></w:hyperlink><w:r><w:t>.</w:t></w:r></w:p>"#;
const LINK: &str = r#"<w:hyperlink r:id="rIdL"><w:r><w:rPr><w:rStyle w:val="Hyperlink"/></w:rPr><w:t>the policy</w:t></w:r></w:hyperlink>"#;

fn linked() -> Doc {
    doc(&format!(
        "{LINKED}{}",
        r#"<w:p><w:r><w:t xml:space="preserve">Base </w:t></w:r><w:ins w:id="5" w:author="Alice"><w:r><w:t>added words</w:t></w:r></w:ins></w:p>"#
    ))
    .link("rIdL", "https://example.org/policy")
    .styles()
}

#[test]
fn a_comment_on_a_link_wraps_the_link() {
    let mut s = linked().session();
    commit(
        &mut s,
        json!({"op": "add_comment", "target": {"text": "the policy"}, "text": "Which one?", "author": "A"}),
    );
    let body = main(&s);
    assert!(
        body.contains(&format!(
            r#"<w:commentRangeStart w:id="0"/>{LINK}<w:commentRangeEnd w:id="0"/><w:r><w:rPr><w:rStyle w:val="CommentReference"/></w:rPr><w:commentReference w:id="0"/></w:r><w:r><w:t>.</w:t></w:r>"#
        )),
        "{body}"
    );
    verify_passes(&s);
    // on part of the link: the range starts inside it, the reference is outside
    let mut s = linked().session();
    commit(
        &mut s,
        json!({"op": "add_comment", "target": {"text": "policy"}, "text": "Which one?", "author": "A"}),
    );
    let body = main(&s);
    assert!(
        body.contains(r#"<w:t xml:space="preserve">the </w:t></w:r><w:commentRangeStart w:id="0"/><w:r><w:rPr><w:rStyle w:val="Hyperlink"/></w:rPr><w:t>policy</w:t></w:r></w:hyperlink><w:commentRangeEnd w:id="0"/><w:r><w:rPr><w:rStyle w:val="CommentReference"/></w:rPr><w:commentReference w:id="0"/></w:r>"#),
        "{body}"
    );
    verify_passes(&s);
}

#[test]
fn new_content_stays_out_of_links_and_of_the_end_of_pending_insertions() {
    let mut s = linked().session();
    commit(
        &mut s,
        json!([
            {"op": "add_note", "kind": "footnote", "after": {"text": "the policy"}, "text": "Version 3."},
            {"op": "insert_field", "after": {"text": "the policy"}, "field": "PAGE"},
            {"op": "insert_field", "after": {"text": "added words"}, "field": "NUMPAGES"},
            {"op": "add_note", "kind": "endnote", "after": {"text": "added"}, "text": "Inside."},
        ]),
    );
    let body = main(&s);
    // behind the link, and not looking like it
    assert!(
        body.contains(&format!(
            r#"{LINK}<w:r><w:fldChar w:fldCharType="begin" w:dirty="true"/></w:r><w:r><w:instrText xml:space="preserve"> PAGE </w:instrText></w:r><w:r><w:fldChar w:fldCharType="separate"/></w:r><w:r><w:t>1</w:t></w:r><w:r><w:fldChar w:fldCharType="end"/></w:r><w:r><w:rPr><w:rStyle w:val="FootnoteReference"/></w:rPr><w:footnoteReference w:id="1"/></w:r><w:r><w:t>.</w:t></w:r>"#
        )),
        "{body}"
    );
    // at the end of someone's pending insertion: after it, not part of it;
    // in its middle: inside it
    assert!(
        body.contains(r#"<w:ins w:id="5" w:author="Alice"><w:r><w:t>added</w:t></w:r><w:r><w:rPr><w:rStyle w:val="EndnoteReference"/></w:rPr><w:endnoteReference w:id="1"/></w:r><w:r><w:t xml:space="preserve"> words</w:t></w:r></w:ins><w:r><w:fldChar w:fldCharType="begin" w:dirty="true"/></w:r><w:r><w:instrText xml:space="preserve"> NUMPAGES </w:instrText>"#),
        "{body}"
    );
    verify_passes(&s);
}

#[test]
fn a_note_after_a_field_result_goes_behind_the_field() {
    let d = doc(r#"<w:p><w:r><w:t xml:space="preserve">Total: </w:t></w:r><w:r><w:fldChar w:fldCharType="begin"/></w:r><w:r><w:instrText> NUMPAGES </w:instrText></w:r><w:r><w:fldChar w:fldCharType="separate"/></w:r><w:r><w:t>12 pages</w:t></w:r><w:r><w:fldChar w:fldCharType="end"/></w:r></w:p><w:p><w:r><w:t xml:space="preserve">Simple: </w:t></w:r><w:fldSimple w:instr=" AUTHOR "><w:r><w:t>Ann Lee</w:t></w:r></w:fldSimple></w:p>"#).styles();
    let mut s = d.session();
    commit(
        &mut s,
        json!([
            {"op": "add_note", "kind": "footnote", "after": {"text": "12 pages"}, "text": "Counted by Word."},
            {"op": "add_note", "kind": "footnote", "after": {"text": "Ann Lee"}, "text": "The author."},
            {"op": "insert_field", "before": {"text": "12 pages"}, "field": "PAGE", "result": "3"},
        ]),
    );
    let body = main(&s);
    assert!(
        body.contains(r#"<w:r><w:t>12 pages</w:t></w:r><w:r><w:fldChar w:fldCharType="end"/></w:r><w:r><w:rPr><w:rStyle w:val="FootnoteReference"/></w:rPr><w:footnoteReference w:id="1"/></w:r></w:p>"#),
        "{body}"
    );
    assert!(
        body.contains(r#"<w:t>Ann Lee</w:t></w:r></w:fldSimple><w:r><w:rPr><w:rStyle w:val="FootnoteReference"/></w:rPr><w:footnoteReference w:id="2"/></w:r></w:p>"#),
        "{body}"
    );
    // before the start of a result: before the field
    assert!(
        body.contains(r#"<w:t xml:space="preserve">Total: </w:t></w:r><w:r><w:fldChar w:fldCharType="begin" w:dirty="true"/></w:r><w:r><w:instrText xml:space="preserve"> PAGE </w:instrText></w:r><w:r><w:fldChar w:fldCharType="separate"/></w:r><w:r><w:t>3</w:t></w:r><w:r><w:fldChar w:fldCharType="end"/></w:r><w:r><w:fldChar w:fldCharType="begin"/></w:r><w:r><w:instrText> NUMPAGES </w:instrText>"#),
        "{body}"
    );
    verify_passes(&s);
    for op in [
        json!({"op": "add_note", "kind": "footnote", "after": {"text": "12"}, "text": "n"}),
        json!({"op": "add_note", "kind": "footnote", "after": {"text": "Ann"}, "text": "n"}),
        json!({"op": "insert_field", "before": {"text": "pages"}, "field": "PAGE"}),
        json!({"op": "insert_field", "before": {"text": "Lee"}, "field": "PAGE"}),
    ] {
        let r = refused(&mut s, op.clone());
        assert_eq!(kind(&r), "unsupported_structure", "{op}");
        assert!(r.why.contains("stored result"), "{}", r.why);
    }
}

#[test]
fn a_page_number_goes_into_a_header_and_a_note_does_not() {
    let d = doc(&p("Body.")).header(1, &p("Page")).styles();
    let mut s = d.session();
    commit(
        &mut s,
        json!({"op": "insert_field", "after": "header1/p1", "field": "PAGE", "text_before": " "}),
    );
    let header = part(&s, "word/header1.xml");
    assert!(
        header.contains(r#"Page</w:t></w:r><w:r><w:t xml:space="preserve"> </w:t></w:r><w:r><w:fldChar w:fldCharType="begin" w:dirty="true"/></w:r><w:r><w:instrText xml:space="preserve"> PAGE </w:instrText></w:r>"#),
        "{header}"
    );
    assert_eq!(changed(&s), ["word/header1.xml"]);
    assert_eq!(list(&s, "fields")[0]["id"], "header1/f1");
    commit(
        &mut s,
        json!({"op": "set_field_result", "field": "header1/f1", "result": "7"}),
    );
    assert_eq!(list(&s, "fields")[0]["result"], "7");
    verify_passes(&s);
    let r = refused(
        &mut s,
        json!({"op": "add_note", "kind": "footnote", "after": "header1/p1", "text": "n"}),
    );
    assert_eq!(kind(&r), "unsupported_structure");
}

#[test]
fn an_old_comments_part_gets_what_threads_need() {
    // no paragraph ids, no w14 namespace, no thread part
    let old = r#"<w:comments xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:comment w:id="7" w:author="Old Hand"><w:p><w:r><w:annotationRef/></w:r><w:r><w:t>From an old editor.</w:t></w:r></w:p></w:comment></w:comments>"#;
    let d =
        doc(r#"<w:p><w:r><w:t>Text</w:t></w:r><w:r><w:commentReference w:id="7"/></w:r></w:p>"#)
            .part("comments.xml", "comments", &format!("{XML}{old}"));
    let mut s = d.session();
    commit(
        &mut s,
        json!({"op": "reply_comment", "comment": 7, "text": "Seen.", "author": "New Hand"}),
    );
    let comments = part(&s, "word/comments.xml");
    assert!(
        comments.contains(r#"xmlns:w14="http://schemas.microsoft.com/office/word/2010/wordml""#)
    );
    assert!(comments.contains(r#"mc:Ignorable="w14""#));
    assert!(
        comments.contains(r#"<w:comment w:id="7" w:author="Old Hand"><w:p w14:paraId="00000001">"#),
        "{comments}"
    );
    // written like the comment that was there: no styles invented
    assert!(
        comments.contains(r#"<w:comment w:id="8" w:author="New Hand" w:initials="NH"><w:p w14:paraId="00000002"><w:r><w:annotationRef/></w:r><w:r><w:t>Seen.</w:t></w:r></w:p></w:comment>"#),
        "{comments}"
    );
    let ext = part(&s, "word/commentsExtended.xml");
    assert!(
        ext.contains(r#"<w15:commentEx w15:paraId="00000001" w15:done="0"/><w15:commentEx w15:paraId="00000002" w15:paraIdParent="00000001" w15:done="0"/>"#),
        "{ext}"
    );
    // the reply's reference follows the one it answers (which had no range)
    assert!(main(&s).contains(
        r#"<w:r><w:commentReference w:id="7"/></w:r><w:r><w:commentReference w:id="8"/></w:r>"#
    ));
    assert_eq!(list(&s, "comments")[1]["reply_to"], "7");
    verify_passes(&s);
}

#[test]
fn new_parts_are_not_invented_for_a_strict_document() {
    let mut pkg = lumeo_core::Package::open_bytes(doc(&p("Text.")).bytes()).unwrap();
    // the same document in the Strict namespace
    let main_xml = pkg.part_str("word/document.xml").unwrap().replace(
        "http://schemas.openxmlformats.org/wordprocessingml/2006/main",
        "http://purl.oclc.org/ooxml/wordprocessingml/main",
    );
    pkg.set_part("word/document.xml", main_xml.into_bytes())
        .unwrap();
    let mut s = session(pkg.to_bytes().unwrap());
    assert_eq!(texts(&s, "body"), ["Text."]);
    let r = refused(
        &mut s,
        json!({"op": "add_comment", "target": "p1", "text": "x", "author": "A"}),
    );
    assert_eq!(kind(&r), "unsupported_structure");
    assert!(r.why.contains("Strict"));
}
