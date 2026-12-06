//! Regressions found by the phase-4 code review: each test failed before its fix.

mod common;

use common::*;
use serde_json::json;

fn no_panic<T>(f: impl FnOnce() -> T) -> T {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(f)).expect("the engine panicked")
}

/// Characters XML 1.0 cannot hold (C0 controls other than TAB, LF and CR,
/// U+FFFE, U+FFFF) are refused at the op, never written into a part: a part
/// that holds one is not XML, and Word will not open the file.
#[test]
fn text_with_a_character_xml_cannot_hold_is_refused() {
    for bad in [
        "g\u{1}x",
        "form\u{c}feed",
        "v\u{b}tab",
        "x\u{fffe}",
        "x\u{ffff}",
    ] {
        let mut s = doc(&p("alpha beta")).session();
        let r = refused(
            &mut s,
            json!({"op": "replace_text", "target": {"text": "beta"}, "with": bad}),
        );
        assert_eq!(kind(&r), "invalid_op", "{bad:?}: {}", r.why);
        assert_eq!(r.location.as_deref(), Some("ops[0]: with"), "{bad:?}");
        // the option is the same op without the character
        let fixed = &r.options[0].ops[0];
        assert!(fixed["with"].as_str().unwrap().chars().all(|c| c >= ' '));
        commit(&mut s, fixed.clone());
        verify_passes(&s);
    }
    // nested fields too: the author of a tracked change, a table cell's text
    let mut s = doc(&p("alpha beta")).session();
    let r = refused(
        &mut s,
        json!({"op": "replace_text", "target": {"text": "beta"}, "with": "gamma", "track": {"author": "A\u{7}"}}),
    );
    assert_eq!(r.location.as_deref(), Some("ops[0]: track.author"));
    let r = refused(
        &mut s,
        json!({"op": "insert_blocks", "at": "end", "blocks": [{"type": "table", "rows": [["ok", "b\u{0}d"]]}]}),
    );
    assert_eq!(r.location.as_deref(), Some("ops[0]: blocks[0].rows[0][1]"));
    // TAB, LF and CR stay allowed
    commit(
        &mut s,
        json!({"op": "replace_text", "target": {"text": "beta"}, "with": "b\te\nta"}),
    );
}

/// A `w:gridSpan` (or `w:gridBefore` / `w:gridAfter`) with an absurd value
/// used to overflow the column arithmetic (a panic in debug builds, a
/// wrapped grid in release builds), and split_cell made one cell per spanned
/// column. Values are capped when the grid is computed.
#[test]
fn an_absurd_grid_span_does_not_overflow_the_table_grid() {
    let tbl = r#"<w:tbl><w:tblGrid><w:gridCol w:w="100"/></w:tblGrid><w:tr><w:trPr><w:gridBefore w:val="18446744073709551615"/></w:trPr><w:tc><w:tcPr><w:gridSpan w:val="18446744073709551615"/></w:tcPr><w:p/></w:tc><w:tc><w:p/></w:tc></w:tr><w:tr><w:tc><w:tcPr><w:gridSpan w:val="900000000"/></w:tcPr><w:p/></w:tc></w:tr></w:tbl>"#;
    let mut s = doc(&format!("{}{tbl}", p("x"))).session();
    no_panic(|| {
        let _ = s.engine().read("t1", 0, 0);
        let _ = s.engine().outline(2000);
        let _ = s.verify();
    });
    let r = no_panic(|| {
        s.commit(
            &[json!({"op": "split_cell", "table": "t1", "row": 2, "col": 1})],
            None,
        )
    });
    if r.is_ok() {
        let cells = main(&s).matches("<w:tc>").count() + main(&s).matches("<w:tc ").count();
        assert!(cells < 10_000, "{cells} cells");
    }
}

