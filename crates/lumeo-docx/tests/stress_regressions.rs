//! Bugs found by the stress driver (bench/docx-stress) and LibreOffice, one
//! test each, on generated documents.

mod common;

use common::*;
use serde_json::json;

fn cell(text: &str) -> String {
    format!(
        r#"<w:tc><w:tcPr><w:tcW w:w="4680" w:type="dxa"/></w:tcPr>{}</w:tc>"#,
        p(text)
    )
}

fn table(rows: &str) -> String {
    format!(
        r#"<w:tbl><w:tblPr><w:tblW w:w="0" w:type="auto"/></w:tblPr><w:tblGrid><w:gridCol w:w="4680"/><w:gridCol w:w="4680"/></w:tblGrid>{rows}</w:tbl>"#
    )
}

/// The text of the body after accepting or rejecting everything with the
/// engine's own op.
fn resolved(s: &Session, op: &str) -> Vec<String> {
    let mut copy = session(s.engine().package().to_bytes().unwrap());
    commit(&mut copy, json!({"op": op, "all": true}));
    texts(&copy, "body")
}

use lumeo_core::Session;

/// A paragraph without revision marks of its own inside a table row whose
/// insertion is pending (w:trPr/w:ins) is part of that insertion: rejecting
/// the row removes it, so the original view must not show it. Likewise a
/// paragraph in a row whose deletion is pending is not in the current view.
#[test]
fn unmarked_text_in_a_tracked_row_follows_the_row() {
    let ins_row = format!(
        r#"<w:tr><w:trPr><w:ins w:id="1" w:author="Bob"/></w:trPr>{}{}</w:tr>"#,
        cell("new left"),
        cell("new right")
    );
    let del_row = format!(
        r#"<w:tr><w:trPr><w:del w:id="2" w:author="Bob"/></w:trPr>{}{}</w:tr>"#,
        cell("gone left"),
        cell("gone right")
    );
    let plain = format!("<w:tr>{}{}</w:tr>", cell("A"), cell("B"));
    let body = format!(
        "{}{}{}",
        p("Before."),
        table(&format!("{plain}{ins_row}{del_row}")),
        p("After.")
    );
    let s = doc(&body).session();

    let current = texts(&s, "body");
    let original = texts(&s, "original:body");
    let accepted = resolved(&s, "accept_revisions");
    let rejected = resolved(&s, "reject_revisions");
    let squash = |v: &[String]| v.concat();
    assert_eq!(
        squash(&current),
        squash(&accepted),
        "current view = accept all"
    );
    assert_eq!(
        squash(&original),
        squash(&rejected),
        "original view = reject all"
    );
    assert!(!squash(&original).contains("new left"));
    assert!(!squash(&current).contains("gone left"));
}

