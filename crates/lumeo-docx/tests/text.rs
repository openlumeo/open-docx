//! Text projection, anchors and `replace_text` on generated documents.

mod common;

use common::*;

use serde_json::{json, Value};

const FRAGMENTED: &str = r#"<w:p w14:paraId="0A1B2C3D" x:odd="kept"><w:pPr><w:pStyle w:val="Normal"/></w:pPr><w:r w:rsidR="00AB12CD"><w:t>Primary agreement: </w:t></w:r><w:bookmarkStart w:id="401" w:name="Alpha"/><w:r><w:rPr><w:b/></w:rPr><w:t>advance</w:t></w:r><w:proofErr w:type="spellStart"/><w:r><w:rPr><w:i/></w:rPr><w:t xml:space="preserve"> pay</w:t></w:r><w:r><w:rPr><w:i/></w:rPr><w:t>ment</w:t></w:r><w:proofErr w:type="spellEnd"/><w:r><w:rPr><w:u w:val="single"/></w:rPr><w:t xml:space="preserve"> terms</w:t></w:r><w:bookmarkEnd w:id="401"/><w:r><w:t xml:space="preserve"> &#8212; payable &amp; due.</w:t></w:r><x:unknown a='1'><x:child/></x:unknown></w:p>"#;

fn gauntlet() -> Doc {
    doc(&format!(
        "{}{}{}{}{}{}",
        heading(1, "Payment clauses"),
        FRAGMENTED,
        p("Comparison agreement: advance payment terms in a plain run."),
        p("Typography echo: \u{201c}ADVANCE\u{a0}PAYMENT\u{2014}TERMS\u{201d}."),
        heading(1, "Revisions"),
        r#"<w:p><w:r><w:t xml:space="preserve">Base: </w:t></w:r><w:del w:id="10" w:author="Bob" w:date="2026-07-01T09:00:00Z"><w:r><w:delText>advance payment terms historical</w:delText></w:r></w:del><w:ins w:id="11" w:author="Alice" w:date="2026-07-02T09:00:00Z"><w:r><w:t>advance payment terms current</w:t></w:r></w:ins></w:p>"#,
    ))
    .styles()
}

#[test]
fn an_edit_changes_only_the_characters_that_differ() {
    let d = gauntlet();
    let mut s = d.session();
    let before = main(&s);
    commit(
        &mut s,
        json!({"op": "replace_text", "target": {"text": "advance payment terms", "in": ["Payment clauses", "Primary agreement:"]}, "with": "advance settlement terms"}),
    );
    let after = main(&s);
    // one text node changed; every other byte of the part is as it was
    assert_eq!(
        after,
        before.replacen(
            r#"<w:t xml:space="preserve"> pay</w:t>"#,
            r#"<w:t xml:space="preserve"> settle</w:t>"#,
            1
        )
    );
    for kept in [
        r#"<w:p w14:paraId="0A1B2C3D" x:odd="kept">"#,
        r#"<w:r w:rsidR="00AB12CD">"#,
        "&#8212; payable &amp; due.",
        "<x:unknown a='1'><x:child/></x:unknown>",
        r#"<w:bookmarkStart w:id="401" w:name="Alpha"/><w:r><w:rPr><w:b/></w:rPr><w:t>advance</w:t></w:r><w:proofErr w:type="spellStart"/>"#,
    ] {
        assert!(after.contains(kept), "{kept}");
    }
    verify_passes(&s);
    // the other parts were never rewritten
    let changed: Vec<String> = s
        .engine()
        .package()
        .parts_info()
        .into_iter()
        .filter(|p| p.state != "original")
        .map(|p| p.name)
        .collect();
    assert_eq!(changed, ["word/document.xml"]);
}

#[test]
fn opening_and_flushing_without_an_edit_keeps_every_byte() {
    let d = gauntlet();
    let bytes = d.bytes();
    let mut s = session(bytes.clone());
    s.commit(&[], None).unwrap();
    assert_eq!(s.engine().to_bytes().unwrap(), bytes);
    // a replacement that changes nothing is refused, not written
    let r = refused(
        &mut s,
        json!({"op": "replace_text", "target": {"text": "in a plain run"}, "with": "in a plain run"}),
    );
    assert_eq!(kind(&r), "invalid_op");
}