/// New styles are written from a template whose basedOn names the default
/// paragraph style. A style id with a quote in it broke the template and the
/// engine panicked ("the fragment is well formed").
#[test]
fn a_default_style_id_with_a_quote_does_not_break_new_styles() {
    let styled = || {
        doc(&p("alpha beta")).part(
            "styles.xml",
            "styles",
            &format!(
                r#"{XML}<w:styles {NS}><w:style w:type="paragraph" w:default="1" w:styleId="N&quot;&lt;x"><w:name w:val="Normal"/></w:style></w:styles>"#
            ),
        )
    };
    for op in [
        json!({"op": "add_comment", "target": {"text": "beta"}, "text": "c", "author": "A"}),
        json!({"op": "add_note", "kind": "footnote", "after": {"text": "beta"}, "text": "n"}),
        json!({"op": "add_caption", "target": "p1", "label": "Figure", "text": "x"}),
    ] {
        let mut s = styled().session();
        no_panic(|| commit(&mut s, op.clone()));
        let styles = part(&s, "word/styles.xml");
        assert!(
            styles.contains(r#"<w:basedOn w:val="N&quot;&lt;x"/>"#),
            "{op}: {styles}"
        );
        verify_passes(&s);
    }
}

/// fill_control on a repeating section with fewer entries than items removes
/// the extra items. An item that anchored a comment (or held a note reference,
/// or one end of a bookmark) was removed anyway, leaving the comment with no
/// place in the text; it is refused like any other removal that would.
#[test]
fn removing_a_repeating_item_that_anchors_a_comment_is_refused() {
    let text_control = |tag: &str, id: u32, text: &str| {
        format!(
            r#"<w:sdt><w:sdtPr><w:tag w:val="{tag}"/><w:id w:val="{id}"/><w:text/></w:sdtPr><w:sdtContent><w:r><w:t>{text}</w:t></w:r></w:sdtContent></w:sdt>"#
        )
    };
    let item = |id: u32, name: &str, extra: &str| {
        format!(
            r#"<w:sdt><w:sdtPr><w:id w:val="{id}"/><w15:repeatingSectionItem/></w:sdtPr><w:sdtContent><w:p>{}{extra}</w:p></w:sdtContent></w:sdt>"#,
            text_control("name", id + 100, name)
        )
    };
    let anchored = r#"<w:commentRangeStart w:id="0"/><w:r><w:t xml:space="preserve"> (see note)</w:t></w:r><w:commentRangeEnd w:id="0"/><w:r><w:commentReference w:id="0"/></w:r>"#;
    let body = format!(
        r#"{}<w:sdt xmlns:w15="http://schemas.microsoft.com/office/word/2012/wordml"><w:sdtPr><w:tag w:val="lines"/><w:id w:val="9"/><w15:repeatingSection/></w:sdtPr><w:sdtContent>{}{}{}</w:sdtContent></w:sdt>{}"#,
        p("Order"),
        item(1, "Pen", ""),
        item(2, "Ink", anchored),
        item(3, "Cap", ""),
        p("End")
    );
    let d = doc(&body).comments(
        r#"<w:comment w:id="0" w:author="C"><w:p><w:r><w:t>check stock</w:t></w:r></w:p></w:comment>"#,
    );
    let mut s = d.session();
    let r = refused(
        &mut s,
        json!({"op": "fill_control", "tag": "lines", "value": [{"name": "Laptop"}]}),
    );
    assert_eq!(kind(&r), "unsupported_structure", "{}", r.why);
    assert!(r.why.contains("anchors a comment"), "{}", r.why);
    // keeping the item that anchors the comment works
    commit(
        &mut s,
        json!({"op": "fill_control", "tag": "lines", "value": [{"name": "Laptop"}, {"name": "Ink"}]}),
    );
    assert_eq!(
        texts(&s, "body"),
        ["Order", "Laptop", "Ink (see note)", "End"]
    );
    verify_passes(&s);
}

/// A field can run over several paragraphs (a table of contents does).
/// delete_paragraph on the paragraph holding its start (or its end) removed
/// one end of the field only, tracked or not: the field marks were left
/// unbalanced (verify: "field end without a field begin"). It is refused,
/// with the range that holds the whole field as the option.
#[test]
fn deleting_one_end_of_a_field_that_spans_paragraphs_is_refused() {
    let body = format!(
        r#"{}<w:p><w:r><w:fldChar w:fldCharType="begin"/></w:r><w:r><w:instrText xml:space="preserve"> TOC \o "1-3" </w:instrText></w:r><w:r><w:fldChar w:fldCharType="separate"/></w:r><w:r><w:t>Intro 1</w:t></w:r></w:p>{}<w:p><w:r><w:t>Costs 3</w:t></w:r><w:r><w:fldChar w:fldCharType="end"/></w:r></w:p>{}"#,
        p("Contents"),
        p("Scope 2"),
        p("Intro")
    );
    for (target, track) in [("p2", false), ("p4", false), ("p2", true), ("p3", false)] {
        let mut s = doc(&body).session();
        let mut op = json!({"op": "delete_paragraph", "target": target});
        if track {
            op["track"] = json!({"author": "R"});
        }
        if target == "p3" {
            // a paragraph wholly inside the field's result is fine
            commit(&mut s, op);
            verify_passes(&s);
            continue;
        }
        let r = refused(&mut s, op);
        assert_eq!(kind(&r), "unsupported_structure", "{target}: {}", r.why);
        assert!(r.why.contains("TOC"), "{}", r.why);
        let fix = &r.options[0].ops[0];
        assert_eq!(fix["from"], "body/p2", "{fix}");
        assert_eq!(fix["to"], "body/p4", "{fix}");
        commit(&mut s, fix.clone());
        verify_passes(&s);
        if !track {
            assert_eq!(texts(&s, "body"), ["Contents", "Intro"]);
        }
    }
}

/// set_hyperlink_target compared the start of the url with "http://" by
/// slicing the url at a byte offset: a url with a multi-byte character
/// there ("http:/é...") panicked ("byte index 7 is not a char boundary").
/// A quote in the url would also break a HYPERLINK field's instruction.
#[test]
fn a_url_with_a_multibyte_character_near_the_scheme_is_refused_not_a_panic() {
    let body = r#"<w:p><w:hyperlink r:id="rIdL"><w:r><w:t>the site</w:t></w:r></w:hyperlink></w:p><w:p><w:r><w:fldChar w:fldCharType="begin"/></w:r><w:r><w:instrText xml:space="preserve"> HYPERLINK "https://example.org/a" </w:instrText></w:r><w:r><w:fldChar w:fldCharType="separate"/></w:r><w:r><w:t>field link</w:t></w:r><w:r><w:fldChar w:fldCharType="end"/></w:r></w:p>"#;
    let mut s = doc(body).link("rIdL", "https://example.org/").session();
    for url in ["http:/\u{e9}x", "mail\u{e9}", "https:/\u{1f600}"] {
        let r = no_panic(|| {
            s.commit(
                &[json!({"op": "set_hyperlink_target", "target": {"text": "the site"}, "url": url})],
                None,
            )
        });
        assert_eq!(kind(&r.expect_err(url)), "invalid_op", "{url}");
    }
    let r = refused(
        &mut s,
        json!({"op": "set_hyperlink_target", "target": {"text": "field link"}, "url": "https://example.org/\"b"}),
    );
    assert_eq!(kind(&r), "invalid_op", "{}", r.why);
    commit(
        &mut s,
        json!({"op": "set_hyperlink_target", "target": {"text": "field link"}, "url": "https://example.org/b"}),
    );
    assert!(main(&s).contains(r#"HYPERLINK "https://example.org/b""#));
}

/// A CR LF line ending in new text left the CR inside a `w:t` (append_text
/// breaks lines at LF only). An XML reader turns that CR into LF, which Word
/// shows as a space, not a break. Op strings get LF line ends.
#[test]
fn a_crlf_line_end_in_new_text_is_a_line_break() {
    let mut s = doc(&p("one x two x three")).session();
    commit(
        &mut s,
        json!({"op": "replace_text", "target": {"text": "x"}, "all": true, "with": "a\r\nb"}),
    );
    let xml = main(&s);
    assert!(!xml.contains('\r'), "{xml}");
    assert_eq!(xml.matches("<w:br/>").count(), 2, "{xml}");
    assert_eq!(texts(&s, "body"), ["one a\nb two a\nb three"]);
    let mut s = doc(&p("alpha")).session();
    commit(
        &mut s,
        json!({"op": "insert_paragraph", "after": "p1", "text": "left\rright"}),
    );
    assert_eq!(texts(&s, "body"), ["alpha", "left\nright"]);
}

/// An untracked delete_paragraph over a range looked for each paragraph's
/// surviving neighbours, and for the other end of each bookmark, by scanning
/// the whole range again: cubic in the range (2,000 paragraphs took a second
/// in a release build, 4,000 six seconds). It is linear now.
#[test]
fn deleting_a_long_range_of_paragraphs_is_not_cubic() {
    let n = 3000;
    let mut body = String::new();
    for i in 0..n {
        body.push_str(&format!(
            r#"<w:p><w:bookmarkStart w:id="{i}" w:name="b{i}"/><w:r><w:t>item {i}</w:t></w:r><w:bookmarkEnd w:id="{i}"/></w:p>"#
        ));
    }
    // a bookmark that starts inside the range and ends after it moves out
    body.push_str(r#"<w:p><w:r><w:t>last</w:t></w:r><w:bookmarkEnd w:id="99999"/></w:p>"#);
    let body = body.replacen(
        "<w:r><w:t>item 5</w:t>",
        r#"<w:bookmarkStart w:id="99999" w:name="span"/><w:r><w:t>item 5</w:t>"#,
        1,
    );
    let mut s = doc(&body).session();
    let t = std::time::Instant::now();
    commit(
        &mut s,
        json!({"op": "delete_paragraph", "from": "p2", "to": format!("p{n}"), "inclusive": true}),
    );
    let took = t.elapsed();
    assert!(took.as_secs_f64() < 5.0, "took {took:?}");
    assert_eq!(texts(&s, "body"), ["item 0", "last"]);
    let xml = main(&s);
    assert!(
        xml.contains(r#"<w:bookmarkStart w:id="99999" w:name="span"/>"#),
        "{xml}"
    );
    assert!(!xml.contains(r#"w:name="b5""#));
    verify_passes(&s);
}

/// Accepting a tracked deletion of many paragraphs joins each one into the
/// next; what stays of a joined paragraph (its bookmarks) rides on to the
/// next join. It was moved one node at a time with a list insert and a list
/// removal each: cubic (4,000 paragraphs: 14 s in a release build).
#[test]
fn accepting_a_long_tracked_paragraph_deletion_is_not_cubic() {
    let n = 2500;
    let mut body = String::new();
    for i in 0..n {
        body.push_str(&format!(
            r#"<w:p><w:bookmarkStart w:id="{i}" w:name="b{i}"/><w:r><w:t>item {i}</w:t></w:r><w:bookmarkEnd w:id="{i}"/></w:p>"#
        ));
    }
    body.push_str(&p("last"));
    let mut s = doc(&body).session();
    commit(
        &mut s,
        json!({"op": "delete_paragraph", "from": "p2", "to": format!("p{n}"), "inclusive": true, "track": {"author": "R"}}),
    );
    let t = std::time::Instant::now();
    commit(&mut s, json!({"op": "accept_revisions", "all": true}));
    let took = t.elapsed();
    assert!(took.as_secs_f64() < 5.0, "took {took:?}");
    assert_eq!(texts(&s, "body"), ["item 0", "last"]);
    // the joined paragraphs' bookmarks are in the paragraph they joined, in order
    let xml = main(&s);
    let b3 = xml.find(r#"w:name="b3""#).unwrap();
    let b4 = xml.find(r#"w:name="b4""#).unwrap();
    let last = xml.find(">last<").unwrap();
    assert!(b3 < b4 && b4 < last, "{xml}");
    verify_passes(&s);
}

/// The next revision id was the largest id in the document plus one: an id
/// of u64::MAX overflowed (a panic in debug builds; in release builds the
/// new id wrapped to 0). Ids beyond what Word writes (a 32-bit integer) do
/// not count; new ids stay unique and small.
#[test]
fn a_huge_revision_id_in_the_document_does_not_overflow_the_next_id() {
    let body = r#"<w:p><w:ins w:id="18446744073709551615" w:author="X"><w:r><w:t xml:space="preserve">old </w:t></w:r></w:ins><w:r><w:t>alpha beta</w:t></w:r></w:p>"#;
    let mut s = doc(body).session();
    no_panic(|| {
        commit(
            &mut s,
            json!({"op": "replace_text", "target": {"text": "beta"}, "with": "gamma", "track": {"author": "R"}}),
        )
    });
    let xml = main(&s);
    assert!(xml.contains(r#"<w:del w:id="1" w:author="R">"#), "{xml}");
    assert!(xml.contains(r#"<w:ins w:id="2" w:author="R">"#), "{xml}");
}