/// insert_from with "track" copies content that carries pending revisions of
/// its own. Rejecting everything must give back the document as it was
/// before the copy: deleted text, deleted paragraphs and deleted rows of the
/// copy are part of the tracked insertion too (Word nests w:ins > w:del).
#[test]
fn a_tracked_copy_with_pending_deletions_is_rejected_whole() {
    let src_body = format!(
        "{}{}{}",
        r#"<w:p><w:r><w:t xml:space="preserve">kept </w:t></w:r><w:del w:id="1" w:author="Alice"><w:r><w:delText>gone</w:delText></w:r></w:del><w:ins w:id="2" w:author="Alice"><w:r><w:t>new</w:t></w:r></w:ins></w:p>"#,
        r#"<w:p><w:pPr><w:rPr><w:del w:id="3" w:author="Bob"/></w:rPr></w:pPr><w:del w:id="4" w:author="Bob"><w:r><w:delText>Deleted paragraph</w:delText></w:r></w:del></w:p>"#,
        table(&format!(
            r#"<w:tr>{}{}</w:tr><w:tr><w:trPr><w:del w:id="5" w:author="Bob"/></w:trPr><w:tc><w:tcPr><w:tcW w:w="4680" w:type="dxa"/></w:tcPr><w:p><w:del w:id="6" w:author="Bob"><w:r><w:delText>row gone</w:delText></w:r></w:del></w:p></w:tc><w:tc><w:tcPr><w:tcW w:w="4680" w:type="dxa"/></w:tcPr><w:p/></w:tc></w:tr>"#,
            cell("A"),
            cell("B")
        )),
    );
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("source.docx");
    std::fs::write(&src, doc(&src_body).bytes()).unwrap();
    let mut s = doc(&format!("{}{}", p("One."), p("Two."))).session();
    let before = texts(&s, "body").concat();
    commit(
        &mut s,
        json!({"op": "insert_from", "source": src.display().to_string(), "after": "p1", "track": {"author": "Rowan"}}),
    );
    verify_passes(&s);
    assert_eq!(resolved(&s, "reject_revisions").concat(), before);
    assert_eq!(texts(&s, "original:body").concat(), before);
    let accepted = resolved(&s, "accept_revisions").concat();
    assert_eq!(accepted, "One.kept newABTwo.");
    assert_eq!(texts(&s, "body").concat(), accepted);
}

/// compare brings deleted paragraphs of the original into the revised
/// document. A deleted list item of the original used a list (w:numId) the
/// revised document does not define: copied as it was, the redline failed
/// verification (docx.numbering) and nothing could be saved. The item comes
/// in as deleted text without its numbering, with a warning.
#[test]
fn compare_with_a_list_the_revised_document_lacks() {
    let numbering = format!(
        r#"{XML}<w:numbering {NS}><w:abstractNum w:abstractNumId="1"><w:multiLevelType w:val="singleLevel"/><w:lvl w:ilvl="0"><w:start w:val="1"/><w:numFmt w:val="decimal"/><w:lvlText w:val="%1."/><w:lvlJc w:val="left"/></w:lvl></w:abstractNum><w:num w:numId="3"><w:abstractNumId w:val="1"/></w:num></w:numbering>"#
    );
    let item = |t: &str| {
        format!(
            r#"<w:p><w:pPr><w:numPr><w:ilvl w:val="0"/><w:numId w:val="3"/></w:numPr></w:pPr><w:r><w:t>{t}</w:t></w:r></w:p>"#
        )
    };
    let original = doc(&format!(
        "{}{}{}{}",
        p("Intro."),
        item("First step."),
        item("Second step."),
        p("End.")
    ))
    .part("numbering.xml", "numbering", &numbering);
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("original.docx");
    std::fs::write(&path, original.bytes()).unwrap();
    let mut s = doc(&format!("{}{}", p("Intro."), p("End."))).session();
    let r = commit(
        &mut s,
        json!({"op": "compare", "original": path.display().to_string(), "track": {"author": "Rowan"}}),
    );
    verify_passes(&s);
    assert!(
        r.warnings.iter().any(|w| w.contains("numbering")),
        "{:?}",
        r.warnings
    );
    assert_eq!(
        resolved(&s, "reject_revisions").concat(),
        "Intro.First step.Second step.End."
    );
    assert_eq!(resolved(&s, "accept_revisions").concat(), "Intro.End.");
}