#[test]
fn an_ambiguous_or_missing_anchor_is_refused_with_runnable_candidates() {
    let mut s = gauntlet().session();
    let r = refused(
        &mut s,
        json!({"op": "replace_text", "target": {"text": "advance payment terms"}, "with": "x"}),
    );
    assert_eq!(kind(&r), "ambiguous_target");
    assert_eq!(r.options.len(), 3, "{:?}", r.options);
    assert!(
        r.options[0].label.contains("body/p2 (Payment clauses)"),
        "{}",
        r.options[0].label
    );
    assert!(r.options[0].label.contains("[[advance payment terms]]"));
    // the second candidate runs as it is and edits only its paragraph
    let pick = r.options[1].ops[0].clone();
    assert_eq!(pick["target"]["paragraph"], "p3");
    commit(&mut s, pick);
    assert_eq!(texts(&s, "p3"), ["Comparison agreement: x in a plain run."]);
    assert!(texts(&s, "p2")[0].contains("advance payment terms"));

    // not found exactly, found when folded: the option carries the mode
    let r = refused(
        &mut s,
        json!({"op": "replace_text", "target": {"text": "Advance Payment-Terms", "in": "Payment clauses"}, "with": "y"}),
    );
    assert_eq!(kind(&r), "target_not_found");
    assert!(r.why.contains("normalized"), "{}", r.why);
    let pick = r.options[0].ops[0].clone();
    assert_eq!(pick["target"]["match"], "normalized");
    commit(&mut s, pick);
    assert_eq!(texts(&s, "p4"), ["Typography echo: \u{201c}y\u{201d}."]);

    // occurrence past the end, unknown scope, unknown story
    let r = refused(
        &mut s,
        json!({"op": "replace_text", "target": {"text": "advance", "occurrence": 9}, "with": "z"}),
    );
    assert_eq!(kind(&r), "target_not_found");
    let r = refused(
        &mut s,
        json!({"op": "replace_text", "target": {"text": "advance", "in": "No such heading"}, "with": "z"}),
    );
    assert_eq!(kind(&r), "target_not_found");
    assert!(r.why.contains("Payment clauses"), "{}", r.why);
    let r = refused(
        &mut s,
        json!({"op": "replace_text", "target": {"text": "advance", "story": "header9"}, "with": "z"}),
    );
    assert_eq!(kind(&r), "target_not_found");
    assert!(r.why.contains("body"), "{}", r.why);
}

