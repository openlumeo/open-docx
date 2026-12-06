//! Authoring: new documents, `insert_blocks`, `insert_from`, `set_header` /
//! `set_footer`, `copy_headers_footers`, on generated documents and on the
//! MIT eval fixtures in tests/corpus/paper-evals.

mod common;

use common::*;
use lumeo_core::Session;
use serde_json::{json, Value};
use std::io::{Cursor, Write};
use std::path::PathBuf;

fn corpus(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/corpus/paper-evals")
        .join(name)
}

fn open(name: &str) -> Session {
    session(std::fs::read(corpus(name)).unwrap())
}

const REPORT: &str = "rich-block-insertion--eval_fixture_03_structured_surfaces.docx";
const SUPPLIER: &str = "atomic-block-track-delete--eval_fixture_02_edit_surgery.docx";
const DESTINATION: &str = "cross-document-composition--eval_fixture_04_review_and_hygiene.docx";
const LETTERHEAD: &str = "append-source-letterhead--letterhead-source.docx";
const PACKET: &str = "append-source-letterhead--letterhead-destination.docx";

fn changed_parts(s: &Session) -> Vec<String> {
    let mut v: Vec<String> = s
        .engine()
        .package()
        .parts_info()
        .into_iter()
        .filter(|p| p.state != "original")
        .map(|p| format!("{} {}", p.state, p.name))
        .collect();
    v.sort();
    v
}

fn has_part(s: &Session, name: &str) -> bool {
    s.engine().package().has_part(name)
}

/// A new, empty document as `lumeo-docx new FILE.docx` makes it.
fn blank() -> Session {
    let mut w = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let opts =
        zip::write::SimpleFileOptions::default().last_modified_time(zip::DateTime::default());
    for (name, body) in lumeo_docx::blank::parts(None).unwrap() {
        w.start_file(name.as_str(), opts).unwrap();
        w.write_all(body.as_bytes()).unwrap();
    }
    session(w.finish().unwrap().into_inner())
}

/// Write a generated document to a file another document can copy from.
fn saved(dir: &tempfile::TempDir, name: &str, d: &Doc) -> String {
    let path = dir.path().join(name);
    std::fs::write(&path, d.bytes()).unwrap();
    path.display().to_string()
}

fn items<'a>(r: &'a lumeo_core::Receipt, what: &str) -> Vec<&'a lumeo_core::ItemChange> {
    r.items.iter().filter(|i| i.what == what).collect()
}

fn count(hay: &str, needle: &str) -> usize {
    hay.matches(needle).count()
}

fn report() -> Doc {
    doc(&format!(
        "{}{}{}{}",
        heading(1, "Completed work"),
        p("Implementation plan"),
        p("The review meeting remains scheduled for Friday."),
        r#"<w:tbl><w:tblPr><w:tblW w:w="0" w:type="auto"/></w:tblPr><w:tblGrid><w:gridCol w:w="9000"/></w:tblGrid><w:tr><w:tc><w:tcPr><w:tcW w:w="9000" w:type="dxa"/></w:tcPr><w:p><w:r><w:t>Cell text</w:t></w:r></w:p></w:tc></w:tr></w:tbl>"#,
    ))
    .styles()
}

// ---------------------------------------------------------------- new documents