/// Under Restrict Editing a refused op is offered again with
/// "acknowledge_protection": true. That option must be an op that runs: an
/// op that is wrong for another reason is refused for that reason first
/// (it was refused as protected, and its option then gave invalid_op).
#[test]
fn a_protection_refusal_offers_only_ops_that_run() {
    let t = table(&format!(
        "<w:tr>{}{}</w:tr><w:tr>{}{}</w:tr>",
        cell("a"),
        cell("b"),
        cell("c"),
        cell("d")
    ));
    let d = doc(&format!("{}{}", p("Intro."), t))
        .settings(r#"<w:documentProtection w:edit="comments" w:enforcement="1"/>"#);
    let mut s = d.session();
    // one cell is already one cell: wrong whatever the protection says
    let r = refused(
        &mut s,
        json!({"op": "merge_cells", "table": "t1", "row": 1, "col": 1, "to_row": 1, "to_col": 1}),
    );
    assert_eq!(kind(&r), "invalid_op", "{}", r.why);
    // a valid op is refused for the protection, and its option runs
    let r = refused(
        &mut s,
        json!({"op": "merge_cells", "table": "t1", "row": 1, "col": 1, "to_row": 1, "to_col": 2}),
    );
    assert_eq!(kind(&r), "protected_content", "{}", r.why);
    let fix = r.options[0].ops.clone();
    commit(&mut s, serde_json::Value::Array(fix));
    verify_passes(&s);
}

/// merge_cells on a range inside one merged cell offered "merge the widened
/// range", which is that merged cell: running the option gave invalid_op
/// ("one cell already"). The range is refused as nothing to merge.
#[test]
fn merging_inside_one_merged_cell_offers_no_dead_option() {
    let wide = r#"<w:tc><w:tcPr><w:tcW w:w="9360" w:type="dxa"/><w:gridSpan w:val="2"/></w:tcPr><w:p><w:r><w:t>title</w:t></w:r></w:p></w:tc>"#;
    let t = table(&format!(
        "<w:tr>{wide}</w:tr><w:tr>{}{}</w:tr>",
        cell("c"),
        cell("d")
    ));
    let mut s = doc(&format!("{}{}", p("Intro."), t)).session();
    let r = refused(
        &mut s,
        json!({"op": "merge_cells", "table": "t1", "row": 1, "col": 2, "to_row": 1, "to_col": 2}),
    );
    assert_eq!(kind(&r), "invalid_op", "{}", r.why);
    assert!(
        r.options.iter().all(|o| o.ops.is_empty()),
        "{:?}",
        r.options
    );
    // a range that really cuts through the merged cell still gets the widened one
    let r = refused(
        &mut s,
        json!({"op": "merge_cells", "table": "t1", "row": 1, "col": 2, "to_row": 2, "to_col": 2}),
    );
    commit(&mut s, serde_json::Value::Array(r.options[0].ops.clone()));
    verify_passes(&s);
}

/// A TOC with "text_before" is always wrong; with an ambiguous anchor the
/// refusal listed the places as options that each failed with invalid_op.
#[test]
fn a_toc_with_text_before_is_refused_before_its_place() {
    let mut s = doc(&format!("{}{}", p("Fees apply."), p("Fees vary."))).session();
    let r = refused(
        &mut s,
        json!({"op": "insert_field", "field": "TOC", "after": {"text": "Fees"}, "text_before": " "}),
    );
    assert_eq!(kind(&r), "invalid_op", "{}", r.why);
}

/// Rejecting a tracked row insertion (or accepting a tracked row deletion)
/// removes the row. When a vertical merge started in that row, the cells
/// below continued nothing (docx.table_merges failed, so the decision could
/// not be saved). The merge now starts in the next row, as delete_table_row
/// does it.
#[test]
fn removing_a_tracked_row_that_starts_a_merge_keeps_the_table_valid() {
    let vcell = |merge: &str, text: &str| {
        format!(
            r#"<w:tc><w:tcPr><w:tcW w:w="4680" w:type="dxa"/>{merge}</w:tcPr>{}</w:tc>"#,
            p(text)
        )
    };
    for (mark, decision) in [
        (r#"<w:ins w:id="1" w:author="Bob"/>"#, "reject_revisions"),
        (r#"<w:del w:id="1" w:author="Bob"/>"#, "accept_revisions"),
    ] {
        let t = table(&format!(
            r#"<w:tr>{}{}</w:tr><w:tr><w:trPr>{mark}</w:trPr>{}{}</w:tr><w:tr>{}{}</w:tr><w:tr>{}{}</w:tr>"#,
            cell("a"),
            cell("b"),
            vcell(r#"<w:vMerge w:val="restart"/>"#, "merged"),
            cell("c"),
            vcell("<w:vMerge/>", ""),
            cell("d"),
            vcell("<w:vMerge/>", ""),
            cell("e"),
        ));
        let mut s = doc(&format!("{}{}", p("Intro."), t)).session();
        commit(&mut s, json!({"op": decision, "all": true}));
        verify_passes(&s);
        let grid = read(&s, "t1");
        assert_eq!(grid["row_count"], 3, "{grid}");
    }
}

/// A field can run over several paragraphs (a table of contents does).
/// Deleting one of them took the field's begin or end mark with it:
/// untracked, verify failed (docx.fields) at save; tracked, the deletion was
/// written and accepting it later failed the same way. Both are refused,
/// with the whole field's paragraphs as the option.
#[test]
fn deleting_part_of_a_field_that_spans_paragraphs_is_refused() {
    let body = format!(
        "{}{}{}{}{}",
        p("Contents"),
        r#"<w:p><w:r><w:fldChar w:fldCharType="begin"/></w:r><w:r><w:instrText xml:space="preserve"> TOC \o "1-3" </w:instrText></w:r><w:r><w:fldChar w:fldCharType="separate"/></w:r><w:r><w:t>One	1</w:t></w:r></w:p>"#,
        p("Two\t2"),
        r#"<w:p><w:r><w:t>Three	3</w:t></w:r><w:r><w:fldChar w:fldCharType="end"/></w:r></w:p>"#,
        p("After."),
    );
    for track in [None, Some(json!({"author": "Rowan"}))] {
        // a paragraph in the middle of the result holds no field mark and may go
        let mut s = doc(&body).session();
        let mut op = json!({"op": "delete_paragraph", "target": "p3"});
        if let Some(t) = &track {
            op["track"] = t.clone();
        }
        commit(&mut s, op);
        verify_passes(&s);
        // the paragraphs with the begin and the end mark may not go alone
        for target in ["p2", "p4"] {
            let mut s = doc(&body).session();
            let mut op = json!({"op": "delete_paragraph", "target": target});
            if let Some(t) = &track {
                op["track"] = t.clone();
            }
            let r = refused(&mut s, op);
            assert_eq!(kind(&r), "unsupported_structure", "{}", r.why);
            assert!(r.why.contains("TOC"), "{}", r.why);
            commit(&mut s, serde_json::Value::Array(r.options[0].ops.clone()));
            verify_passes(&s);
            if track.is_some() {
                commit(&mut s, json!({"op": "accept_revisions", "all": true}));
                verify_passes(&s);
            }
            assert_eq!(texts(&s, "body").concat(), "ContentsAfter.");
        }
    }
}

/// One apply that adds a footer part, removes it again (copy_headers_footers
/// drops footers no section uses) and then adds a part under the same name
/// saved a file without that part: its relationship pointed at nothing. The
/// in-memory document was fine (verify passed); only the saved bytes lost it.
#[test]
fn a_part_added_removed_and_added_again_in_one_apply_is_saved() {
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("letterhead.docx");
    std::fs::write(
        &src,
        doc(&p("Letterhead source."))
            .header(1, &p("Source header"))
            .bytes(),
    )
    .unwrap();
    let mut s = doc(&p("Body text.")).session();
    commit(
        &mut s,
        json!([
            {"op": "set_footer", "text": "first footer"},
            {"op": "copy_headers_footers", "source": src.display().to_string()},
            {"op": "set_footer", "text": "first page footer", "type": "first"},
        ]),
    );
    verify_passes(&s);
    let saved = session(s.engine().package().to_bytes().unwrap());
    verify_passes(&saved);
    let names: Vec<String> = saved.engine().package().part_names();
    for r in lumeo_core::rels::relationships(saved.engine().package(), "word/document.xml").unwrap()
    {
        if let Some(t) = r.target_part.filter(|_| !r.external) {
            assert!(
                names.contains(&t),
                "{t} is related but not saved: {names:?}"
            );
        }
    }
}

/// fill_control on a locked control checked the lock before the value: a
/// value the control cannot take was refused as protected, and the
/// acknowledge_protection option then failed with invalid_op.
#[test]
fn fill_control_checks_the_value_before_the_lock() {
    let control = r#"<w:p><w:sdt><w:sdtPr><w:tag w:val="ref"/><w:lock w:val="contentLocked"/><w:text/></w:sdtPr><w:sdtContent><w:r><w:t>AB-12</w:t></w:r></w:sdtContent></w:sdt></w:p>"#;
    let mut s = doc(&format!("{}{}", p("Intro."), control)).session();
    let r = refused(
        &mut s,
        json!({"op": "fill_control", "tag": "ref", "value": "two\nlines"}),
    );
    assert_eq!(kind(&r), "invalid_op", "{}", r.why);
    let r = refused(
        &mut s,
        json!({"op": "fill_control", "tag": "ref", "value": "CD-34"}),
    );
    assert_eq!(kind(&r), "protected_content", "{}", r.why);
    commit(&mut s, serde_json::Value::Array(r.options[0].ops.clone()));
    verify_passes(&s);
}

fn fixture(name: &str) -> Session {
    let path = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/corpus/paper-evals")
        .join(name);
    session(std::fs::read(path).unwrap())
}

/// A content control locked with w:lock contentLocked cannot be edited in
/// Word, and fill_control refuses it; replace_text and the other content
/// ops must refuse it too instead of rewriting it.
#[test]
fn text_ops_refuse_a_content_locked_control() {
    let control = r#"<w:p><w:r><w:t xml:space="preserve">Ref: </w:t></w:r><w:sdt><w:sdtPr><w:tag w:val="ref"/><w:lock w:val="contentLocked"/><w:text/></w:sdtPr><w:sdtContent><w:r><w:t>AB-12</w:t></w:r></w:sdtContent></w:sdt></w:p>"#;
    let mut s = doc(&format!("{}{}", p("Intro."), control)).session();
    for track in [None, Some(json!({"author": "Rowan"}))] {
        let mut op = json!({"op": "replace_text", "target": {"text": "AB-12"}, "with": "CD-34"});
        if let Some(t) = &track {
            op["track"] = t.clone();
        }
        let r = refused(&mut s, op);
        assert_eq!(kind(&r), "protected_content", "{}", r.why);
        assert!(r.why.contains("ref"), "{}", r.why);
    }
    // text outside the control is still editable
    commit(
        &mut s,
        json!({"op": "replace_text", "target": {"text": "Ref:"}, "with": "Code:"}),
    );
    verify_passes(&s);
}

/// Text that a control bound to custom XML shows comes from the XML: an
/// edit of the text alone leaves the two out of step (verify failed and
/// the apply was refused at "verify" with no way forward). The refusal names
/// the control and offers fill_control, which changes both.
#[test]
fn text_ops_on_a_bound_control_offer_fill_control() {
    let mut s = fixture("data-bound-control-sync--bound-control-source.docx");
    let r = refused(
        &mut s,
        json!({"op": "replace_text", "target": {"text": "Old", "paragraph": "p3"}, "with": "New"}),
    );
    assert_ne!(r.location.as_deref(), Some("verify"), "{}", r.why);
    assert!(r.why.contains("company-legal-name"), "{}", r.why);
    let fix = r
        .options
        .iter()
        .flat_map(|o| o.ops.iter())
        .find(|o| o["op"] == "fill_control")
        .unwrap_or_else(|| panic!("no fill_control option: {}", r.why))
        .clone();
    assert_eq!(fix["value"], "New Company");
    commit(&mut s, fix);
    verify_passes(&s);
    assert_eq!(texts(&s, "body")[2], "New Company");
}