#[test]
fn deleted_text_is_never_matched_and_inserted_text_is_edited_in_place() {
    let mut s = gauntlet().session();
    let r = refused(
        &mut s,
        json!({"op": "replace_text", "target": {"text": "advance payment terms historical"}, "with": "x"}),
    );
    assert_eq!(kind(&r), "target_not_found");
    assert!(
        r.why.contains("pending deleted text (body/p6)"),
        "{}",
        r.why
    );

    // views
    let cur = s.engine().find("historical", &Value::Null).unwrap();
    assert_eq!(cur["count"], 0);
    assert!(cur["note"].as_str().unwrap().contains("original view"));
    let orig = s
        .engine()
        .find("historical", &json!({"view": "original"}))
        .unwrap();
    assert_eq!(orig["count"], 1);
    assert_eq!(orig["matches"][0]["at"], "body/p6");
    assert_eq!(
        texts(&s, "original:p6"),
        ["Base: advance payment terms historical"]
    );
    assert_eq!(texts(&s, "p6"), ["Base: advance payment terms current"]);
    let rich = read(&s, "p6")["paragraphs"][0]["rich"]
        .as_str()
        .unwrap()
        .to_string();
    assert_eq!(
        rich,
        "Base: [-advance payment terms historical-]{Bob}[+advance payment terms current+]{Alice}"
    );

    // untracked edit inside Alice's insertion keeps her revision
    commit(
        &mut s,
        json!({"op": "replace_text", "target": {"text": "payment", "in": "Base:"}, "with": "settlement"}),
    );
    let xml = main(&s);
    assert!(xml.contains(r#"<w:ins w:id="11" w:author="Alice" w:date="2026-07-02T09:00:00Z"><w:r><w:t>advance settlement terms current</w:t></w:r></w:ins>"#), "{xml}");
    assert!(xml.contains("<w:delText>advance payment terms historical</w:delText>"));
    // an edit that starts outside the insertion and ends inside it is refused
    let r = refused(
        &mut s,
        json!({"op": "replace_text", "target": {"text": "Base: advance"}, "with": "Start: early"}),
    );
    assert_eq!(kind(&r), "unsupported_structure");
    assert!(r.why.contains("pending tracked insertion"), "{}", r.why);
}

#[test]
fn replace_all_covers_every_story_and_keeps_the_text_box_fallback_in_step() {
    let boxed = |text: &str| {
        format!(r#"<w:txbxContent><w:p><w:r><w:t>{text}</w:t></w:r></w:p></w:txbxContent>"#)
    };
    let body = format!(
        r#"{}<w:sdt><w:sdtPr><w:alias w:val="Ctl"/></w:sdtPr><w:sdtContent>{}</w:sdtContent></w:sdt><w:p><w:r><mc:AlternateContent><mc:Choice Requires="wps"><w:drawing><wps:txbx>{}</wps:txbx></w:drawing></mc:Choice><mc:Fallback><w:pict><v:textbox>{}</v:textbox></w:pict></mc:Fallback></mc:AlternateContent></w:r></w:p><w:p><w:r><w:t>Note here.</w:t></w:r><w:r><w:footnoteReference w:id="2"/></w:r></w:p><w:p><w:commentRangeStart w:id="5"/><w:r><w:t>Anchored.</w:t></w:r><w:commentRangeEnd w:id="5"/><w:r><w:commentReference w:id="5"/></w:r></w:p><w:tbl><w:tr><w:tc><w:p><w:r><w:t>old term in a cell</w:t></w:r></w:p></w:tc></w:tr></w:tbl>{}"#,
        p("The old term, the Old Term and the old term again."),
        p("old term in a control"),
        boxed("old term in a box"),
        boxed("old term in a box"),
        p("End."),
    );
    let d = doc(&body)
        .header(1, &p("old term header"))
        .footnotes(r#"<w:footnote w:id="2"><w:p><w:r><w:footnoteRef/></w:r><w:r><w:t xml:space="preserve"> old term note</w:t></w:r></w:p></w:footnote>"#)
        .comments(r#"<w:comment w:id="5" w:author="A"><w:p><w:r><w:annotationRef/></w:r><w:r><w:t>old term comment</w:t></w:r></w:p></w:comment>"#);
    let mut s = d.session();
    let stories: Vec<String> = read(&s, "stories")["stories"]
        .as_array()
        .unwrap()
        .iter()
        .map(|x| x["name"].as_str().unwrap().to_string())
        .collect();
    assert_eq!(
        stories,
        ["body", "header1", "footnote:2", "comment:5", "textbox:1"]
    );
    let receipt = commit(
        &mut s,
        json!({"op": "replace_text", "target": {"text": "old term"}, "with": "new term", "all": true}),
    );
    let places: Vec<&str> = receipt
        .items
        .iter()
        .filter(|i| i.what == "text")
        .map(|i| i.location.as_str())
        .collect();
    assert_eq!(
        places,
        [
            "body/p1",
            "body/p1",
            "body/p2",
            "body/p6",
            "header1/p1",
            "footnote:2/p1",
            "comment:5/p1",
            "textbox:1/p1"
        ]
    );
    assert!(receipt
        .items
        .iter()
        .any(|i| i.what == "text_box_fallback" && i.location == "textbox:1"));
    let xml = main(&s);
    assert_eq!(
        xml.matches("new term in a box").count(),
        2,
        "both copies of the box"
    );
    assert_eq!(
        texts(&s, "p1"),
        ["The new term, the Old Term and the new term again."]
    );
    assert!(part(&s, "word/header1.xml").contains("new term header"));
    assert!(part(&s, "word/footnotes.xml").contains(" new term note"));
    assert!(part(&s, "word/comments.xml").contains("new term comment"));
    assert_eq!(
        s.engine()
            .find("old term", &json!({"match": "exact"}))
            .unwrap()["count"],
        0
    );
    verify_passes(&s);

    // scoped: one story only
    let mut s = d.session();
    let r = commit(
        &mut s,
        json!({"op": "replace_text", "target": {"text": "old term", "story": "header1"}, "with": "x", "all": true}),
    );
    assert_eq!(r.items.len(), 1);
    // all + occurrence contradict each other
    let r = refused(
        &mut s,
        json!({"op": "replace_text", "target": {"text": "old term", "occurrence": 1}, "with": "x", "all": true}),
    );
    assert_eq!(kind(&r), "invalid_op");
}

#[test]
fn a_text_box_whose_copies_already_differ_is_not_guessed_at() {
    let body = r#"<w:p><w:r><mc:AlternateContent><mc:Choice Requires="wps"><w:drawing><wps:txbx><w:txbxContent><w:p><w:r><w:t>box text</w:t></w:r></w:p></w:txbxContent></wps:txbx></w:drawing></mc:Choice><mc:Fallback><w:pict><v:textbox><w:txbxContent><w:p><w:r><w:t>other text</w:t></w:r></w:p></w:txbxContent></v:textbox></w:pict></mc:Fallback></mc:AlternateContent></w:r></w:p>"#;
    let mut s = doc(body).session();
    let r = refused(
        &mut s,
        json!({"op": "replace_text", "target": {"text": "box text"}, "with": "new"}),
    );
    assert_eq!(kind(&r), "unsupported_structure");
    assert!(r.why.contains("fallback"), "{}", r.why);
}

#[test]
fn a_tracked_replacement_can_be_accepted_or_rejected() {
    let body = format!(
        "{}{}{}",
        r#"<w:p><w:r><w:t xml:space="preserve">Access: </w:t></w:r><w:r><w:rPr><w:b/></w:rPr><w:t xml:space="preserve">Customer </w:t></w:r><w:r><w:rPr><w:i/></w:rPr><w:t>Portal</w:t></w:r><w:r><w:t xml:space="preserve"> is open. The Customer Portal helps.</w:t></w:r></w:p>"#,
        r#"<w:p><w:r><w:t xml:space="preserve">Open the </w:t></w:r><w:hyperlink r:id="rId9"><w:r><w:rPr><w:rStyle w:val="Hyperlink"/></w:rPr><w:t>Customer Portal</w:t></w:r></w:hyperlink><w:r><w:t>.</w:t></w:r></w:p>"#,
        r#"<w:p><w:del w:id="41" w:author="Alice"><w:r><w:delText>The Customer Portal closes at 18:00.</w:delText></w:r></w:del><w:ins w:id="42" w:author="Alice"><w:r><w:t>The Customer Portal closes at 20:00.</w:t></w:r></w:ins></w:p>"#,
    );
    let d = doc(&body)
        .link("rId9", "https://example.org/portal")
        .header(1, &p("Customer Portal | Agreement"));
    let mut s = d.session();
    let before_main = main(&s);
    let op = json!({"op": "replace_text", "target": {"text": "Customer Portal"}, "with": "Client Portal", "all": true,
        "track": {"author": "Casey", "date": "2026-07-13T09:00:00Z"}});
    let receipt = commit(&mut s, op.clone());
    assert_eq!(
        receipt
            .items
            .iter()
            .filter(|i| i.what == "tracked_text")
            .count(),
        5
    );
    let xml = main(&s);
    // whole words, formatting of the replaced text, inside the hyperlink
    assert!(xml.contains(r#"<w:del w:id="43" w:author="Casey" w:date="2026-07-13T09:00:00Z"><w:r><w:rPr><w:b/></w:rPr><w:delText xml:space="preserve">Customer</w:delText></w:r></w:del><w:ins w:id="44" w:author="Casey" w:date="2026-07-13T09:00:00Z"><w:r><w:rPr><w:b/></w:rPr><w:t>Client</w:t></w:r></w:ins><w:r><w:rPr><w:b/></w:rPr><w:t xml:space="preserve"> </w:t></w:r><w:r><w:rPr><w:i/></w:rPr><w:t>Portal</w:t></w:r>"#), "{xml}");
    assert!(
        xml.contains(r#"<w:hyperlink r:id="rId9"><w:del w:id="47""#),
        "{xml}"
    );
    // the earlier insertion keeps its element; the new revisions sit inside it
    assert!(xml.contains(r#"<w:ins w:id="42" w:author="Alice"><w:r><w:t xml:space="preserve">The </w:t></w:r><w:del w:id="49" w:author="Casey""#), "{xml}");
    assert!(
        xml.contains("<w:delText>The Customer Portal closes at 18:00.</w:delText>"),
        "deleted text untouched"
    );
    // accepting Casey's changes gives the new name; rejecting restores the text
    let strip_alice = |x: &str| {
        x.replace(r#"<w:ins w:id="42" w:author="Alice">"#, "<w:keep>")
            .replace("</w:ins></w:p>", "</w:keep></w:p>")
    };
    let _ = strip_alice;
    let accepted = resolved_text(&xml, true);
    assert_eq!(
        accepted[0],
        "Access: Client Portal is open. The Client Portal helps."
    );
    assert_eq!(accepted[1], "Open the Client Portal.");
    assert_eq!(accepted[2], "The Client Portal closes at 20:00.");
    assert_eq!(
        resolved_text(&part(&s, "word/header1.xml"), true),
        ["Client Portal | Agreement"]
    );
    assert_eq!(
        resolved_text(&part(&s, "word/header1.xml"), false),
        ["Customer Portal | Agreement"]
    );
    // current view reads the new name; the original view the old one
    assert_eq!(texts(&s, "p2"), ["Open the Client Portal."]);
    assert_eq!(texts(&s, "original:p2"), ["Open the Customer Portal."]);
    verify_passes(&s);
    let ids: Vec<Value> = read(&s, "revisions")["revisions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["id"].clone())
        .collect();
    let unique: std::collections::BTreeSet<String> = ids.iter().map(|v| v.to_string()).collect();
    assert_eq!(ids.len(), unique.len(), "revision ids are unique: {ids:?}");
    assert_eq!(ids.len(), 12);

    // the same author again: Word edits its own insertion in place; refused, with the reason
    let mut again = op.clone();
    again["target"]["text"] = json!("Client");
    again["with"] = json!("Member");
    let r = refused(&mut s, again);
    assert_eq!(kind(&r), "unsupported_structure");
    assert!(r.why.contains("same author"), "{}", r.why);
    // the offered fix edits the pending insertions in place: no new revisions
    let untracked = r.options[0].ops[0].clone();
    assert!(untracked.get("track").is_none());
    commit(&mut s, untracked);
    assert_eq!(texts(&s, "p2"), ["Open the Member Portal."]);
    assert_eq!(read(&s, "revisions")["total"], 12);
    assert!(main(&s).contains(r#"<w:ins w:id="48" w:author="Casey" w:date="2026-07-13T09:00:00Z"><w:r><w:rPr><w:rStyle w:val="Hyperlink"/></w:rPr><w:t>Member</w:t></w:r></w:ins>"#));
    let _ = before_main;
}

#[test]
fn a_bookmark_inside_a_tracked_deletion_stays_outside_the_wrappers() {
    let body = r#"<w:p><w:r><w:t xml:space="preserve">alpha </w:t></w:r><w:bookmarkStart w:id="1" w:name="b"/><w:r><w:rPr><w:i/></w:rPr><w:t>beta</w:t></w:r><w:bookmarkEnd w:id="1"/><w:r><w:t xml:space="preserve"> gamma.</w:t></w:r></w:p>"#;
    let mut s = doc(body).session();
    commit(
        &mut s,
        json!({"op": "replace_text", "target": {"text": "alpha beta gamma"}, "with": "one two three", "track": {"author": "R"}}),
    );
    let xml = main(&s);
    assert!(xml.contains(r#"<w:p><w:del w:id="1" w:author="R"><w:r><w:delText xml:space="preserve">alpha </w:delText></w:r></w:del><w:ins w:id="4" w:author="R"><w:r><w:t>one two three</w:t></w:r></w:ins><w:bookmarkStart w:id="1" w:name="b"/><w:del w:id="2" w:author="R"><w:r><w:rPr><w:i/></w:rPr><w:delText>beta</w:delText></w:r></w:del><w:bookmarkEnd w:id="1"/><w:del w:id="3" w:author="R"><w:r><w:delText xml:space="preserve"> gamma</w:delText></w:r></w:del><w:r><w:t xml:space="preserve">.</w:t></w:r></w:p>"#), "{xml}");
    assert_eq!(resolved_text(&xml, true), ["one two three."]);
    assert_eq!(resolved_text(&xml, false), ["alpha beta gamma."]);
    verify_passes(&s);
    // untracked, the bookmark also survives, around nothing
    let mut s = doc(body).session();
    commit(
        &mut s,
        json!({"op": "replace_text", "target": {"text": "alpha beta gamma"}, "with": "one two three"}),
    );
    assert!(main(&s).contains(r#"<w:p><w:r><w:t xml:space="preserve">one two three</w:t></w:r><w:bookmarkStart w:id="1" w:name="b"/><w:bookmarkEnd w:id="1"/><w:r><w:t xml:space="preserve">.</w:t></w:r></w:p>"#), "{}", main(&s));
    verify_passes(&s);
}

#[test]
fn tracked_insertion_and_deletion_only() {
    let mut s = doc(&p("Pay within 30 days of invoice.")).session();
    let track = json!({"author": "Rev"});
    commit(
        &mut s,
        json!({"op": "replace_text", "target": {"text": "within 30 days"}, "with": "within 30 calendar days", "track": track}),
    );
    let xml = main(&s);
    assert!(xml.contains(r#"<w:t xml:space="preserve">Pay within 30 </w:t></w:r><w:ins w:id="1" w:author="Rev"><w:r><w:t xml:space="preserve">calendar </w:t></w:r></w:ins><w:r><w:t xml:space="preserve">days of invoice.</w:t>"#), "{xml}");
    commit(
        &mut s,
        json!({"op": "replace_text", "target": {"text": " of invoice"}, "with": "", "track": track}),
    );
    let xml = main(&s);
    assert!(xml.contains(r#"<w:del w:id="2" w:author="Rev"><w:r><w:delText xml:space="preserve"> of invoice</w:delText></w:r></w:del>"#), "{xml}");
    assert_eq!(resolved_text(&xml, true), ["Pay within 30 calendar days."]);
    assert_eq!(
        resolved_text(&xml, false),
        ["Pay within 30 days of invoice."]
    );
    verify_passes(&s);
}

#[test]
fn special_characters_tabs_and_fields() {
    let body = format!(
        "{}{}{}",
        r#"<w:p><w:r><w:t>left</w:t><w:tab/><w:t>right</w:t><w:br/><w:t>next &lt;line&gt;</w:t></w:r></w:p>"#,
        r#"<w:p><w:r><w:t xml:space="preserve">Page </w:t></w:r><w:r><w:fldChar w:fldCharType="begin"/></w:r><w:r><w:instrText xml:space="preserve"> PAGE </w:instrText></w:r><w:r><w:fldChar w:fldCharType="separate"/></w:r><w:r><w:t>12</w:t></w:r><w:r><w:fldChar w:fldCharType="end"/></w:r><w:r><w:t xml:space="preserve"> of the report</w:t></w:r></w:p>"#,
        r#"<w:p><w:r><w:t>See note</w:t></w:r><w:r><w:footnoteReference w:id="2"/></w:r><w:r><w:t xml:space="preserve"> for detail</w:t></w:r></w:p>"#,
    );
    let d = doc(&body)
        .footnotes(r#"<w:footnote w:id="2"><w:p><w:r><w:t>n</w:t></w:r></w:p></w:footnote>"#);
    let mut s = d.session();
    assert_eq!(texts(&s, "p1"), ["left\tright\nnext <line>"]);
    assert_eq!(
        read(&s, "p2")["paragraphs"][0]["rich"],
        "Page {PAGE: 12} of the report"
    );
    assert_eq!(
        read(&s, "p3")["paragraphs"][0]["rich"],
        "See note[^fn2] for detail"
    );
    assert_eq!(read(&s, "fields")["fields"][0]["kind"], "PAGE");

    // a tab can be matched and replaced; new text is escaped; TAB becomes w:tab
    commit(
        &mut s,
        json!({"op": "replace_text", "target": {"text": "left\tright"}, "with": "A & B <c>\tD"}),
    );
    let xml = main(&s);
    assert!(
        xml.contains("<w:t>A &amp; B &lt;c&gt;</w:t><w:tab/><w:t>D</w:t><w:br/>"),
        "{xml}"
    );
    assert_eq!(texts(&s, "p1"), ["A & B <c>\tD\nnext <line>"]);

    // across a field boundary, and across a note reference: refused
    let r = refused(
        &mut s,
        json!({"op": "replace_text", "target": {"text": "Page 12 of"}, "with": "Sheet 3 of"}),
    );
    assert_eq!(kind(&r), "unsupported_structure");
    assert!(r.why.contains("field"), "{}", r.why);
    let r = refused(
        &mut s,
        json!({"op": "replace_text", "target": {"text": "note for"}, "with": "page on"}),
    );
    assert_eq!(kind(&r), "unsupported_structure");
    assert!(r.why.contains("footnote reference"), "{}", r.why);
    // next to them is fine, and the reference stays where it is
    commit(
        &mut s,
        json!({"op": "replace_text", "target": {"text": "See note"}, "with": "See the note"}),
    );
    assert_eq!(
        read(&s, "p3")["paragraphs"][0]["rich"],
        "See the note[^fn2] for detail"
    );
    // inside a computed field result: done, with a warning
    let r = commit(
        &mut s,
        json!({"op": "replace_text", "target": {"text": "12", "paragraph": "p2"}, "with": "13"}),
    );
    assert!(
        r.warnings.iter().any(|w| w.contains("PAGE field")),
        "{:?}",
        r.warnings
    );
    verify_passes(&s);
}

#[test]
fn another_prefix_for_the_word_namespace_works_and_is_used_for_new_elements() {
    let main_xml = r#"<?xml version="1.0"?><doc:document xmlns:doc="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><doc:body><doc:p><doc:r><doc:t>Pay in 30 days.</doc:t></doc:r></doc:p><doc:sectPr/></doc:body></doc:document>"#;
    let d = doc("");
    let mut bytes_parts = vec![];
    let mut z = zip::ZipArchive::new(std::io::Cursor::new(d.bytes())).unwrap();
    for i in 0..z.len() {
        let mut f = z.by_index(i).unwrap();
        let mut body = String::new();
        std::io::Read::read_to_string(&mut f, &mut body).unwrap();
        let name = f.name().unwrap().to_string();
        bytes_parts.push((
            name.clone(),
            if name == "word/document.xml" {
                main_xml.to_string()
            } else {
                body
            },
        ));
    }
    let mut w = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    for (name, body) in bytes_parts {
        w.start_file(name.as_str(), zip::write::SimpleFileOptions::default())
            .unwrap();
        std::io::Write::write_all(&mut w, body.as_bytes()).unwrap();
    }
    let mut s = session(w.finish().unwrap().into_inner());
    commit(
        &mut s,
        json!({"op": "replace_text", "target": "30 days", "with": "45 days", "track": {"author": "R"}}),
    );
    let xml = main(&s);
    assert!(xml.contains(r#"<doc:del doc:id="1" doc:author="R"><doc:r><doc:delText>30</doc:delText></doc:r></doc:del><doc:ins doc:id="2" doc:author="R"><doc:r><doc:t>45</doc:t></doc:r></doc:ins>"#), "{xml}");
    verify_passes(&s);
}

#[test]
fn ops_with_unknown_fields_or_names_are_invalid() {
    let mut s = gauntlet().session();
    for (op, needle) in [
        (
            json!({"op": "replace_text", "target": "x", "with": "y", "colour": "red"}),
            "unknown field 'colour'",
        ),
        (
            json!({"op": "replace_text", "target": {"text": "x", "near": "y"}, "with": "y"}),
            "unknown field 'near'",
        ),
        (
            json!({"op": "replace_txt", "target": "x", "with": "y"}),
            "Did you mean 'replace_text'",
        ),
        (
            json!({"op": "replace_text", "target": "p2", "with": "y"}),
            "needs the text to replace",
        ),
        (
            json!({"op": "replace_text", "target": "x", "with": 5}),
            "must be a string",
        ),
        (
            json!({"op": "replace_text", "target": "x", "with": "y", "track": {"author": "A", "date": "yesterday"}}),
            "track.date",
        ),
    ] {
        let r = refused(&mut s, op.clone());
        assert_eq!(kind(&r), "invalid_op", "{op}");
        assert!(r.why.contains(needle), "{op}: {}", r.why);
        assert!(
            r.location
                .as_deref()
                .unwrap_or_default()
                .starts_with("ops[0]"),
            "{:?}",
            r.location
        );
    }
}

#[test]
fn white_space_word_does_not_read_is_not_text_and_is_left_as_written() {
    // no xml:space="preserve": Word drops the space after "Label:" and before "tail"
    let body = r#"<w:p><w:r><w:t>Label: </w:t></w:r><w:r><w:rPr><w:b/></w:rPr><w:t>old value</w:t></w:r><w:r><w:t> tail</w:t></w:r></w:p><w:p><w:r><w:t xml:space="preserve">Label: </w:t></w:r><w:r><w:t>kept</w:t></w:r></w:p>"#;
    let mut s = doc(body).session();
    assert_eq!(texts(&s, "body"), ["Label:old valuetail", "Label: kept"]);
    let exact = json!({"match": "exact"});
    assert_eq!(s.engine().find("Label: old", &exact).unwrap()["count"], 0);
    // editing such a node keeps its bytes around the edit and adds no meaning
    commit(
        &mut s,
        json!({"op": "replace_text", "target": {"text": "Label", "paragraph": "p1"}, "with": "Name"}),
    );
    commit(
        &mut s,
        json!({"op": "replace_text", "target": {"text": "tail"}, "with": "end"}),
    );
    let xml = main(&s);
    assert!(xml.contains(r#"<w:r><w:t>Name: </w:t></w:r><w:r><w:rPr><w:b/></w:rPr><w:t>old value</w:t></w:r><w:r><w:t> end</w:t></w:r>"#), "{xml}");
    assert_eq!(texts(&s, "p1"), ["Name:old valueend"]);
    // new text that ends in a space makes the node preserve it, and only it
    commit(
        &mut s,
        json!({"op": "replace_text", "target": {"text": "Name:"}, "with": "Name: "}),
    );
    let xml = main(&s);
    assert!(
        xml.contains(r#"<w:r><w:t xml:space="preserve">Name: </w:t></w:r>"#),
        "{xml}"
    );
    assert_eq!(texts(&s, "p1"), ["Name: old valueend"]);
    // a tracked split keeps what Word reads
    commit(
        &mut s,
        json!({"op": "replace_text", "target": {"text": "valueend"}, "with": "value end", "track": {"author": "R"}}),
    );
    assert_eq!(texts(&s, "p1"), ["Name: old value end"]);
    assert_eq!(texts(&s, "original:p1"), ["Name: old valueend"]);
    verify_passes(&s);
}