#[test]
fn a_new_document_is_complete_and_the_same_every_time() {
    let s = blank();
    verify_passes(&s);
    let pkg = s.engine().package();
    for part in [
        "[Content_Types].xml",
        "_rels/.rels",
        "docProps/app.xml",
        "docProps/core.xml",
        "word/document.xml",
        "word/_rels/document.xml.rels",
        "word/styles.xml",
        "word/settings.xml",
        "word/fontTable.xml",
    ] {
        assert!(pkg.has_part(part), "{part}");
    }
    let styles = part(&s, "word/styles.xml");
    for id in [
        "Normal",
        "Heading1",
        "Heading9",
        "Title",
        "ListParagraph",
        "TableGrid",
        "Hyperlink",
        "FootnoteText",
        "CommentReference",
        "Header",
        "Footer",
    ] {
        assert!(styles.contains(&format!(r#"w:styleId="{id}""#)), "{id}");
    }
    // one default style of each kind
    assert_eq!(count(&styles, r#"w:default="1""#), 4);
    assert!(main(&s).contains(r#"<w:pgSz w:w="12240" w:h="15840"/>"#));
    // nothing of the machine or the clock
    let all: String = pkg
        .part_names()
        .iter()
        .map(|n| pkg.part_str(n).unwrap())
        .collect();
    assert!(
        !all.contains("dcterms:created") && !all.contains("rsid"),
        "{all}"
    );
    assert_eq!(
        lumeo_docx::blank::parts(None).unwrap(),
        lumeo_docx::blank::parts(None).unwrap()
    );
    let outline = s.engine().outline(1000).unwrap();
    assert_eq!(outline["format"], "docx", "{outline}");
}

#[test]
fn a_new_document_is_authored_from_nothing() {
    let mut s = blank();
    let r = commit(
        &mut s,
        json!([
            {"op": "insert_blocks", "at": "end", "blocks": [
                {"type": "title", "text": "Quarterly Review Memo"},
                {"type": "heading", "level": 1, "text": "Decision"},
                {"type": "paragraph", "runs": [
                    {"text": "Approve", "bold": true},
                    " the ",
                    {"text": "renewal", "footnote": "Renewal subject to final approval."},
                    " on ",
                    {"text": "revised terms", "comment": {"text": "Confirm pricing before signature.", "author": "Review Lead", "initials": "RL", "date": "2026-07-13T09:00:00Z"}},
                    "."
                ]},
                {"type": "paragraph", "runs": [{"text": "Policy portal", "link": "https://example.org/policies"}]},
                {"type": "table", "rows": [["Owner", "Status"], ["Legal", "Pending"]]}
            ]},
            {"op": "set_footer", "runs": [{"text": "Page "}, {"field": "PAGE"}], "align": "center"},
            {"op": "set_protection", "mode": "comments"}
        ]),
    );
    verify_passes(&s);
    let xml = main(&s);
    // the empty paragraph of the blank document is gone: the title is first
    assert!(xml.contains(r#"<w:body><w:p><w:pPr><w:pStyle w:val="Title"/></w:pPr><w:r><w:t>Quarterly Review Memo</w:t></w:r></w:p><w:p><w:pPr><w:pStyle w:val="Heading1"/></w:pPr>"#), "{xml}");
    assert!(xml.contains(r#"<w:r><w:rPr><w:b/></w:rPr><w:t>Approve</w:t></w:r><w:r><w:t xml:space="preserve"> the </w:t></w:r><w:r><w:t>renewal</w:t></w:r><w:r><w:rPr><w:rStyle w:val="FootnoteReference"/></w:rPr><w:footnoteReference w:id="1"/></w:r>"#), "{xml}");
    assert!(xml.contains(r#"<w:commentRangeStart w:id="0"/><w:r><w:t>revised terms</w:t></w:r><w:commentRangeEnd w:id="0"/><w:r><w:rPr><w:rStyle w:val="CommentReference"/></w:rPr><w:commentReference w:id="0"/></w:r><w:r><w:t>.</w:t></w:r></w:p>"#), "{xml}");
    assert!(xml.contains(r#"<w:hyperlink r:id="rId6" w:history="1"><w:r><w:rPr><w:rStyle w:val="Hyperlink"/></w:rPr><w:t>Policy portal</w:t></w:r></w:hyperlink>"#), "{xml}");
    // a table is followed by a paragraph; no namespace is declared twice
    assert!(
        xml.contains(
            "</w:tbl><w:p/><w:sectPr><w:footerReference w:type=\"default\" r:id=\"rId7\"/>"
        ),
        "{xml}"
    );
    assert_eq!(count(&xml, "xmlns:w="), 1, "{xml}");
    let notes = part(&s, "word/footnotes.xml");
    assert!(notes.contains(r#"<w:footnote w:id="1"><w:p><w:pPr><w:pStyle w:val="FootnoteText"/></w:pPr><w:r><w:rPr><w:rStyle w:val="FootnoteReference"/></w:rPr><w:footnoteRef/></w:r><w:r><w:t xml:space="preserve"> Renewal subject to final approval.</w:t></w:r></w:p></w:footnote>"#), "{notes}");
    assert!(notes.contains(r#"w:type="separator" w:id="-1""#));
    let comments = part(&s, "word/comments.xml");
    assert!(comments.contains(r#"<w:comment w:id="0" w:author="Review Lead" w:date="2026-07-13T09:00:00Z" w:initials="RL">"#), "{comments}");
    let footer = part(&s, "word/footer1.xml");
    assert!(footer.contains(r#"<w:pPr><w:pStyle w:val="Footer"/><w:jc w:val="center"/></w:pPr><w:r><w:t xml:space="preserve">Page </w:t></w:r><w:r><w:fldChar w:fldCharType="begin"/></w:r><w:r><w:instrText xml:space="preserve"> PAGE </w:instrText></w:r><w:r><w:fldChar w:fldCharType="separate"/></w:r><w:r><w:t>1</w:t></w:r><w:r><w:fldChar w:fldCharType="end"/></w:r>"#), "{footer}");
    let types = part(&s, "[Content_Types].xml");
    for p in ["footnotes", "comments", "footer1"] {
        assert!(
            types.contains(&format!(r#"PartName="/word/{p}.xml""#)),
            "{p}"
        );
    }
    assert!(part(&s, "word/settings.xml")
        .contains(r#"<w:documentProtection w:edit="comments" w:enforcement="1"/>"#));
    // the receipt names every block where it now is
    assert_eq!(r.items[0].location, "body/p1");
    assert_eq!(r.items[0].what, "title");
    assert_eq!(items(&r, "table")[0].location, "body/p5-p8");
    assert!(r.items.iter().any(|i| i.what == "paragraph"
        && i.after
            == Some(json!(
                "the empty paragraph the story held was replaced by the new content"
            ))));
    assert_eq!(texts(&s, "footer1"), ["Page 1"]);
    assert_eq!(
        read(&s, "notes")["notes"][0]["text"],
        "Renewal subject to final approval."
    );
    // naming the empty paragraph instead of "at" gives the same document; a table keeps it as the paragraph after it
    for place in ["after", "before"] {
        let mut s = blank();
        commit(
            &mut s,
            json!({"op": "insert_blocks", place: "p1", "blocks": ["Only paragraph."]}),
        );
        assert_eq!(texts(&s, "body"), ["Only paragraph."]);
        let mut s = blank();
        commit(
            &mut s,
            json!({"op": "insert_blocks", place: "p1", "blocks": [{"type": "table", "rows": [["a"]]}]}),
        );
        assert_eq!(texts(&s, "body"), ["a", ""]);
        verify_passes(&s);
    }
    // a link needs an address Word can follow
    let mut s = blank();
    for bad in ["example.org/page", "see this", "#two words", "#"] {
        let r = refused(
            &mut s,
            json!({"op": "insert_blocks", "at": "end", "blocks": [{"type": "paragraph", "runs": [{"text": "x", "link": bad}]}]}),
        );
        assert!(
            r.why
                .contains("blocks[0].runs[0].link must be an address with its scheme"),
            "{bad}: {}",
            r.why
        );
    }
}

// ---------------------------------------------------------------- insert_blocks

#[test]
fn blocks_go_in_in_order_with_real_lists_tables_and_the_styles_they_need() {
    let mut s = report().session();
    assert!(!has_part(&s, "word/numbering.xml"));
    let r = commit(
        &mut s,
        json!({"op": "insert_blocks", "after": {"text": "Implementation plan"}, "blocks": [
            {"type": "heading", "level": 3, "runs": [{"text": "Implementation", "bold": true}, {"text": " overview", "italic": true}]},
            {"type": "list", "kind": "number", "items": [
                "Confirm the scope",
                {"text": "Assign the owners", "sublist": {"kind": "bullet", "items": ["Legal review", "Finance review"]}},
                {"text": "Close", "sublist": {"items": ["Sign"]}}
            ]},
            {"type": "table", "rows": [["Metric", "Value"], ["Coverage", "Complete"]]},
            {"type": "page_break"}
        ]}),
    );
    verify_passes(&s);
    let xml = main(&s);
    assert!(xml.contains(r#"<w:p><w:pPr><w:pStyle w:val="Heading3"/></w:pPr><w:r><w:rPr><w:b/></w:rPr><w:t>Implementation</w:t></w:r><w:r><w:rPr><w:i/></w:rPr><w:t xml:space="preserve"> overview</w:t></w:r></w:p>"#), "{xml}");
    // a numbered list, a bulleted sublist of its own, a numbered sublist on the list's second level
    assert!(xml.contains(r#"<w:p><w:pPr><w:numPr><w:ilvl w:val="0"/><w:numId w:val="1"/></w:numPr></w:pPr><w:r><w:t>Confirm the scope</w:t></w:r></w:p>"#), "{xml}");
    assert!(xml.contains(r#"<w:p><w:pPr><w:numPr><w:ilvl w:val="1"/><w:numId w:val="2"/></w:numPr></w:pPr><w:r><w:t>Legal review</w:t></w:r></w:p>"#), "{xml}");
    assert!(xml.contains(r#"<w:p><w:pPr><w:numPr><w:ilvl w:val="1"/><w:numId w:val="1"/></w:numPr></w:pPr><w:r><w:t>Sign</w:t></w:r></w:p>"#), "{xml}");
    assert!(xml.contains(r#"<w:tbl><w:tblPr><w:tblStyle w:val="TableGrid"/><w:tblW w:w="0" w:type="auto"/><w:tblLook "#), "{xml}");
    assert!(xml.contains(r#"<w:tblGrid><w:gridCol w:w="4680"/><w:gridCol w:w="4680"/></w:tblGrid><w:tr><w:tc><w:tcPr><w:tcW w:w="4680" w:type="dxa"/></w:tcPr><w:p><w:r><w:t>Metric</w:t></w:r></w:p></w:tc>"#), "{xml}");
    assert!(xml.contains(r#"</w:tbl><w:p><w:r><w:br w:type="page"/></w:r></w:p><w:p><w:r><w:t xml:space="preserve">The review meeting"#), "{xml}");
    let numbering = part(&s, "word/numbering.xml");
    assert!(numbering.contains(r#"<w:abstractNum w:abstractNumId="0"><w:nsid w:val="4C4D0000"/><w:multiLevelType w:val="multilevel"/><w:lvl w:ilvl="0"><w:start w:val="1"/><w:numFmt w:val="decimal"/><w:lvlText w:val="%1."/>"#), "{numbering}");
    assert!(numbering.contains(r#"<w:lvl w:ilvl="1"><w:start w:val="1"/><w:numFmt w:val="lowerLetter"/><w:lvlText w:val="%2."/>"#));
    assert!(numbering.contains(r#"<w:abstractNum w:abstractNumId="1"><w:nsid w:val="4C4D0001"/><w:multiLevelType w:val="multilevel"/><w:lvl w:ilvl="0"><w:start w:val="1"/><w:numFmt w:val="bullet"/>"#));
    // definitions first, then the lists
    assert!(numbering.ends_with(r#"</w:abstractNum><w:num w:numId="1"><w:abstractNumId w:val="0"/></w:num><w:num w:numId="2"><w:abstractNumId w:val="1"/></w:num></w:numbering>"#), "{numbering}");
    // built-in styles the document lacked were added, based on its own default style
    let styles = part(&s, "word/styles.xml");
    assert!(styles.contains(r#"<w:style w:type="paragraph" w:styleId="Heading3"><w:name w:val="heading 3"/><w:basedOn w:val="Normal"/><w:next w:val="Normal"/>"#), "{styles}");
    assert!(styles.contains(r#"<w:style w:type="table" w:styleId="TableGrid"><w:name w:val="Table Grid"/><w:uiPriority"#), "{styles}");
    assert_eq!(count(&styles, r#"w:default="1""#), 1);
    assert_eq!(
        changed_parts(&s),
        [
            "added word/numbering.xml",
            "modified [Content_Types].xml",
            "modified word/_rels/document.xml.rels",
            "modified word/document.xml",
            "modified word/styles.xml",
        ]
    );
    let what: Vec<(&str, &str)> = r
        .items
        .iter()
        .filter(|i| i.cause == lumeo_core::Cause::Requested)
        .map(|i| (i.what.as_str(), i.location.as_str()))
        .collect();
    assert_eq!(
        what,
        [
            ("heading", "body/p3"),
            ("numbered_item", "body/p4"),
            ("numbered_item", "body/p5"),
            ("bullet_item", "body/p6"),
            ("bullet_item", "body/p7"),
            ("numbered_item", "body/p8"),
            ("numbered_item", "body/p9"),
            ("table", "body/p10-p13"),
            ("page_break", "body/p14"),
        ]
    );
    let shifted = items(&r, "paragraph_ids")[0];
    assert_eq!(shifted.before, Some(json!("p3-p4")));
    assert_eq!(shifted.after, Some(json!("p15-p16")));
    let tables = items(&r, "table_ids")[0];
    assert_eq!(
        (tables.before.clone(), tables.after.clone()),
        (Some(json!("t1")), Some(json!("t2")))
    );
    assert_eq!(read(&s, "t1")["rows"].as_array().unwrap().len(), 2);
}

#[test]
fn a_new_list_uses_the_definition_the_document_s_own_lists_use() {
    let mut s = open(REPORT);
    commit(
        &mut s,
        json!({"op": "insert_blocks", "after": {"text": "Implementation plan"}, "blocks": [
            {"type": "list", "kind": "number", "items": ["Confirm the scope", {"text": "Assign the owners", "sublist": {"kind": "bullet", "items": ["Legal review"]}}]}
        ]}),
    );
    verify_passes(&s);
    let xml = main(&s);
    // the existing list keeps its numbering; the new list is its own
    assert!(xml.contains(
        r#"<w:numId w:val="10"/></w:numPr></w:pPr><w:r><w:t>Existing checklist item</w:t>"#
    ));
    assert!(xml.contains(r#"<w:p><w:pPr><w:numPr><w:ilvl w:val="0"/><w:numId w:val="11"/></w:numPr></w:pPr><w:r><w:t>Confirm the scope</w:t></w:r></w:p>"#), "{xml}");
    // the sublist looks like the list it is in: no paragraph style of its own
    assert!(xml.contains(r#"<w:p><w:pPr><w:numPr><w:ilvl w:val="1"/><w:numId w:val="12"/></w:numPr></w:pPr><w:r><w:t>Legal review</w:t></w:r></w:p>"#), "{xml}");
    let numbering = part(&s, "word/numbering.xml");
    // same definition, numbered from 1 again; a bullet definition with a second level is new
    assert!(numbering.contains(r#"<w:num w:numId="11"><w:abstractNumId w:val="9"/><w:lvlOverride w:ilvl="0"><w:startOverride w:val="1"/></w:lvlOverride></w:num><w:num w:numId="12"><w:abstractNumId w:val="10"/></w:num></w:numbering>"#), "{numbering}");
    assert_eq!(
        changed_parts(&s),
        ["modified word/document.xml", "modified word/numbering.xml"]
    );
    // a second list is a third instance, not a continuation
    commit(
        &mut s,
        json!({"op": "insert_blocks", "at": "end", "blocks": [{"type": "list", "kind": "number", "items": ["Again"]}]}),
    );
    assert!(part(&s, "word/numbering.xml")
        .contains(r#"<w:num w:numId="13"><w:abstractNumId w:val="9"/><w:lvlOverride"#));
    verify_passes(&s);
}

#[test]
fn plain_text_takes_after_the_paragraph_it_is_put_next_to() {
    let body = format!(
        "{}{}{}",
        heading(2, "2.1 Detail"),
        r#"<w:p><w:pPr><w:spacing w:after="120"/><w:jc w:val="both"/><w:rPr><w:sz w:val="22"/></w:rPr></w:pPr><w:r><w:rPr><w:b/><w:sz w:val="22"/></w:rPr><w:t xml:space="preserve">Notice: </w:t></w:r><w:r><w:rPr><w:rFonts w:ascii="Georgia"/><w:sz w:val="22"/></w:rPr><w:t>Send renewal notices to the account manager.</w:t></w:r></w:p>"#,
        p("Last."),
    );
    let mut s = doc(&body).styles().session();
    let r = commit(
        &mut s,
        json!({"op": "insert_blocks", "after": {"text": "Notice: Send"}, "blocks": [
            "Body text.",
            {"type": "paragraph", "text": "Styled.", "style": "Body Text"},
            {"type": "list", "kind": "bullet", "items": ["Item"]},
            {"type": "table", "rows": [["Cell"]]}
        ]}),
    );
    let xml = main(&s);
    // paragraph formatting of the anchor, run formatting of most of its text (not the bold label)
    assert!(xml.contains(r#"<w:p><w:pPr><w:spacing w:after="120"/><w:jc w:val="both"/></w:pPr><w:r><w:rPr><w:rFonts w:ascii="Georgia"/><w:sz w:val="22"/></w:rPr><w:t>Body text.</w:t></w:r></w:p>"#), "{xml}");
    // a named style is taken as it is
    assert!(
        xml.contains(
            r#"<w:p><w:pPr><w:pStyle w:val="BodyText"/></w:pPr><w:r><w:t>Styled.</w:t></w:r></w:p>"#
        ),
        "{xml}"
    );
    // list items and cells take the run formatting only
    assert!(xml.contains(r#"<w:numId w:val="1"/></w:numPr></w:pPr><w:r><w:rPr><w:rFonts w:ascii="Georgia"/><w:sz w:val="22"/></w:rPr><w:t>Item</w:t></w:r></w:p>"#), "{xml}");
    assert!(xml.contains(r#"</w:tcPr><w:p><w:r><w:rPr><w:rFonts w:ascii="Georgia"/><w:sz w:val="22"/></w:rPr><w:t>Cell</w:t></w:r></w:p></w:tc>"#), "{xml}");
    assert!(r
        .items
        .iter()
        .any(|i| i.what == "formatting" && i.location == "body/p2"));
    // after a heading: the style the heading names as next
    commit(
        &mut s,
        json!({"op": "insert_blocks", "after": {"text": "2.1 Detail"}, "blocks": ["Under the heading."]}),
    );
    assert!(main(&s).contains(r#"<w:p><w:pPr><w:pStyle w:val="BodyText"/></w:pPr><w:r><w:t>Under the heading.</w:t></w:r></w:p>"#));
    verify_passes(&s);
}

#[test]
fn runs_carry_links_notes_comments_and_fields_into_a_document_that_had_none() {
    let mut s = doc(&p("Start.")).styles().session();
    let op = |text: &str| {
        json!({"op": "insert_blocks", "at": "end", "blocks": [{"type": "paragraph", "runs": [
            {"text": text, "link": "https://example.org/a?x=1&y=2"},
            {"text": " and more", "link": "https://example.org/a?x=1&y=2", "italic": true},
            {"text": " jump", "link": "#Target"},
            {"text": " noted", "footnote": "A footnote.", "endnote": "An endnote."},
            {"text": " reviewed", "underline": true, "comment": {"text": "Line one\nLine two", "author": "Ann"}},
            {"text": " on "},
            {"field": "DATE \\@ \"d MMMM yyyy\"", "bold": true}
        ]}]})
    };
    commit(&mut s, op("first"));
    commit(&mut s, op("second"));
    verify_passes(&s);
    let xml = main(&s);
    // runs with one address share one link element and one relationship
    assert!(xml.contains(r#"<w:hyperlink r:id="rId1" w:history="1"><w:r><w:rPr><w:rStyle w:val="Hyperlink"/></w:rPr><w:t>first</w:t></w:r><w:r><w:rPr><w:rStyle w:val="Hyperlink"/><w:i/></w:rPr><w:t xml:space="preserve"> and more</w:t></w:r></w:hyperlink><w:hyperlink w:anchor="Target" w:history="1">"#), "{xml}");
    assert_eq!(
        count(&part(&s, "word/_rels/document.xml.rels"), "example.org"),
        1
    );
    assert!(part(&s, "word/_rels/document.xml.rels")
        .contains("Target=\"https://example.org/a?x=1&amp;y=2\" TargetMode=\"External\""));
    // ids go up: notes from 1, comments from 0
    assert!(
        xml.contains(r#"<w:footnoteReference w:id="1"/>"#)
            && xml.contains(r#"<w:footnoteReference w:id="2"/>"#)
    );
    assert!(xml.contains(r#"<w:endnoteReference w:id="2"/>"#));
    assert!(xml.contains(r#"<w:commentRangeStart w:id="1"/><w:r><w:rPr><w:u w:val="single"/></w:rPr><w:t xml:space="preserve"> reviewed</w:t></w:r><w:commentRangeEnd w:id="1"/>"#), "{xml}");
    assert_eq!(count(&part(&s, "word/comments.xml"), "<w:p>"), 4);
    // a field Word has to compute is marked for an update; formatting covers the whole field
    assert!(xml.contains(r#"<w:r><w:rPr><w:b/></w:rPr><w:fldChar w:fldCharType="begin" w:dirty="true"/></w:r><w:r><w:rPr><w:b/></w:rPr><w:instrText xml:space="preserve"> DATE \@ "d MMMM yyyy" </w:instrText></w:r><w:r><w:rPr><w:b/></w:rPr><w:fldChar w:fldCharType="separate"/></w:r><w:r><w:rPr><w:b/></w:rPr><w:fldChar w:fldCharType="end"/></w:r>"#), "{xml}");
    for part_name in ["footnotes", "endnotes", "comments"] {
        assert!(has_part(&s, &format!("word/{part_name}.xml")));
    }
    assert_eq!(
        read(&s, "comments")["comments"].as_array().unwrap().len(),
        2
    );
    assert_eq!(read(&s, "links")["links"].as_array().unwrap().len(), 4);
}

#[test]
fn tracked_blocks_are_insertions_a_reviewer_can_reject() {
    let d = doc(&format!("{}{}", p("Before."), p("After.")))
        .styles()
        .settings(r#"<w:trackRevisions/><w:documentProtection w:edit="trackedChanges" w:enforcement="1"/>"#);
    let mut s = d.session();
    let op = json!({"op": "insert_blocks", "after": "p1", "blocks": [
        {"type": "paragraph", "runs": ["See ", {"text": "the portal", "link": "https://example.org"}]},
        {"type": "table", "rows": [["A"]]}
    ]});
    let r = refused(&mut s, op.clone());
    assert_eq!(kind(&r), "protected_content");
    let mut tracked = op.clone();
    tracked["track"] = json!({"author": "Ann", "date": "2026-07-13T09:00:00Z"});
    let r = commit(&mut s, tracked);
    verify_passes(&s);
    let xml = main(&s);
    // the paragraph mark, the runs (inside a link too), the table row and what its cells hold
    assert!(xml.contains(r#"<w:p><w:pPr><w:rPr><w:ins w:id="1" w:author="Ann" w:date="2026-07-13T09:00:00Z"/></w:rPr></w:pPr><w:ins w:id="2" w:author="Ann" w:date="2026-07-13T09:00:00Z"><w:r><w:t xml:space="preserve">See </w:t></w:r></w:ins><w:hyperlink r:id="rId1" w:history="1"><w:ins w:id="3" w:author="Ann" w:date="2026-07-13T09:00:00Z"><w:r><w:rPr><w:rStyle w:val="Hyperlink"/></w:rPr><w:t>the portal</w:t></w:r></w:ins></w:hyperlink></w:p>"#), "{xml}");
    assert!(xml.contains(r#"<w:p><w:pPr><w:rPr><w:ins w:id="5" w:author="Ann" w:date="2026-07-13T09:00:00Z"/></w:rPr></w:pPr><w:ins w:id="6" w:author="Ann" w:date="2026-07-13T09:00:00Z"><w:r><w:t>A</w:t></w:r></w:ins></w:p></w:tc>"#), "{xml}");
    assert!(xml.contains(r#"<w:tr><w:trPr><w:ins w:id="4" w:author="Ann" w:date="2026-07-13T09:00:00Z"/></w:trPr>"#), "{xml}");
    // rejecting every insertion gives the document back
    assert_eq!(resolved_text(&xml, false), ["Before.", "After."]);
    assert_eq!(
        resolved_text(&xml, true)[..3],
        ["Before.", "See the portal", "A"]
    );
    assert_eq!(
        items(&r, "revisions")[0].after.as_ref().unwrap()["count"],
        6
    );
    assert!(r
        .warnings
        .iter()
        .all(|w| !w.contains("Track Changes is switched on")));
}

#[test]
fn blocks_can_go_before_a_table_into_a_cell_and_into_a_header() {
    let mut s = report().header(1, &p("Old header")).session();
    // before a table by its address; a new table next to it is kept apart
    commit(
        &mut s,
        json!({"op": "insert_blocks", "before": "t1", "blocks": [{"type": "table", "rows": [["New"]], "widths": [2880]}]}),
    );
    let xml = main(&s);
    assert!(xml.contains(r#"<w:gridCol w:w="2880"/></w:tblGrid><w:tr><w:tc><w:tcPr><w:tcW w:w="2880" w:type="dxa"/></w:tcPr><w:p><w:r><w:t>New</w:t></w:r></w:p></w:tc></w:tr></w:tbl><w:p/><w:tbl><w:tblPr><w:tblW w:w="0" w:type="auto"/></w:tblPr>"#), "{xml}");
    // into a cell: a nested table takes the width of the cell and is followed by a paragraph
    commit(
        &mut s,
        json!({"op": "insert_blocks", "after": {"text": "Cell text"}, "blocks": ["More.", {"type": "table", "rows": [["a", "b"]], "header": true}]}),
    );
    let xml = main(&s);
    assert!(xml.contains(r#"<w:p><w:r><w:t>Cell text</w:t></w:r></w:p><w:p><w:r><w:t>More.</w:t></w:r></w:p><w:tbl>"#), "{xml}");
    assert!(xml.contains(r#"<w:gridCol w:w="4392"/><w:gridCol w:w="4392"/></w:tblGrid><w:tr><w:trPr><w:tblHeader/></w:trPr><w:tc><w:tcPr><w:tcW w:w="4392" w:type="dxa"/></w:tcPr><w:p><w:r><w:rPr><w:b/></w:rPr><w:t>a</w:t></w:r></w:p></w:tc>"#), "{xml}");
    assert!(
        xml.contains("</w:tbl><w:p/></w:tc></w:tr></w:tbl>"),
        "{xml}"
    );
    // into a header
    commit(
        &mut s,
        json!({"op": "insert_blocks", "at": "header1/start", "blocks": [{"type": "paragraph", "text": "Confidential", "align": "right"}]}),
    );
    assert_eq!(texts(&s, "header1"), ["Confidential", "Old header"]);
    assert!(part(&s, "word/header1.xml").contains(
        r#"<w:p><w:pPr><w:jc w:val="right"/></w:pPr><w:r><w:t>Confidential</w:t></w:r></w:p>"#
    ));
    verify_passes(&s);
}

#[test]
fn what_cannot_be_built_is_refused_before_anything_is_written() {
    let mut s = report().header(1, &p("Old header")).session();
    let cases: Vec<(Value, &str, &str)> = vec![
        (
            json!({"op": "insert_blocks", "blocks": ["x"]}),
            "invalid_op",
            "needs a place",
        ),
        (
            json!({"op": "insert_blocks", "after": "p1", "before": "p2", "blocks": ["x"]}),
            "invalid_op",
            "exactly one of",
        ),
        (
            json!({"op": "insert_blocks", "at": "middle", "blocks": ["x"]}),
            "invalid_op",
            "\"start\" or \"end\"",
        ),
        (
            json!({"op": "insert_blocks", "after": "t1/r1", "blocks": ["x"]}),
            "invalid_op",
            "a table row or cell",
        ),
        (
            json!({"op": "insert_blocks", "at": "end", "blocks": []}),
            "invalid_op",
            "non-empty list of blocks",
        ),
        (
            json!({"op": "insert_blocks", "at": "end", "blocks": [{"type": "chart"}]}),
            "invalid_op",
            "not a block type",
        ),
        (
            json!({"op": "insert_blocks", "at": "end", "blocks": [{"type": "heading", "level": 12, "text": "x"}]}),
            "invalid_op",
            "1 to 9",
        ),
        (
            json!({"op": "insert_blocks", "at": "end", "blocks": [{"type": "paragraph", "runs": [{"text": "x", "colour": "red"}]}]}),
            "invalid_op",
            "unknown field 'colour' in blocks[0].runs[0]",
        ),
        (
            json!({"op": "insert_blocks", "at": "end", "blocks": [{"type": "table", "rows": [["a", "b"], ["c"]]}]}),
            "invalid_op",
            "blocks[0].rows[1] has 1 cell(s) but the first row has 2",
        ),
        (
            json!({"op": "insert_blocks", "at": "end", "blocks": [{"type": "table", "rows": [["a"]], "widths": [1, 2]}]}),
            "invalid_op",
            "one width per column",
        ),
        (
            json!({"op": "insert_blocks", "at": "end", "blocks": [{"type": "list", "items": ["a"]}]}),
            "invalid_op",
            "\"number\" or \"bullet\"",
        ),
        (
            json!({"op": "insert_blocks", "at": "end", "blocks": [{"type": "paragraph", "text": "x", "style": "Fancy"}]}),
            "target_not_found",
            "no paragraph style named 'Fancy'",
        ),
        (
            json!({"op": "insert_blocks", "at": "end", "blocks": [{"type": "table", "rows": [["a"]], "style": "Fancy"}]}),
            "target_not_found",
            "no table style named 'Fancy'",
        ),
        (
            json!({"op": "insert_blocks", "at": "end", "blocks": [{"type": "paragraph", "runs": [{"text": "x", "comment": {"text": "c"}}]}]}),
            "invalid_op",
            "needs \"author\"",
        ),
        (
            json!({"op": "insert_blocks", "at": "end", "blocks": [{"type": "paragraph", "runs": [{"text": "x", "comment": {"text": "c", "author": "A", "date": "today"}}]}]}),
            "invalid_op",
            "UTC time",
        ),
        (
            json!({"op": "insert_blocks", "at": "header1/end", "blocks": [{"type": "paragraph", "runs": [{"text": "x", "footnote": "n"}]}]}),
            "invalid_op",
            "body, not of a header",
        ),
        (
            json!({"op": "insert_blocks", "at": "footer9/end", "blocks": ["x"]}),
            "target_not_found",
            "no story named",
        ),
        (
            json!({"op": "insert_blocks", "after": {"text": "nowhere"}, "blocks": ["x"]}),
            "target_not_found",
            "nowhere",
        ),
    ];
    for (op, want, why) in cases {
        let r = refused(&mut s, op.clone());
        assert_eq!(kind(&r), want, "{op}: {}", r.why);
        assert!(r.why.contains(why), "{op}: {}", r.why);
        assert!(r.location.is_some(), "{op}");
    }
    // all ops apply or none: the first op is not kept when the second fails
    let r = refused(
        &mut s,
        json!([
            {"op": "insert_blocks", "at": "end", "blocks": [{"type": "list", "kind": "bullet", "items": ["kept?"]}]},
            {"op": "insert_blocks", "at": "end", "blocks": [{"type": "chart"}]}
        ]),
    );
    assert!(r.location.unwrap().starts_with("ops[1]"));
    assert!(!main(&s).contains("kept?") && !has_part(&s, "word/numbering.xml"));
    assert!(changed_parts(&s).is_empty());
}

// ---------------------------------------------------------------- headers and footers

fn two_sections() -> Doc {
    let mut d = doc(&format!(
        "{}{}{}",
        p("Section one."),
        r#"<w:p><w:pPr><w:sectPr><w:pgSz w:w="12240" w:h="15840"/></w:sectPr></w:pPr><w:r><w:t>End of one.</w:t></w:r></w:p>"#,
        p("Section two."),
    ))
    .styles()
    .settings("");
    d = d.part(
        "header1.xml",
        "header",
        &format!("{XML}<w:hdr {NS}>{}</w:hdr>", p("First header")),
    );
    d
}

/// `two_sections` with the header named by the first section only.
fn two_sections_main(d: &Doc) -> Vec<u8> {
    let bytes = d.bytes();
    let mut s = session(bytes);
    // the generated fixture has no header reference: give section 1 one
    let rid = "rIdP3";
    let xml = main(&s).replace(
        r#"<w:sectPr><w:pgSz w:w="12240" w:h="15840"/></w:sectPr></w:pPr>"#,
        &format!(r#"<w:sectPr><w:headerReference w:type="default" r:id="{rid}"/><w:pgSz w:w="12240" w:h="15840"/></w:sectPr></w:pPr>"#),
    );
    let _ = &mut s;
    let pkg = s.engine().package();
    let mut w = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let opts =
        zip::write::SimpleFileOptions::default().last_modified_time(zip::DateTime::default());
    for name in pkg.part_names() {
        w.start_file(name.as_str(), opts).unwrap();
        if name == "word/document.xml" {
            w.write_all(xml.as_bytes()).unwrap();
        } else {
            w.write_all(&pkg.part(&name).unwrap()).unwrap();
        }
    }
    w.finish().unwrap().into_inner()
}

#[test]
fn a_header_is_written_replaced_and_its_old_part_removed() {
    let mut s = report().header(1, &p("Old header")).session();
    let r = commit(
        &mut s,
        json!({"op": "set_header", "text": "Quarterly report", "align": "right"}),
    );
    verify_passes(&s);
    // the new part is the one the section names; the old one is gone with its relationship
    assert!(!has_part(&s, "word/header1.xml"));
    let header = part(&s, "word/header2.xml");
    assert!(header.contains(r#"<w:p><w:pPr><w:pStyle w:val="Header"/><w:jc w:val="right"/></w:pPr><w:r><w:t>Quarterly report</w:t></w:r></w:p></w:hdr>"#), "{header}");
    assert_eq!(count(&main(&s), "<w:headerReference"), 1);
    let rels = part(&s, "word/_rels/document.xml.rels");
    assert!(
        !rels.contains("header1.xml") && rels.contains("header2.xml"),
        "{rels}"
    );
    let types = part(&s, "[Content_Types].xml");
    assert!(types.contains(r#"PartName="/word/header2.xml""#) && !types.contains("header1.xml"));
    assert_eq!(r.items[0].location, "header2");
    assert_eq!(r.items[0].before, Some(json!("Old header")));
    assert_eq!(r.items[0].after.as_ref().unwrap()["type"], "default");
    assert!(r
        .items
        .iter()
        .any(|i| i.location == "word/header1.xml" && i.what == "part"));
    assert_eq!(texts(&s, "header2"), ["Quarterly report"]);
    // a footer with blocks; the header is left alone
    commit(
        &mut s,
        json!({"op": "set_footer", "blocks": [{"type": "table", "rows": [["Left", "Right"]]}]}),
    );
    let footer = part(&s, "word/footer1.xml");
    assert!(footer.ends_with("</w:tbl><w:p/></w:ftr>"), "{footer}");
    assert!(has_part(&s, "word/header2.xml"));
    verify_passes(&s);
}

#[test]
fn first_page_and_even_page_variants_switch_their_settings_on() {
    let mut s = report().settings("").session();
    let r = commit(
        &mut s,
        json!([
            {"op": "set_header", "text": "Running"},
            {"op": "set_header", "text": "Cover", "type": "first"},
            {"op": "set_footer", "runs": [{"field": "PAGE"}], "type": "even", "align": "left"}
        ]),
    );
    verify_passes(&s);
    let xml = main(&s);
    // references first, the switch at its place among the section's properties
    assert!(xml.contains(r#"<w:sectPr><w:headerReference w:type="default" r:id="rId1"/><w:headerReference w:type="first" r:id="rId2"/><w:footerReference w:type="even" r:id="rId3"/><w:pgSz w:w="12240" w:h="15840"/><w:titlePg/></w:sectPr>"#), "{xml}");
    assert!(part(&s, "word/settings.xml").contains(r#"<w:zoom w:percent="100"/><w:defaultTabStop w:val="720"/><w:evenAndOddHeaders/></w:settings>"#));
    assert!(r.items.iter().any(|i| i.what == "different_first_page"));
    assert!(r
        .items
        .iter()
        .any(|i| i.what == "different_odd_and_even_pages"));
    assert!(r
        .warnings
        .iter()
        .any(|w| w.contains("setting of the whole document")));
    let sections = read(&s, "sections");
    assert_eq!(
        sections["sections"][0]["headers"],
        json!({"default": "header1", "first": "header2"})
    );
    assert_eq!(
        sections["sections"][0]["footers"],
        json!({"even": "footer1"})
    );
    // without a settings part the switch still has somewhere to go
    let mut s = report().session();
    commit(
        &mut s,
        json!({"op": "set_footer", "text": "Even", "type": "even"}),
    );
    assert!(part(&s, "word/settings.xml").contains("<w:evenAndOddHeaders/>"));
    verify_passes(&s);
}

#[test]
fn a_header_for_one_section_leaves_the_others_showing_what_they_showed() {
    let mut s = session(two_sections_main(&two_sections()));
    assert_eq!(
        read(&s, "sections")["sections"][0]["headers"],
        json!({"default": "header1"})
    );
    // section 2 showed section 1's header; a header for section 1 alone must not change that
    commit(
        &mut s,
        json!({"op": "set_header", "text": "Only one", "section": 1}),
    );
    verify_passes(&s);
    let sections = read(&s, "sections");
    assert_eq!(
        sections["sections"][0]["headers"],
        json!({"default": "header2"})
    );
    assert_eq!(
        sections["sections"][1]["headers"],
        json!({"default": "header1"})
    );
    assert_eq!(texts(&s, "header1"), ["First header"]);
    // for the whole document: one header, named once, the old parts removed
    commit(&mut s, json!({"op": "set_header", "text": "Everywhere"}));
    let sections = read(&s, "sections");
    assert_eq!(
        sections["sections"][0]["headers"],
        json!({"default": "header3"})
    );
    assert!(
        sections["sections"][1].get("headers").is_none(),
        "{sections}"
    );
    assert!(!has_part(&s, "word/header1.xml") && !has_part(&s, "word/header2.xml"));
    verify_passes(&s);
    // a footer for section 2 only: section 1 has none and keeps none
    commit(
        &mut s,
        json!({"op": "set_footer", "text": "Two", "section": 2}),
    );
    let sections = read(&s, "sections");
    assert!(
        sections["sections"][0].get("footers").is_none(),
        "{sections}"
    );
    assert_eq!(
        sections["sections"][1]["footers"],
        json!({"default": "footer1"})
    );
    let r = refused(
        &mut s,
        json!({"op": "set_footer", "text": "x", "section": 3}),
    );
    assert!(r.why.contains("1 to 2"), "{}", r.why);
    let r = refused(
        &mut s,
        json!({"op": "set_footer", "text": "x", "type": "odd"}),
    );
    assert!(r.why.contains("default (every page)"), "{}", r.why);
    let r = refused(
        &mut s,
        json!({"op": "set_footer", "text": "x", "blocks": ["y"]}),
    );
    assert!(r.why.contains("give \"blocks\", or"), "{}", r.why);
    let r = refused(&mut s, json!({"op": "set_footer"}));
    assert!(r.why.contains("needs \"text\""), "{}", r.why);
}

#[test]
fn a_letterhead_is_taken_from_another_document() {
    let mut s = open(PACKET);
    let source = corpus(LETTERHEAD).display().to_string();
    let r = commit(
        &mut s,
        json!({"op": "copy_headers_footers", "source": source}),
    );
    verify_passes(&s);
    let xml = main(&s);
    // the section names the three headers and three footers of the source and tells the first page apart
    for ty in ["default", "first", "even"] {
        assert_eq!(
            count(&xml, &format!(r#"<w:headerReference w:type="{ty}""#)),
            1,
            "{xml}"
        );
        assert_eq!(
            count(&xml, &format!(r#"<w:footerReference w:type="{ty}""#)),
            1,
            "{xml}"
        );
    }
    assert!(xml.contains("<w:titlePg/>"));
    assert!(part(&s, "word/settings.xml").contains("<w:evenAndOddHeaders/>"));
    // the old header is gone; the new ones carry their picture, link, field and style
    assert!(!s
        .engine()
        .find("OLD DESTINATION HEADER", &json!({}))
        .unwrap()["count"]
        .as_u64()
        .is_some_and(|n| n > 0));
    let sections = read(&s, "sections");
    let headers = &sections["sections"][0]["headers"];
    let default = headers["default"].as_str().unwrap();
    assert_eq!(
        texts(&s, default),
        ["NORTHSTAR LEGAL | CONFIDENTIAL Legal office"]
    );
    let header = part(&s, &format!("word/{default}.xml"));
    assert!(
        header.contains(r#"<w:pStyle w:val="LegalRunningHeader"/>"#)
            && header.contains(r#"<a:blip r:embed="rId1"/>"#)
    );
    let rels = part(&s, &format!("word/_rels/{default}.xml.rels"));
    assert!(
        rels.contains(r#"Target="media/image1.jpeg""#)
            && rels.contains(r#"Target="https://example.org/legal" TargetMode="External""#),
        "{rels}"
    );
    let src = open(LETTERHEAD);
    assert_eq!(
        s.engine().package().part("word/media/image1.jpeg").unwrap(),
        src.engine()
            .package()
            .part("word/media/image1.jpeg")
            .unwrap()
    );
    assert!(part(&s, "word/styles.xml").contains(r#"w:styleId="LegalRunningHeader""#));
    let footer = sections["sections"][0]["footers"]["default"]
        .as_str()
        .unwrap();
    assert!(part(&s, &format!("word/{footer}.xml")).contains(r#"<w:fldSimple w:instr=" PAGE ">"#));
    assert!(!has_part(&s, "word/header1.xml"));
    // the body, the page setup and everything else stay as they were
    assert!(xml.contains(r#"<w:pgMar w:top="1440" w:right="1800" w:bottom="1440" w:left="1800""#));
    assert_eq!(texts(&s, "body"), ["Renewal packet", "DESTINATION OPENING"]);
    assert_eq!(items(&r, "header").len(), 3);
    assert_eq!(
        items(&r, "header")[0].before,
        Some(json!("OLD DESTINATION HEADER"))
    );
    assert!(r.items.iter().any(|i| i.what == "style"
        && i.after
            .as_ref()
            .unwrap()
            .as_str()
            .unwrap()
            .contains("Legal Running Header")));
    // the same letterhead again: nothing is imported twice
    commit(
        &mut s,
        json!({"op": "copy_headers_footers", "source": source}),
    );
    verify_passes(&s);
    let names = s.engine().package().part_names();
    assert_eq!(
        names
            .iter()
            .filter(|n| n.starts_with("word/header"))
            .count(),
        3,
        "{names:?}"
    );
    assert_eq!(
        names
            .iter()
            .filter(|n| n.starts_with("word/media/"))
            .count(),
        1,
        "{names:?}"
    );
    assert_eq!(
        count(&part(&s, "word/styles.xml"), "Legal Running Header"),
        1
    );
}

#[test]
fn a_letterhead_for_one_section_and_a_source_without_one() {
    let dir = tempfile::tempdir().unwrap();
    let mut s = session(two_sections_main(&two_sections()));
    let source = corpus(LETTERHEAD).display().to_string();
    commit(
        &mut s,
        json!({"op": "copy_headers_footers", "source": source, "to": 2}),
    );
    verify_passes(&s);
    let sections = read(&s, "sections");
    // section 1 keeps its header, and shows it on even pages too now that the document tells them apart
    assert_eq!(
        sections["sections"][0]["headers"],
        json!({"default": "header1", "even": "header1"})
    );
    assert!(
        sections["sections"][0].get("footers").is_none(),
        "{sections}"
    );
    let two = &sections["sections"][1];
    assert_eq!(two["headers"].as_object().unwrap().len(), 3, "{sections}");
    assert_eq!(two["footers"].as_object().unwrap().len(), 3, "{sections}");
    assert_eq!(texts(&s, "header1"), ["First header"]);
    // refusals
    let plain = saved(&dir, "plain.docx", &doc(&p("No headers here.")));
    let r = refused(
        &mut s,
        json!({"op": "copy_headers_footers", "source": plain}),
    );
    assert_eq!(kind(&r), "target_not_found");
    assert!(r.why.contains("has no header and no footer"), "{}", r.why);
    let r = refused(
        &mut s,
        json!({"op": "copy_headers_footers", "source": source, "section": 4}),
    );
    assert!(
        r.why.contains("section number of the source, 1 to 1"),
        "{}",
        r.why
    );
    let r = refused(
        &mut s,
        json!({"op": "copy_headers_footers", "source": dir.path().join("missing.docx").display().to_string()}),
    );
    assert_eq!(kind(&r), "io_error");
}

// ---------------------------------------------------------------- insert_from

fn source() -> Doc {
    doc(&format!(
        "{}{}{}{}{}{}{}",
        heading(1, "Intro"),
        p("Opening words."),
        heading(1, "Supplier appendix"),
        r#"<w:p><w:pPr><w:pStyle w:val="BodyText"/><w:numPr><w:ilvl w:val="0"/><w:numId w:val="3"/></w:numPr></w:pPr><w:r><w:t>Provide monthly reports.</w:t></w:r></w:p>"#,
        r#"<w:p><w:r><w:t xml:space="preserve">See </w:t></w:r><w:hyperlink r:id="rIdL"><w:r><w:t>the portal</w:t></w:r></w:hyperlink><w:r><w:t xml:space="preserve"> for </w:t></w:r><w:bookmarkStart w:id="4" w:name="Term"/><w:r><w:t>managed support</w:t></w:r><w:bookmarkEnd w:id="4"/><w:r><w:footnoteReference w:id="2"/></w:r></w:p>"#,
        r#"<w:p><w:commentRangeStart w:id="7"/><w:r><w:t>Reviewed text</w:t></w:r><w:commentRangeEnd w:id="7"/><w:r><w:commentReference w:id="7"/></w:r><w:r><w:fldChar w:fldCharType="begin"/></w:r><w:r><w:instrText xml:space="preserve"> REF Te</w:instrText></w:r><w:r><w:instrText xml:space="preserve">rm \h </w:instrText></w:r><w:r><w:fldChar w:fldCharType="separate"/></w:r><w:r><w:t>managed support</w:t></w:r><w:r><w:fldChar w:fldCharType="end"/></w:r><w:ins w:id="1" w:author="Bob" w:date="2026-01-01T00:00:00Z"><w:r><w:t xml:space="preserve"> added</w:t></w:r></w:ins></w:p>"#,
        heading(1, "End of appendix"),
    ))
    .styles()
    .link("rIdL", "https://example.com/portal")
    .footnotes(r#"<w:footnote w:id="2"><w:p><w:pPr><w:pStyle w:val="BodyText"/></w:pPr><w:r><w:footnoteRef/></w:r><w:r><w:t xml:space="preserve"> Source note.</w:t></w:r></w:p></w:footnote>"#)
    .comments(r#"<w:comment w:id="7" w:author="Cy" w:initials="C"><w:p w14:paraId="0A0B0C0D"><w:r><w:t>Source comment.</w:t></w:r></w:p></w:comment>"#)
    .part(
        "numbering.xml",
        "numbering",
        &format!(r#"{XML}<w:numbering {NS}><w:abstractNum w:abstractNumId="5"><w:nsid w:val="AAAA0001"/><w:multiLevelType w:val="singleLevel"/><w:lvl w:ilvl="0"><w:start w:val="1"/><w:numFmt w:val="upperRoman"/><w:pStyle w:val="BodyText"/><w:lvlText w:val="%1)"/><w:lvlJc w:val="left"/></w:lvl></w:abstractNum><w:num w:numId="3"><w:abstractNumId w:val="5"/></w:num></w:numbering>"#),
    )
}

fn target() -> Doc {
    doc(&format!(
        "{}{}{}",
        p("Target opening."),
        r#"<w:p><w:bookmarkStart w:id="4" w:name="term"/><w:r><w:t>Schedule follows</w:t></w:r><w:bookmarkEnd w:id="4"/><w:ins w:id="1" w:author="Ann"><w:r><w:t>!</w:t></w:r></w:ins></w:p>"#,
        p("Target closing."),
    ))
}

#[test]
fn a_range_is_copied_with_what_it_depends_on_into_a_document_that_has_none_of_it() {
    let dir = tempfile::tempdir().unwrap();
    let src = saved(&dir, "source.docx", &source());
    let mut s = target().session();
    let r = commit(
        &mut s,
        json!({"op": "insert_from", "source": src, "range": {"section": "Supplier appendix"}, "after": {"text": "Schedule follows"}}),
    );
    verify_passes(&s);
    assert_eq!(
        texts(&s, "body"),
        [
            "Target opening.",
            "Schedule follows!",
            "Supplier appendix",
            "Provide monthly reports.",
            "See the portal for managed support",
            "Reviewed textmanaged support added",
            "Target closing.",
        ]
    );
    let xml = main(&s);
    // styles the target lacked came along, with the style they are based on
    let styles = part(&s, "word/styles.xml");
    for id in ["Heading1", "BodyText", "Normal"] {
        assert!(
            styles.contains(&format!(r#"w:styleId="{id}""#)),
            "{id}: {styles}"
        );
    }
    // the list is a new list on a copy of its definition, still linked to the style that came with it
    assert!(xml.contains(r#"<w:pStyle w:val="BodyText"/><w:numPr><w:ilvl w:val="0"/><w:numId w:val="1"/></w:numPr>"#), "{xml}");
    let numbering = part(&s, "word/numbering.xml");
    assert!(
        numbering.contains(r#"<w:abstractNum w:abstractNumId="0"><w:nsid w:val="AAAA0001"/>"#)
            && numbering.contains(r#"<w:numFmt w:val="upperRoman"/><w:pStyle w:val="BodyText"/>"#),
        "{numbering}"
    );
    assert!(numbering.contains(r#"<w:num w:numId="1"><w:abstractNumId w:val="0"/></w:num>"#));
    // the link has a relationship here
    let rels = part(&s, "word/_rels/document.xml.rels");
    assert!(
        rels.contains(r#"Target="https://example.com/portal" TargetMode="External""#),
        "{rels}"
    );
    // the bookmark name was taken (names do not tell case apart): renamed, and the REF field follows
    assert!(xml.contains(r#"<w:bookmarkStart w:id="5" w:name="Term_1"/><w:r><w:t>managed support</w:t></w:r><w:bookmarkEnd w:id="5"/>"#), "{xml}");
    assert!(xml.contains(r#"<w:instrText xml:space="preserve"> REF Term_1 \h </w:instrText></w:r><w:r><w:fldChar w:fldCharType="separate"/>"#), "{xml}");
    // note and comment under new ids, in parts that did not exist
    assert!(
        xml.contains(r#"<w:footnoteReference w:id="1"/>"#)
            && xml.contains(r#"<w:commentReference w:id="0"/>"#),
        "{xml}"
    );
    let notes = part(&s, "word/footnotes.xml");
    assert!(
        notes.contains(r#"<w:footnote w:id="1"><w:p><w:pPr><w:pStyle w:val="BodyText"/></w:pPr>"#)
            && notes.contains(" Source note."),
        "{notes}"
    );
    let comments = part(&s, "word/comments.xml");
    assert!(comments.contains(r#"<w:comment w:id="0" w:author="Cy" w:initials="C"><w:p><w:r><w:t>Source comment.</w:t></w:r></w:p></w:comment>"#), "{comments}");
    // the pending insertion of the source is carried under an id of its own
    assert!(xml.contains(r#"<w:ins w:id="2" w:author="Bob" w:date="2026-01-01T00:00:00Z"><w:r><w:t xml:space="preserve"> added</w:t></w:r></w:ins>"#), "{xml}");
    assert!(xml.contains(r#"<w:ins w:id="1" w:author="Ann">"#));
    assert!(
        r.warnings
            .iter()
            .any(|w| w.contains("1 pending tracked change(s) (by Bob)")),
        "{:?}",
        r.warnings
    );
    assert!(
        r.warnings
            .iter()
            .any(|w| w.contains("1 comment(s) came along")),
        "{:?}",
        r.warnings
    );
    let copied = items(&r, "copied_from")[0].after.clone().unwrap();
    assert_eq!(copied["blocks"], 4);
    assert_eq!(
        copied["range"],
        "the section 'Supplier appendix' of the source"
    );
    assert_eq!(items(&r, "paragraph")[0].location, "body/p3");
    assert!(r.items.iter().any(|i| i.what == "bookmark"
        && i.after
            .as_ref()
            .unwrap()
            .as_str()
            .unwrap()
            .contains("Term copied as Term_1")));
    // the source file is untouched
    assert_eq!(std::fs::read(&src).unwrap(), source().bytes());
}

#[test]
fn a_range_is_named_by_address_by_two_anchors_or_as_the_whole_body() {
    let dir = tempfile::tempdir().unwrap();
    let src = saved(
        &dir,
        "source.docx",
        &doc(&format!(
            "{}{}{}{}{}",
            p("One"),
            p("Two"),
            r#"<w:tbl><w:tblPr><w:tblW w:w="0" w:type="auto"/></w:tblPr><w:tblGrid><w:gridCol w:w="4000"/></w:tblGrid><w:tr><w:tc><w:tcPr><w:tcW w:w="4000" w:type="dxa"/></w:tcPr><w:p><w:r><w:t>In the table</w:t></w:r></w:p></w:tc></w:tr></w:tbl>"#,
            r#"<w:p><w:pPr><w:sectPr><w:pgSz w:w="15840" w:h="12240" w:orient="landscape"/></w:sectPr></w:pPr><w:r><w:t>Three</w:t></w:r></w:p>"#,
            p("Four"),
        )),
    );
    let fresh = || doc(&format!("{}{}", p("Top"), p("Bottom"))).session();
    let run = |range: Value, place: (&str, Value)| {
        let mut s = fresh();
        let mut op = json!({"op": "insert_from", "source": src});
        if !range.is_null() {
            op["range"] = range;
        }
        op[place.0] = place.1;
        let r = commit(&mut s, op);
        verify_passes(&s);
        (texts(&s, "body"), r, main(&s))
    };
    let (t, _, _) = run(json!("p2"), ("before", json!("p1")));
    assert_eq!(t, ["Two", "Top", "Bottom"]);
    let (t, _, _) = run(json!("p1-p2"), ("at", json!("start")));
    assert_eq!(t, ["One", "Two", "Top", "Bottom"]);
    // a table alone; at the end of the body it is followed by a paragraph
    let (t, r, xml) = run(json!("t1"), ("at", json!("end")));
    assert_eq!(t, ["Top", "Bottom", "In the table", ""]);
    assert!(xml.contains("</w:tbl><w:p/><w:sectPr>"));
    assert_eq!(items(&r, "table")[0].location, "body/p3");
    // what a cell holds
    let (t, _, _) = run(json!("t1/r1/c1"), ("after", json!("p1")));
    assert_eq!(t, ["Top", "In the table", "Bottom"]);
    // two anchors: the ends are left out, or copied too
    let (t, _, _) = run(
        json!({"from": {"text": "One"}, "to": {"text": "Three"}, "inclusive": false}),
        ("after", json!("p1")),
    );
    assert_eq!(t, ["Top", "Two", "In the table", "Bottom"]);
    let (t, _, _) = run(
        json!({"from": "p2", "to": "p2", "inclusive": true}),
        ("after", json!("p2")),
    );
    assert_eq!(t, ["Top", "Bottom", "Two"]);
    // an end inside a table: fine when the range takes the whole table, refused when it would cut it
    let wide = saved(
        &dir,
        "wide.docx",
        &doc(&format!(
            "{}{}{}",
            p("Before"),
            r#"<w:tbl><w:tblPr><w:tblW w:w="0" w:type="auto"/></w:tblPr><w:tblGrid><w:gridCol w:w="4000"/><w:gridCol w:w="4000"/></w:tblGrid><w:tr><w:tc><w:p><w:r><w:t>Left</w:t></w:r></w:p></w:tc><w:tc><w:p><w:r><w:t>Right</w:t></w:r></w:p></w:tc></w:tr></w:tbl>"#,
            p("After"),
        )),
    );
    let mut s = fresh();
    commit(
        &mut s,
        json!({"op": "insert_from", "source": wide, "range": "p1-p3", "at": "end"}),
    );
    assert_eq!(
        texts(&s, "body"),
        ["Top", "Bottom", "Before", "Left", "Right", ""]
    );
    let r = refused(
        &mut s,
        json!({"op": "insert_from", "source": wide, "range": "p1-p2", "at": "end"}),
    );
    assert!(r.why.contains("ends part-way through a table"), "{}", r.why);
    let r = refused(
        &mut s,
        json!({"op": "insert_from", "source": wide, "range": {"from": {"text": "Right"}, "to": {"text": "After"}, "inclusive": true}, "at": "end"}),
    );
    assert!(
        r.why.contains("starts part-way through a table"),
        "{}",
        r.why
    );
    // the whole body, on a new page; the section break of the source stays behind and is reported
    let mut s = fresh();
    let r = commit(
        &mut s,
        json!({"op": "insert_from", "source": src, "at": "end", "break": "page"}),
    );
    assert_eq!(
        texts(&s, "body"),
        [
            "Top",
            "Bottom",
            "\n",
            "One",
            "Two",
            "In the table",
            "Three",
            "Four"
        ]
    );
    let xml = main(&s);
    assert!(xml.contains(r#"<w:p><w:r><w:br w:type="page"/></w:r></w:p><w:p><w:r><w:t xml:space="preserve">One</w:t>"#), "{xml}");
    assert!(!xml.contains("landscape"));
    assert!(
        r.warnings
            .iter()
            .any(|w| w.contains("1 section break(s) of the source were not carried")),
        "{:?}",
        r.warnings
    );
    assert_eq!(items(&r, "page_break")[0].location, "body/p3");
    verify_passes(&s);
}

#[test]
fn a_range_that_cannot_be_copied_is_refused_with_what_to_do() {
    let dir = tempfile::tempdir().unwrap();
    let src = saved(
        &dir,
        "source.docx",
        &doc(&format!(
            "{}{}{}{}{}",
            p("Alpha"),
            r#"<w:p><w:r><w:fldChar w:fldCharType="begin"/></w:r><w:r><w:instrText> TOC </w:instrText></w:r><w:r><w:fldChar w:fldCharType="separate"/></w:r><w:r><w:t>Entry one</w:t></w:r></w:p>"#,
            r#"<w:p><w:r><w:t>Entry two</w:t></w:r><w:r><w:fldChar w:fldCharType="end"/></w:r></w:p>"#,
            p("Alpha"),
            r#"<w:tbl><w:tblPr><w:tblW w:w="0" w:type="auto"/></w:tblPr><w:tblGrid><w:gridCol w:w="4000"/><w:gridCol w:w="4000"/></w:tblGrid><w:tr><w:tc><w:p><w:r><w:t>Left</w:t></w:r></w:p></w:tc><w:tc><w:p><w:r><w:t>Right</w:t></w:r></w:p></w:tc></w:tr></w:tbl>"#,
        ))
        .footnotes("")
        .header(1, &p("Source header")),
    );
    let mut s = doc(&p("Top")).header(1, &p("Header")).session();
    let base = json!({"op": "insert_from", "source": src, "at": "end"});
    let with = |range: Value| {
        let mut op = base.clone();
        op["range"] = range;
        op
    };
    // an anchor of the source that matches twice: the candidates are whole ops
    let r = refused(
        &mut s,
        with(json!({"from": {"text": "Alpha"}, "to": {"text": "Right"}, "inclusive": true})),
    );
    assert_eq!(kind(&r), "ambiguous_target");
    assert!(r.why.starts_with("in the source document:"), "{}", r.why);
    assert_eq!(r.location.as_deref(), Some("ops[0]: range.from"));
    assert_eq!(r.options[0].ops[0]["op"], "insert_from");
    assert_eq!(r.options[0].ops[0]["range"]["to"], json!({"text": "Right"}));
    let fixed = r.options[1].ops[0].clone();
    // say whether the ends are part of the range
    let r = refused(&mut s, with(json!({"from": "p1", "to": "p4"})));
    assert!(
        r.why.contains("\"inclusive\": true copies them too"),
        "{}",
        r.why
    );
    assert_eq!(r.options.len(), 2);
    assert_eq!(r.options[0].ops[0]["range"]["inclusive"], false);
    // half a field
    let r = refused(&mut s, with(json!("p2")));
    assert_eq!(kind(&r), "unsupported_structure");
    assert!(r.why.contains("cuts through a field"), "{}", r.why);
    // two cells of one table
    let r = refused(
        &mut s,
        with(json!({"from": {"text": "Left"}, "to": {"text": "Right"}, "inclusive": true})),
    );
    assert!(r.why.contains("different cells of one table"), "{}", r.why);
    for (range, why) in [
        (json!("t1/r1"), "names a table row"),
        (json!("p9"), "there is no p9"),
        (json!("somewhere"), "is not an address"),
        (
            json!({"section": "Nope"}),
            "the source has no heading 'Nope'",
        ),
        (json!({"from": "p1"}), "needs \"from\" and \"to\""),
        (
            json!({"from": "p4", "to": "p1", "inclusive": true}),
            "\"to\" comes before \"from\"",
        ),
        (
            json!({"from": "p1", "to": "p2", "inclusive": false}),
            "there is nothing between",
        ),
        (json!(7), "cannot be 7"),
    ] {
        let r = refused(&mut s, with(range.clone()));
        assert!(r.why.contains(why), "{range}: {}", r.why);
    }
    let r = refused(
        &mut s,
        json!({"op": "insert_from", "source": src, "at": "end", "styles": "mine"}),
    );
    assert!(
        r.why.contains("\"target\"") && r.why.contains("\"source\""),
        "{}",
        r.why
    );
    let r = refused(
        &mut s,
        json!({"op": "insert_from", "source": src, "at": "end", "break": "column"}),
    );
    assert!(r.why.contains("\"page\""), "{}", r.why);
    let r = refused(
        &mut s,
        json!({"op": "insert_from", "source": 3, "at": "end"}),
    );
    assert!(r.why.contains("path of a .docx file"), "{}", r.why);
    // the fix the first refusal offered runs as it is
    commit(&mut s, fixed);
    verify_passes(&s);
    // a header of the source can be copied into a header here
    commit(
        &mut s,
        json!({"op": "insert_from", "source": src, "range": "header1", "at": "header1/end"}),
    );
    assert_eq!(texts(&s, "header1"), ["Header", "Source header"]);
    verify_passes(&s);
}

#[test]
fn a_reference_to_a_bookmark_outside_the_copy_is_reported() {
    let dir = tempfile::tempdir().unwrap();
    let field = |instr: &str| {
        format!(
            r#"<w:p><w:r><w:fldChar w:fldCharType="begin"/></w:r><w:r><w:instrText xml:space="preserve"> {instr} </w:instrText></w:r><w:r><w:fldChar w:fldCharType="separate"/></w:r><w:r><w:t>result</w:t></w:r><w:r><w:fldChar w:fldCharType="end"/></w:r></w:p>"#
        )
    };
    let src = saved(
        &dir,
        "source.docx",
        &doc(&format!(
            "{}{}{}{}{}",
            r#"<w:p><w:bookmarkStart w:id="1" w:name="Defined"/><w:r><w:t>The term</w:t></w:r><w:bookmarkEnd w:id="1"/></w:p>"#,
            field("REF Defined \\h"),
            field("PAGEREF Elsewhere"),
            r#"<w:p><w:hyperlink w:anchor="Kept"><w:r><w:t>jump</w:t></w:r></w:hyperlink><w:fldSimple w:instr=" REF Defined "><w:r><w:t>x</w:t></w:r></w:fldSimple></w:p>"#,
            field("QUOTE \"Defined\""),
        )),
    );
    let target = doc(&format!(
        "{}{}",
        r#"<w:p><w:bookmarkStart w:id="3" w:name="Kept"/><w:r><w:t>Here</w:t></w:r><w:bookmarkEnd w:id="3"/></w:p>"#,
        r#"<w:p><w:bookmarkStart w:id="4" w:name="DEFINED"/><w:r><w:t>Other</w:t></w:r><w:bookmarkEnd w:id="4"/></w:p>"#,
    ));
    // without the paragraph that holds the bookmark: the references say where they point now
    let mut s = target.session();
    let r = commit(
        &mut s,
        json!({"op": "insert_from", "source": src, "range": "p2-p5", "at": "end"}),
    );
    verify_passes(&s);
    assert!(
        r.warnings
            .iter()
            .any(|w| w.contains("do not exist in this document (Elsewhere)")),
        "{:?}",
        r.warnings
    );
    assert!(
        r.warnings.iter().any(|w| w
            .contains("now point at this document's own bookmark of that name")
            && w.contains("Defined")
            && w.contains("Kept")),
        "{:?}",
        r.warnings
    );
    assert!(main(&s).contains(" REF Defined \\h "));
    // with it: the bookmark is renamed (the name is taken), and every reference to it follows; a QUOTE field is text
    let mut s = target.session();
    let r = commit(
        &mut s,
        json!({"op": "insert_from", "source": src, "at": "end"}),
    );
    verify_passes(&s);
    let xml = main(&s);
    assert!(
        xml.contains(r#"w:name="Defined_1""#)
            && xml.contains(" REF Defined_1 \\h ")
            && xml.contains(r#"<w:fldSimple w:instr=" REF Defined_1 ">"#),
        "{xml}"
    );
    assert!(xml.contains(r#" QUOTE "Defined" "#), "{xml}");
    assert!(
        r.warnings.iter().all(|w| !w.contains("(Defined")),
        "{:?}",
        r.warnings
    );
}

#[test]
fn a_style_both_documents_define_differently_is_a_choice() {
    let dir = tempfile::tempdir().unwrap();
    let styled = |colour: &str, text: &str| {
        doc(&format!(
            r#"<w:p><w:pPr><w:pStyle w:val="Shared"/></w:pPr><w:r><w:t>{text}</w:t></w:r></w:p><w:p><w:pPr><w:pStyle w:val="Same"/></w:pPr><w:r><w:t>{text} same</w:t></w:r></w:p>"#
        ))
        .part(
            "styles.xml",
            "styles",
            &format!(r#"{XML}<w:styles {NS}><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style><w:style w:type="paragraph" w:styleId="Parent"><w:name w:val="Parent"/><w:rPr><w:color w:val="{colour}"/></w:rPr></w:style><w:style w:type="paragraph" w:styleId="Shared"><w:name w:val="Shared"/><w:basedOn w:val="Parent"/><w:rPr><w:b/></w:rPr></w:style><w:style w:type="paragraph" w:rsid="00AA11BB" w:styleId="Same"><w:name w:val="Same"/><w:basedOn w:val="Normal"/><w:rPr><w:i/></w:rPr></w:style></w:styles>"#),
        )
    };
    let src = saved(&dir, "source.docx", &styled("0000FF", "Source"));
    // by default this document's definition wins, and the receipt says the look may differ
    let mut s = styled("FF0000", "Target").session();
    let r = commit(
        &mut s,
        json!({"op": "insert_from", "source": src, "at": "end"}),
    );
    assert_eq!(changed_parts(&s), ["modified word/document.xml"]);
    assert!(
        r.warnings
            .iter()
            .any(|w| w.contains("1 style(s) are defined differently")
                && w.contains("(Shared)")
                && w.contains("\"styles\": \"source\"")),
        "{:?}",
        r.warnings
    );
    assert_eq!(count(&main(&s), r#"<w:pStyle w:val="Shared"/>"#), 2);
    // "source": the source's definition comes along under a new name, with the parent that makes the difference
    let mut s = styled("FF0000", "Target").session();
    let r = commit(
        &mut s,
        json!({"op": "insert_from", "source": src, "at": "end", "styles": "source"}),
    );
    verify_passes(&s);
    let xml = main(&s);
    assert!(
        xml.contains(r#"<w:pStyle w:val="SharedImported"/></w:pPr><w:r><w:t>Source</w:t>"#),
        "{xml}"
    );
    assert!(
        xml.contains(r#"<w:pStyle w:val="Same"/></w:pPr><w:r><w:t>Source same</w:t>"#),
        "{xml}"
    );
    let styles = part(&s, "word/styles.xml");
    assert!(styles.contains(r#"<w:style w:type="paragraph" w:styleId="SharedImported"><w:name w:val="Shared (imported)"/><w:basedOn w:val="ParentImported"/><w:rPr><w:b/></w:rPr></w:style><w:style w:type="paragraph" w:styleId="ParentImported"><w:name w:val="Parent (imported)"/><w:rPr><w:color w:val="0000FF"/></w:rPr></w:style></w:styles>"#), "{styles}");
    // this document's own definitions are untouched
    assert!(styles.contains(r#"<w:style w:type="paragraph" w:styleId="Parent"><w:name w:val="Parent"/><w:rPr><w:color w:val="FF0000"/></w:rPr></w:style>"#));
    assert!(
        r.warnings
            .iter()
            .all(|w| !w.contains("defined differently")),
        "{:?}",
        r.warnings
    );
    // a second copy uses what the first one imported
    commit(
        &mut s,
        json!({"op": "insert_from", "source": src, "at": "end", "styles": "source"}),
    );
    assert_eq!(count(&part(&s, "word/styles.xml"), "(imported)"), 2);
    assert_eq!(count(&main(&s), r#"<w:pStyle w:val="SharedImported"/>"#), 2);
    verify_passes(&s);
}

#[test]
fn the_supplier_appendix_goes_into_the_restricted_destination() {
    let mut s = open(DESTINATION);
    let source = corpus(SUPPLIER).display().to_string();
    let op = json!({"op": "insert_from", "source": source,
        "range": {"from": {"text": "Supplier appendix"}, "to": {"text": "End of supplier appendix"}, "inclusive": false},
        "after": {"text": "Supplier schedule follows"}, "styles": "source"});
    // the destination enforces tracked changes
    let r = refused(&mut s, op.clone());
    assert_eq!(kind(&r), "protected_content");
    let mut allowed = op.clone();
    allowed["acknowledge_protection"] = json!(true);
    let r = commit(&mut s, allowed.clone());
    let xml = main(&s);
    let at = xml.find("Supplier schedule follows").unwrap();
    let copy = &xml[at..];
    // styles: the colliding one is imported under a new name, the destination's own is untouched
    assert!(
        copy.contains(
            r#"<w:pStyle w:val="SharedStyleImported"/></w:pPr><w:r><w:t>The supplier will maintain"#
        ),
        "{copy}"
    );
    assert_eq!(count(&xml, r#"<w:pStyle w:val="SharedStyle"/>"#), 1);
    // the list is a new list
    assert!(copy.contains(r#"<w:numPr><w:ilvl w:val="1"/><w:numId w:val="11"/></w:numPr></w:pPr><w:r><w:t>Provide monthly service reports.</w:t>"#));
    // the picture: copied once, tied to a relationship of this document
    assert!(copy.contains(r#"<a:blip r:embed="rId15"/>"#), "{copy}");
    let src = open(SUPPLIER);
    assert_eq!(
        s.engine().package().part("word/media/image1.png").unwrap(),
        src.engine()
            .package()
            .part("word/media/image1.png")
            .unwrap()
    );
    let rels = part(&s, "word/_rels/document.xml.rels");
    assert!(rels.contains(r#"Id="rId16" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/hyperlink" Target="https://example.com/composition" TargetMode="External""#), "{rels}");
    assert!(part(&s, "[Content_Types].xml")
        .contains(r#"<Default Extension="png" ContentType="image/png"/>"#));
    // the bookmark both documents have is renamed in the copy; the REF field (split over two runs) and the internal link follow
    assert!(
        copy.contains(r#"w:name="SharedTerm_1"/><w:r><w:t>managed support</w:t>"#),
        "{copy}"
    );
    assert!(copy.contains(r#"<w:r><w:fldChar w:fldCharType="begin"/></w:r><w:r><w:instrText xml:space="preserve"> REF SharedTerm_1 </w:instrText></w:r><w:r><w:fldChar w:fldCharType="separate"/></w:r>"#), "{copy}");
    assert!(
        copy.contains(r#"<w:hyperlink w:anchor="SharedTerm_1">"#),
        "{copy}"
    );
    assert!(xml.contains(r#"w:name="SharedTerm"/><w:r><w:t>destination shared term</w:t>"#));
    // the content control gets an id of its own
    assert!(
        copy.contains(r#"<w:tag w:val="composition-control"/><w:id w:val="778"/>"#),
        "{copy}"
    );
    // two tables stay two tables, and a paragraph keeps the second apart from the destination's table
    assert!(
        copy.contains("</w:tbl><w:tbl>") && copy.contains("</w:tbl><w:p/><w:tbl>"),
        "{copy}"
    );
    assert!(!xml.contains("bound composition value") && !xml.contains("End of supplier appendix"));
    // the restriction stays, and only what the copy needs changed
    assert!(part(&s, "word/settings.xml")
        .contains(r#"<w:documentProtection w:edit="trackedChanges" w:enforcement="1"/>"#));
    assert_eq!(
        changed_parts(&s),
        [
            "added word/media/image1.png",
            "modified [Content_Types].xml",
            "modified word/_rels/document.xml.rels",
            "modified word/document.xml",
            "modified word/numbering.xml",
            "modified word/styles.xml",
        ]
    );
    assert!(r
        .warnings
        .iter()
        .any(|w| w.contains("Track Changes is switched on")));
    assert_eq!(
        items(&r, "copied_from")[0].after.as_ref().unwrap()["blocks"],
        10
    );
    // a second copy: the picture and the styles are there already, the bookmark gets the next name
    commit(&mut s, allowed);
    let names = s.engine().package().part_names();
    assert_eq!(
        names
            .iter()
            .filter(|n| n.starts_with("word/media/"))
            .count(),
        1
    );
    assert_eq!(
        count(&part(&s, "word/styles.xml"), "SharedStyle (imported"),
        1
    );
    assert!(main(&s).contains(r#"w:name="SharedTerm_2""#));
    // recorded as a tracked insertion instead: allowed without the acknowledgement
    let mut s = open(DESTINATION);
    let mut tracked = op.clone();
    tracked["track"] = json!({"author": "Ann", "date": "2026-07-13T09:00:00Z"});
    let r = commit(&mut s, tracked);
    let xml = main(&s);
    assert!(xml.contains(r#"<w:pStyle w:val="SharedStyleImported"/><w:rPr><w:ins w:id="4902" w:author="Ann" w:date="2026-07-13T09:00:00Z"/></w:rPr></w:pPr><w:ins w:id="4903" w:author="Ann" w:date="2026-07-13T09:00:00Z"><w:r><w:t>The supplier will maintain"#), "{}", &xml[xml.find("Supplier schedule follows").unwrap()..]);
    assert!(r
        .warnings
        .iter()
        .all(|w| !w.contains("Track Changes is switched on")));
    assert!(
        items(&r, "revisions")[0].after.as_ref().unwrap()["count"]
            .as_u64()
            .unwrap()
            > 20
    );
}

#[test]
fn a_whole_document_is_appended_on_a_new_page_under_the_letterhead() {
    let mut s = open(PACKET);
    let source = corpus(LETTERHEAD).display().to_string();
    commit(
        &mut s,
        json!([
            {"op": "insert_from", "source": source, "at": "end", "break": "page"},
            {"op": "copy_headers_footers", "source": source}
        ]),
    );
    verify_passes(&s);
    assert_eq!(
        texts(&s, "body"),
        [
            "Renewal packet",
            "DESTINATION OPENING",
            "\n",
            "SOURCE APPEND BODY",
            "The attached schedule forms part of the agreement.",
            "Authorized signatory: Northstar Legal",
            "\n",
            "Supplier delivery schedule: support is available Monday to Friday.",
            "\n",
            "Supplier escalation contacts: the account manager coordinates service reviews.",
        ]
    );
    // one section still: the source's section properties did not come along, its letterhead did
    assert_eq!(count(&main(&s), "<w:sectPr"), 1);
    assert_eq!(count(&main(&s), "Reference w:type="), 6);
}
