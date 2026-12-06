//! Paragraph ops, hyperlinks, protection, verify, outline and table reads on
//! generated documents.

mod common;

use common::*;
use serde_json::{json, Value};

fn agreement() -> Doc {
    doc(&format!(
        "{}{}{}{}{}{}{}{}",
        heading(1, "1. Pilot"),
        p("The first 60 days are a pilot period."),
        p("Services begin on the effective date."),
        heading(1, "2. Renewal"),
        r#"<w:p><w:pPr><w:spacing w:after="120"/><w:rPr><w:sz w:val="22"/></w:rPr></w:pPr><w:r><w:rPr><w:b/><w:sz w:val="22"/></w:rPr><w:t xml:space="preserve">Notice: </w:t></w:r><w:r><w:rPr><w:sz w:val="22"/></w:rPr><w:t>Send renewal notices to the account manager.</w:t></w:r></w:p>"#,
        p("The annual fee remains unchanged."),
        heading(2, "2.1 Detail"),
        p("Either party must give 30 days of written notice."),
    ))
    .styles()
}

#[test]
fn a_new_paragraph_reads_like_its_neighbour_not_like_a_bold_label() {
    let mut s = agreement().session();
    let r = commit(
        &mut s,
        json!({"op": "insert_paragraph", "after": {"text": "Notice: Send renewal", "in": "2. Renewal"}, "text": "The agreement renews for one year."}),
    );
    let xml = main(&s);
    // paragraph formatting of the anchor, run formatting of its body text (no w:b)
    assert!(xml.contains(r#"</w:p><w:p><w:pPr><w:spacing w:after="120"/><w:rPr><w:sz w:val="22"/></w:rPr></w:pPr><w:r><w:rPr><w:sz w:val="22"/></w:rPr><w:t>The agreement renews for one year.</w:t></w:r></w:p><w:p><w:r><w:t xml:space="preserve">The annual fee"#), "{xml}");
    assert_eq!(r.items[0].location, "body/p6");
    assert_eq!(r.items[1].what, "paragraph_ids");
    assert_eq!(r.items[1].after, Some(json!("p7-p9")));
    assert_eq!(texts(&s, "p5-p7")[1], "The agreement renews for one year.");
    verify_passes(&s);
}

#[test]
fn insert_takes_a_style_a_model_paragraph_or_runs() {
    let mut s = agreement().session();
    // after a heading: the heading style's following style (Normal is the default: no pStyle)
    commit(
        &mut s,
        json!({"op": "insert_paragraph", "after": "p1", "text": "Intro."}),
    );
    assert!(main(&s).contains("1. Pilot</w:t></w:r></w:p><w:p><w:r><w:t>Intro.</w:t></w:r></w:p>"));
    // Heading2's next style is Body Text
    commit(
        &mut s,
        json!({"op": "insert_paragraph", "after": {"text": "2.1 Detail"}, "text": "Body."}),
    );
    assert!(main(&s).contains(
        r#"<w:p><w:pPr><w:pStyle w:val="BodyText"/></w:pPr><w:r><w:t>Body.</w:t></w:r></w:p>"#
    ));
    // style by display name; before; runs with emphasis and a tab
    commit(
        &mut s,
        json!({"op": "insert_paragraph", "before": {"text": "2. Renewal"}, "style": "heading 2",
               "runs": [{"text": "Fees: ", "bold": true}, {"text": "see\tSchedule A", "italic": true, "underline": true}]}),
    );
    let xml = main(&s);
    assert!(xml.contains(r#"<w:p><w:pPr><w:pStyle w:val="Heading2"/></w:pPr><w:r><w:rPr><w:b/></w:rPr><w:t xml:space="preserve">Fees: </w:t></w:r><w:r><w:rPr><w:i/><w:u w:val="single"/></w:rPr><w:t>see</w:t><w:tab/><w:t>Schedule A</w:t></w:r></w:p><w:p><w:pPr><w:pStyle w:val="Heading1"/></w:pPr><w:r><w:t>2. Renewal"#), "{xml}");
    // like another paragraph
    commit(
        &mut s,
        json!({"op": "insert_paragraph", "after": {"text": "Services begin"}, "like": {"text": "Notice: Send"}, "text": "Liked."}),
    );
    assert!(main(&s).contains(r#"<w:p><w:pPr><w:spacing w:after="120"/><w:rPr><w:sz w:val="22"/></w:rPr></w:pPr><w:r><w:rPr><w:sz w:val="22"/></w:rPr><w:t>Liked.</w:t></w:r></w:p>"#));
    verify_passes(&s);

    for (op, needle) in [
        (
            json!({"op": "insert_paragraph", "text": "x"}),
            "exactly one of",
        ),
        (
            json!({"op": "insert_paragraph", "after": "p1", "before": "p2", "text": "x"}),
            "exactly one of",
        ),
        (
            json!({"op": "insert_paragraph", "after": "p1"}),
            "needs \"text\"",
        ),
        (
            json!({"op": "insert_paragraph", "after": "p1", "text": "x", "runs": [{"text": "y"}]}),
            "not both",
        ),
        (
            json!({"op": "insert_paragraph", "after": "p1", "runs": [{"text": "y", "colour": 1}]}),
            "unknown field 'colour'",
        ),
    ] {
        let r = refused(&mut s, op.clone());
        assert_eq!(kind(&r), "invalid_op", "{op}");
        assert!(r.why.contains(needle), "{op}: {}", r.why);
    }
    let r = refused(
        &mut s,
        json!({"op": "insert_paragraph", "after": "p1", "text": "x", "style": "No Such"}),
    );
    assert_eq!(kind(&r), "target_not_found");
    assert!(r.why.contains("Body Text"), "{}", r.why);
    let r = refused(
        &mut s,
        json!({"op": "insert_paragraph", "after": "p99", "text": "x"}),
    );
    assert_eq!(kind(&r), "target_not_found");
    let r = refused(
        &mut s,
        json!({"op": "insert_paragraph", "after": {"text": "days"}, "text": "x"}),
    );
    assert_eq!(kind(&r), "ambiguous_target");
}

#[test]
fn a_tracked_paragraph_insertion_disappears_when_rejected() {
    let mut s = agreement().session();
    let before = resolved_text(&main(&s), true);
    commit(
        &mut s,
        json!({"op": "insert_paragraph", "after": {"text": "Services begin"}, "text": "Added clause.", "track": {"author": "R", "date": "2026-07-13T09:00:00Z"}}),
    );
    let xml = main(&s);
    assert!(xml.contains(r#"<w:p><w:pPr><w:rPr><w:ins w:id="1" w:author="R" w:date="2026-07-13T09:00:00Z"/></w:rPr></w:pPr><w:ins w:id="2" w:author="R" w:date="2026-07-13T09:00:00Z"><w:r><w:t>Added clause.</w:t></w:r></w:ins></w:p>"#), "{xml}");
    let mut accepted = before.clone();
    accepted.insert(3, "Added clause.".into());
    assert_eq!(resolved_text(&xml, true), accepted);
    // rejected: the paragraph mark goes too, so the empty paragraph joins the next one
    assert_eq!(resolved_text(&xml, false), before);
    assert_eq!(read(&s, "p4")["paragraphs"][0]["mark"], "inserted by R");
    verify_passes(&s);
}

#[test]
fn delete_one_paragraph_or_a_range() {
    let mut s = agreement().session();
    let r = commit(
        &mut s,
        json!({"op": "delete_paragraph", "target": {"text": "pilot period", "in": "1. Pilot"}}),
    );
    assert_eq!(
        r.items[0].before,
        Some(json!("The first 60 days are a pilot period."))
    );
    assert_eq!(r.items[1].after, Some(json!("p2-p7")));
    assert_eq!(
        texts(&s, "body")[..2],
        ["1. Pilot", "Services begin on the effective date."]
    );

    // a range needs "inclusive"; the refusal offers both readings
    let range = json!({"op": "delete_paragraph", "from": {"text": "2. Renewal"}, "to": {"text": "2.1 Detail"}});
    let r = refused(&mut s, range);
    assert_eq!(kind(&r), "invalid_op");
    assert_eq!(r.options.len(), 2);
    assert_eq!(r.options[0].ops[0]["inclusive"], false);
    commit(&mut s, r.options[0].ops[0].clone());
    assert_eq!(
        texts(&s, "body"),
        [
            "1. Pilot",
            "Services begin on the effective date.",
            "2. Renewal",
            "2.1 Detail",
            "Either party must give 30 days of written notice."
        ]
    );
    commit(
        &mut s,
        json!({"op": "delete_paragraph", "from": "p3", "to": "p4", "inclusive": true}),
    );
    assert_eq!(texts(&s, "body").len(), 3);
    verify_passes(&s);

    for (op, needle) in [
        (json!({"op": "delete_paragraph"}), "needs \"target\""),
        (
            json!({"op": "delete_paragraph", "target": "p1", "inclusive": true}),
            "goes with from + to",
        ),
        (
            json!({"op": "delete_paragraph", "from": "p3", "to": "p1", "inclusive": true}),
            "comes before",
        ),
        (
            json!({"op": "delete_paragraph", "from": "p1", "to": "p2", "inclusive": false}),
            "no paragraph between",
        ),
    ] {
        let r = refused(&mut s, op.clone());
        assert_eq!(kind(&r), "invalid_op", "{op}");
        assert!(r.why.contains(needle), "{op}: {}", r.why);
    }
}

#[test]
fn a_tracked_range_deletion_marks_text_and_paragraph_marks() {
    let body = format!(
        "{}{}{}{}{}",
        heading(1, "Pilot provisions"),
        r#"<w:p><w:proofErr w:type="spellStart"/><w:r><w:t>The pilot includes two sessions.</w:t></w:r><w:proofErr w:type="spellEnd"/></w:p>"#,
        r#"<w:p><w:pPr><w:jc w:val="both"/></w:pPr><w:r><w:t xml:space="preserve">Support </w:t></w:r><w:ins w:id="7" w:author="Bob"><w:r><w:t xml:space="preserve">and training </w:t></w:r></w:ins><w:del w:id="8" w:author="Bob"><w:r><w:delText xml:space="preserve">never </w:delText></w:r></w:del><w:r><w:t>ends.</w:t></w:r></w:p>"#,
        heading(1, "Ongoing services"),
        p("Kept."),
    );
    let d = doc(&body).styles();
    let mut s = d.session();
    let source = main(&s);
    let op = json!({"op": "delete_paragraph", "from": {"text": "Pilot provisions"}, "to": {"text": "Ongoing services"}, "inclusive": false,
        "track": {"author": "Alice", "date": "2026-07-13T09:00:00Z"}});
    let r = commit(&mut s, op.clone());
    assert_eq!(r.items.len(), 2);
    let xml = main(&s);
    assert!(xml.contains(r#"<w:p><w:pPr><w:rPr><w:del w:id="10" w:author="Alice" w:date="2026-07-13T09:00:00Z"/></w:rPr></w:pPr><w:proofErr w:type="spellStart"/><w:del w:id="9" w:author="Alice" w:date="2026-07-13T09:00:00Z"><w:r><w:delText>The pilot includes two sessions.</w:delText></w:r></w:del><w:proofErr w:type="spellEnd"/></w:p>"#), "{xml}");
    // Bob's insertion is deleted inside his w:ins; his deletion is left alone
    assert!(xml.contains(r#"<w:ins w:id="7" w:author="Bob"><w:del w:id="12" w:author="Alice" w:date="2026-07-13T09:00:00Z"><w:r><w:delText xml:space="preserve">and training </w:delText></w:r></w:del></w:ins><w:del w:id="8" w:author="Bob"><w:r><w:delText xml:space="preserve">never </w:delText></w:r></w:del>"#), "{xml}");
    assert!(
        xml.contains(r#"<w:pPr><w:jc w:val="both"/><w:rPr><w:del w:id="14""#),
        "{xml}"
    );
    // current view: both paragraphs read empty; the original view still has them
    assert_eq!(texts(&s, "p2-p3"), ["", ""]);
    assert_eq!(
        texts(&s, "original:p2-p3"),
        ["The pilot includes two sessions.", "Support never ends."]
    );
    verify_passes(&s);
    // rejecting Alice's revisions gives back the source, element for element
    let mut rejected = xml.clone();
    for id in 9..=14 {
        let mark =
            format!(r#"<w:del w:id="{id}" w:author="Alice" w:date="2026-07-13T09:00:00Z"/>"#);
        rejected = rejected.replace(&mark, "");
        let open = format!(r#"<w:del w:id="{id}" w:author="Alice" w:date="2026-07-13T09:00:00Z">"#);
        while let Some(a) = rejected.find(&open) {
            let b = a + rejected[a..].find("</w:del>").unwrap();
            let inner = rejected[a + open.len()..b].replace("w:delText", "w:t");
            rejected.replace_range(a..b + "</w:del>".len(), &inner);
        }
    }
    let rejected = rejected
        .replace("<w:rPr></w:rPr>", "")
        .replace("<w:pPr></w:pPr>", "");
    assert_eq!(rejected, source);

    // the same author's own pending insertion is not layered
    let mut bob = op;
    bob["track"]["author"] = json!("Bob");
    let mut fresh = d.session();
    let r = refused(&mut fresh, bob);
    assert_eq!(kind(&r), "unsupported_structure");
    assert!(r.why.contains("pending insertion by Bob"), "{}", r.why);
}

#[test]
fn deleting_a_paragraph_keeps_what_it_carried_or_refuses() {
    let body = format!(
        "{}{}{}{}{}{}",
        p("First."),
        r#"<w:p><w:pPr><w:sectPr><w:pgSz w:w="15840" w:h="12240" w:orient="landscape"/></w:sectPr></w:pPr><w:bookmarkStart w:id="3" w:name="Span"/><w:r><w:t>Section end.</w:t></w:r><w:bookmarkStart w:id="4" w:name="Inside"/><w:bookmarkEnd w:id="4"/></w:p>"#,
        r#"<w:p><w:r><w:t>After.</w:t></w:r><w:bookmarkEnd w:id="3"/></w:p>"#,
        r#"<w:p><w:commentRangeStart w:id="5"/><w:r><w:t>Commented.</w:t></w:r><w:commentRangeEnd w:id="5"/><w:r><w:commentReference w:id="5"/></w:r></w:p>"#,
        r#"<w:tbl><w:tr><w:tc><w:p><w:r><w:t>Only cell paragraph</w:t></w:r></w:p></w:tc></w:tr></w:tbl>"#,
        p("Last."),
    );
    let d = doc(&body).comments(
        r#"<w:comment w:id="5" w:author="A"><w:p><w:r><w:t>c</w:t></w:r></w:p></w:comment>"#,
    );
    let mut s = d.session();
    let r = commit(
        &mut s,
        json!({"op": "delete_paragraph", "target": {"text": "Section end."}}),
    );
    let xml = main(&s);
    // the section break moved up, the spanning bookmark moved to the next paragraph
    assert!(xml.contains(r#"<w:p><w:pPr><w:sectPr><w:pgSz w:w="15840" w:h="12240" w:orient="landscape"/></w:sectPr></w:pPr><w:r><w:t xml:space="preserve">First.</w:t></w:r></w:p><w:p><w:bookmarkStart w:id="3" w:name="Span"/><w:r><w:t>After.</w:t></w:r><w:bookmarkEnd w:id="3"/></w:p>"#), "{xml}");
    let what: Vec<&str> = r.items.iter().map(|i| i.what.as_str()).collect();
    assert_eq!(
        what,
        ["bookmark", "section_break", "paragraph", "paragraph_ids"]
    );
    verify_passes(&s);

    let r = refused(
        &mut s,
        json!({"op": "delete_paragraph", "target": {"text": "Commented."}}),
    );
    assert_eq!(kind(&r), "unsupported_structure");
    assert!(r.why.contains("anchors a comment"), "{}", r.why);
    // tracked, the comment stays anchored to the deleted text
    commit(
        &mut s,
        json!({"op": "delete_paragraph", "target": {"text": "Commented."}, "track": {"author": "R"}}),
    );
    verify_passes(&s);

    // a cell keeps a paragraph
    let r = commit(
        &mut s,
        json!({"op": "delete_paragraph", "target": "t1/r1/c1/p1"}),
    );
    assert!(
        main(&s).contains("<w:tc><w:p></w:p></w:tc>"),
        "{}",
        main(&s)
    );
    assert!(r.items.iter().any(|i| i.after
        == Some(json!(
            "emptied, not removed: its container needs a paragraph here"
        ))));
    // a range across the table is refused
    let r = refused(
        &mut s,
        json!({"op": "delete_paragraph", "from": {"text": "After."}, "to": {"text": "Last."}, "inclusive": true}),
    );
    assert_eq!(kind(&r), "unsupported_structure");
    assert!(r.why.contains("table"), "{}", r.why);
}

#[test]
fn a_link_is_retargeted_without_touching_the_links_that_share_its_relationship() {
    let link = |rid: &str, text: &str| {
        format!(
            r#"<w:hyperlink r:id="{rid}" w:history="1"><w:r><w:rPr><w:rStyle w:val="Hyperlink"/></w:rPr><w:t>{text}</w:t></w:r></w:hyperlink>"#
        )
    };
    let body = format!(
        "<w:p><w:r><w:t xml:space=\"preserve\">Read the </w:t></w:r>{}<w:r><w:t>.</w:t></w:r></w:p><w:p>{}</w:p><w:p>{}</w:p><w:p>{}{}</w:p>",
        link("rId9", "current travel policy"),
        link("rId9", "archived travel policy"),
        link("rId8", "expenses"),
        link("rId8", "twin"),
        link("rId8", "twin"),
    );
    let d = doc(&body)
        .link("rId9", "https://example.org/2025")
        .link("rId8", "https://example.org/x");
    let mut s = d.session();
    let before = main(&s);
    let r = commit(
        &mut s,
        json!({"op": "set_hyperlink_target", "target": {"text": "current travel policy"}, "url": "https://example.org/2026?a=1&b=2"}),
    );
    assert_eq!(
        main(&s),
        before.replacen(r#"r:id="rId9""#, r#"r:id="rId10""#, 1)
    );
    let rels = part(&s, "word/_rels/document.xml.rels");
    assert!(rels.contains(r#"Id="rId9" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/hyperlink" Target="https://example.org/2025" TargetMode="External"/>"#));
    assert!(rels.ends_with(r#"<Relationship Id="rId10" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/hyperlink" Target="https://example.org/2026?a=1&amp;b=2" TargetMode="External"/></Relationships>"#), "{rels}");
    assert_eq!(r.items[0].before, Some(json!("https://example.org/2025")));
    let links = read(&s, "links");
    assert_eq!(links["links"][0]["url"], "https://example.org/2026?a=1&b=2");
    assert_eq!(links["links"][1]["url"], "https://example.org/2025");
    verify_passes(&s);

    // by paragraph address; the relationship is now its own, so it is edited in place
    let doc_before = main(&s);
    commit(
        &mut s,
        json!({"op": "set_hyperlink_target", "target": "p1", "url": "mailto:travel@example.org"}),
    );
    assert_eq!(main(&s), doc_before);
    assert!(part(&s, "word/_rels/document.xml.rels").contains(r#"Id="rId10" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/hyperlink" Target="mailto:travel@example.org""#));

    let r = refused(
        &mut s,
        json!({"op": "set_hyperlink_target", "target": {"text": "twin"}, "url": "https://example.org/t"}),
    );
    assert_eq!(kind(&r), "ambiguous_target");
    assert_eq!(r.options[1].ops[0]["target"]["occurrence"], 2);
    commit(&mut s, r.options[1].ops[0].clone());
    let links = read(&s, "links");
    assert_eq!(links["links"][3]["url"], "https://example.org/x");
    assert_eq!(links["links"][4]["url"], "https://example.org/t");

    let r = refused(
        &mut s,
        json!({"op": "set_hyperlink_target", "target": {"text": "no such label"}, "url": "https://example.org/t"}),
    );
    assert_eq!(kind(&r), "target_not_found");
    assert!(r.options.len() >= 4, "the links that exist are offered");
    for url in [
        "javascript:alert(1)",
        "example.org",
        "https://exa mple.org",
        "file:///etc/passwd",
    ] {
        let r = refused(
            &mut s,
            json!({"op": "set_hyperlink_target", "target": "p1", "url": url}),
        );
        assert_eq!(kind(&r), "invalid_op", "{url}");
    }
    // replacing text inside a link keeps the link
    commit(
        &mut s,
        json!({"op": "replace_text", "target": {"text": "archived travel policy"}, "with": "archived travel rules"}),
    );
    assert!(main(&s).contains(r#"<w:hyperlink r:id="rId9" w:history="1"><w:r><w:rPr><w:rStyle w:val="Hyperlink"/></w:rPr><w:t>archived travel rules</w:t></w:r></w:hyperlink>"#));
}

#[test]
fn restrict_editing_is_written_and_then_enforced() {
    let d = agreement().settings("<w:proofState w:spelling=\"clean\"/>");
    let mut s = d.session();
    let before = part(&s, "word/settings.xml");
    let r = commit(
        &mut s,
        json!({"op": "set_protection", "mode": "trackedChanges"}),
    );
    assert_eq!(
        part(&s, "word/settings.xml"),
        before.replace("<w:proofState w:spelling=\"clean\"/>", "<w:proofState w:spelling=\"clean\"/><w:documentProtection w:edit=\"trackedChanges\" w:enforcement=\"1\"/>")
    );
    assert_eq!(r.items[0].after, Some(json!("trackedChanges (enforced)")));
    assert_eq!(
        read(&s, "protection")["protection"][0]["mode"],
        "trackedChanges"
    );
    assert_eq!(
        s.engine().outline(2000).unwrap()["protection"]["enforced"],
        true
    );
    verify_passes(&s);

    // an untracked edit is refused; tracked, or acknowledged, it goes through
    let edit = json!({"op": "replace_text", "target": {"text": "30 days"}, "with": "45 days"});
    let r = refused(&mut s, edit.clone());
    assert_eq!(kind(&r), "protected_content");
    assert!(r.why.contains("track"), "{}", r.why);
    assert_eq!(r.options[0].ops[0]["acknowledge_protection"], true);
    let mut tracked = edit.clone();
    tracked["track"] = json!({"author": "R"});
    commit(&mut s, tracked);
    commit(
        &mut s,
        json!({"op": "replace_text", "target": {"text": "pilot period"}, "with": "trial period", "acknowledge_protection": true}),
    );
    let r = refused(
        &mut s,
        json!({"op": "add_bookmark", "target": {"text": "effective date"}, "name": "Effective"}),
    );
    assert_eq!(kind(&r), "protected_content");
    assert!(r.why.contains("cannot be recorded"), "{}", r.why);

    // read only; then off again
    commit(
        &mut s,
        json!({"op": "set_protection", "mode": "readOnly", "enforce": true}),
    );
    let mut tracked = edit;
    tracked["track"] = json!({"author": "R"});
    tracked["target"] = json!({"text": "effective date"});
    assert_eq!(kind(&refused(&mut s, tracked)), "protected_content");
    commit(
        &mut s,
        json!({"op": "set_protection", "mode": "none", "enforce": false}),
    );
    assert_eq!(part(&s, "word/settings.xml"), before);
    let r = refused(
        &mut s,
        json!({"op": "set_protection", "mode": "none", "enforce": false}),
    );
    assert_eq!(kind(&r), "invalid_op");
    let r = refused(&mut s, json!({"op": "set_protection", "mode": "locked"}));
    assert!(
        r.why
            .contains("trackedChanges, comments, forms, readOnly, none"),
        "{}",
        r.why
    );

    // a password-protected restriction needs the acknowledgement
    let d = agreement().settings(r#"<w:documentProtection w:edit="forms" w:enforcement="1" w:cryptProviderType="rsaAES" w:hash="abc" w:salt="def"/>"#);
    let mut s = d.session();
    let r = refused(&mut s, json!({"op": "set_protection", "mode": "comments"}));
    assert_eq!(kind(&r), "protected_content");
    commit(&mut s, r.options[0].ops[0].clone());
    assert!(part(&s, "word/settings.xml").contains(r#"<w:documentProtection w:edit="comments" w:enforcement="1" w:cryptProviderType="rsaAES" w:hash="abc" w:salt="def"/>"#));
}

#[test]
fn track_changes_switched_on_draws_a_warning_for_untracked_edits() {
    let mut s = agreement().settings("<w:trackRevisions/>").session();
    let r = commit(
        &mut s,
        json!({"op": "replace_text", "target": {"text": "30 days"}, "with": "45 days"}),
    );
    assert!(
        r.warnings
            .iter()
            .any(|w| w.contains("Track Changes is switched on")),
        "{:?}",
        r.warnings
    );
    let r = commit(
        &mut s,
        json!({"op": "replace_text", "target": {"text": "45 days"}, "with": "60 days", "track": {"author": "R"}}),
    );
    assert!(
        !r.warnings.iter().any(|w| w.contains("Track Changes")),
        "{:?}",
        r.warnings
    );
    assert_eq!(s.engine().outline(2000).unwrap()["track_revisions"], true);
}

#[test]
fn verify_fails_new_problems_and_only_warns_about_old_ones() {
    let body = format!(
        "{}{}{}",
        r#"<w:p><w:ins w:id="1" w:author="A"><w:r><w:t>one</w:t></w:r></w:ins><w:ins w:id="1" w:author="A"><w:r><w:t>two</w:t></w:r></w:ins></w:p>"#,
        r#"<w:p><w:commentRangeStart w:id="9"/><w:r><w:t>dangling</w:t></w:r><w:r><w:fldChar w:fldCharType="begin"/></w:r></w:p>"#,
        r#"<w:p><w:bookmarkStart w:id="2" w:name="b"/><w:r><w:footnoteReference w:id="77"/></w:r><w:hyperlink r:id="rIdNope"><w:r><w:t>x</w:t></w:r></w:hyperlink></w:p>"#,
    );
    let mut s = doc(&body).session();
    let report = serde_json::to_value(s.verify().unwrap()).unwrap();
    assert_eq!(report["passed"], false);
    let failing: Vec<&str> = report["checks"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|c| c["status"] == "fail")
        .map(|c| c["name"].as_str().unwrap())
        .collect();
    assert_eq!(
        failing,
        [
            "docx.relationship_ids",
            "docx.bookmarks",
            "docx.comments",
            "docx.notes",
            "docx.fields"
        ]
    );
    // revision ids that repeat in a file as it arrived are a warning: Word opens it
    let ids = report["checks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["name"] == "docx.revision_ids")
        .unwrap();
    assert_eq!(ids["status"], "warn", "{ids}");
    // after an edit that adds no problem, the old ones are warnings
    commit(
        &mut s,
        json!({"op": "replace_text", "target": {"text": "dangling"}, "with": "still dangling"}),
    );
    let report = serde_json::to_value(s.verify().unwrap()).unwrap();
    assert_eq!(report["passed"], true, "{report}");
    let warned = report["checks"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|c| c["status"] == "warn")
        .count();
    assert_eq!(warned, 6);
    assert!(report["checks"]
        .to_string()
        .contains("present before the edit"));
}

#[test]
fn the_outline_fits_its_budget_and_reads_page() {
    let mut body = String::new();
    for i in 0..60 {
        body.push_str(&heading(
            1,
            &format!("Section number {i} with a fairly long heading text"),
        ));
        body.push_str(&p(&format!(
            "Body paragraph {i} of the generated document."
        )));
    }
    let d = doc(&body).styles().header(1, &p("Header text"));
    let s = d.session();
    let full = s.engine().outline(100_000).unwrap();
    assert_eq!(full["headings"].as_array().unwrap().len(), 60);
    assert_eq!(full["stories"][0]["paragraphs"], 120);
    assert!(full.get("truncated").is_none());
    for budget in [2000usize, 800, 300, 120, 40, 12] {
        let o = s.engine().outline(budget).unwrap();
        let size = serde_json::to_string(&o).unwrap().len();
        assert!(size.div_ceil(4) <= budget, "budget {budget}: {size} chars");
        assert_eq!(o["format"], "docx");
        if budget <= 800 {
            assert_eq!(o["truncated"], true, "budget {budget}");
        }
    }
    assert_eq!(kind(&s.engine().outline(3).unwrap_err()), "invalid_op");
    let o = s.engine().outline(800).unwrap();
    let shown = o["headings"].as_array().unwrap().len() as u64;
    assert_eq!(shown + o["headings_omitted"].as_u64().unwrap(), 60);

    // reads page by paragraphs and say where to continue
    let page = s.engine().read("body", 0, 10).unwrap();
    assert_eq!(page["paragraphs"].as_array().unwrap().len(), 10);
    assert_eq!(
        (page["total"].clone(), page["next_offset"].clone()),
        (json!(120), json!(10))
    );
    let page = s.engine().read("body", 115, 10).unwrap();
    assert_eq!(page["paragraphs"].as_array().unwrap().len(), 5);
    assert!(page.get("next_offset").is_none());
    assert_eq!(page["paragraphs"][0]["id"], "p116");
    let sec = read(
        &s,
        "section:Section number 7 with a fairly long heading text",
    );
    assert_eq!(sec["range"], "p15-p16");
    assert_eq!(read(&s, "section:p15")["range"], "p15-p16");
    assert_eq!(texts(&s, "header1"), ["Header text"]);
    assert_eq!(
        kind(&s.engine().read("p500", 0, 0).unwrap_err()),
        "target_not_found"
    );
    assert_eq!(
        kind(&s.engine().read("nonsense target", 0, 0).unwrap_err()),
        "target_not_found"
    );
    let raw = s.engine().read("part:word/document.xml", 10, 20).unwrap();
    assert_eq!(
        (raw["offset"].clone(), raw["returned_chars"].clone()),
        (json!(10), json!(20))
    );
}

#[test]
fn a_table_read_shows_the_visual_grid() {
    let cell = |props: &str, text: &str| {
        format!("<w:tc><w:tcPr>{props}</w:tcPr><w:p><w:r><w:t>{text}</w:t></w:r></w:p></w:tc>")
    };
    let body = format!(
        r#"{}<w:tbl><w:tblPr/><w:tblGrid><w:gridCol w:w="1"/><w:gridCol w:w="1"/><w:gridCol w:w="1"/><w:gridCol w:w="1"/></w:tblGrid><w:tr>{}{}{}</w:tr><w:tr><w:trPr><w:gridBefore w:val="1"/><w:gridAfter w:val="1"/></w:trPr>{}{}</w:tr><w:tr>{}<w:tc><w:p><w:r><w:t>outer</w:t></w:r></w:p><w:tbl><w:tr><w:tc><w:p><w:r><w:t>nested</w:t></w:r></w:p></w:tc></w:tr></w:tbl><w:p/></w:tc></w:tr></w:tbl>{}"#,
        p("Before."),
        cell(r#"<w:gridSpan w:val="2"/>"#, "wide"),
        cell(r#"<w:vMerge w:val="restart"/>"#, "tall"),
        cell("", "d1"),
        cell("", "b2"),
        cell("<w:vMerge/>", ""),
        cell(r#"<w:gridSpan w:val="3"/>"#, "a3"),
        p("After."),
    );
    let s = doc(&body).session();
    let t = read(&s, "t1");
    assert_eq!(
        (t["row_count"].clone(), t["grid_columns"].clone()),
        (json!(3), json!(4))
    );
    let rows = t["rows"].as_array().unwrap();
    assert_eq!(
        rows[0]["cells"][0],
        json!({"c": 1, "col": 1, "span": 2, "text": "wide", "paragraphs": "p2"})
    );
    assert_eq!(rows[0]["cells"][1]["vmerge"], "start");
    assert_eq!(rows[0]["cells"][1]["col"], 3);
    assert_eq!(rows[1]["grid_before"], 1);
    assert_eq!(rows[1]["grid_after"], 1);
    assert_eq!(rows[1]["cells"][0]["col"], 2);
    assert_eq!(
        rows[1]["cells"][1],
        json!({"c": 2, "col": 3, "vmerge": "continues", "text": "", "paragraphs": "p6"})
    );
    assert_eq!(rows[2]["cells"][1]["nested_tables"], 1);
    // addresses into the table, nested tables included
    assert_eq!(texts(&s, "t1/r1/c1"), ["wide"]);
    assert_eq!(texts(&s, "t1/r3/c2/t1/r1/c1"), ["nested"]);
    assert_eq!(read(&s, "t1/r2")["paragraphs"].as_array().unwrap().len(), 2);
    assert_eq!(
        read(&s, "p9")["paragraphs"][0],
        json!({"id": "p9", "text": "nested", "cell": "t1/r3/c2/t1/r1/c1"})
    );
    let list = read(&s, "tables");
    assert_eq!(list["tables"][0]["id"], "t1");
    assert_eq!(list["tables"][1]["id"], "t1/r3/c2/t1");
    assert_eq!(
        kind(&s.engine().read("t1/r9", 0, 0).unwrap_err()),
        "target_not_found"
    );
    // an edit addressed through a cell
    let mut s = s;
    commit(
        &mut s,
        json!({"op": "replace_text", "target": {"text": "nested", "paragraph": "t1/r3/c2"}, "with": "inner"}),
    );
    assert_eq!(texts(&s, "t1/r3/c2/t1/r1/c1"), ["inner"]);
    let v: Value = s.engine().explain("p2").unwrap();
    assert_eq!(v["story"], "body");
}
