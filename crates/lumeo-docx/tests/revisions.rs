//! Review decisions (`accept_revisions`, `reject_revisions`), the revision
//! listing, layered revisions and `compare`, on generated documents and on
//! the MIT eval fixtures.

// the fixtures are XML built from nested pieces
#![allow(clippy::format_in_format_args)]

mod common;

use common::*;
use lumeo_core::{Receipt, Session};
use serde_json::{json, Value};
use std::path::PathBuf;

const A: &str = r#"w:author="Alice" w:date="2026-07-01T09:00:00Z""#;
const B: &str = r#"w:author="Bob" w:date="2026-07-02T09:00:00Z""#;

fn ins(id: u32, who: &str, text: &str) -> String {
    format!(r#"<w:ins w:id="{id}" {who}><w:r><w:t xml:space="preserve">{text}</w:t></w:r></w:ins>"#)
}

fn del(id: u32, who: &str, text: &str) -> String {
    format!(
        r#"<w:del w:id="{id}" {who}><w:r><w:delText xml:space="preserve">{text}</w:delText></w:r></w:del>"#
    )
}

fn run(text: &str) -> String {
    format!(r#"<w:r><w:t xml:space="preserve">{text}</w:t></w:r>"#)
}

fn accept(s: &mut Session, filter: Value) -> Receipt {
    let mut op = filter;
    op["op"] = json!("accept_revisions");
    commit(s, op)
}

fn reject(s: &mut Session, filter: Value) -> Receipt {
    let mut op = filter;
    op["op"] = json!("reject_revisions");
    commit(s, op)
}

fn all() -> Value {
    json!({"all": true})
}

fn pending(s: &Session) -> Vec<String> {
    read(s, "revisions")["revisions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| {
            format!(
                "{}:{}",
                r["id"].as_str().unwrap(),
                r["kind"].as_str().unwrap()
            )
        })
        .collect()
}

fn whats(r: &Receipt) -> Vec<String> {
    r.items.iter().map(|i| i.what.clone()).collect()
}

fn has_no_revision_markup(xml: &str) {
    for tag in [
        "<w:ins",
        "<w:del ",
        "<w:del>",
        "w:delText",
        "w:moveFrom",
        "w:moveTo",
        "PrChange",
        "w:cellIns",
        "w:cellDel",
        "w:cellMerge",
    ] {
        assert!(!xml.contains(tag), "{tag} is left in {xml}");
    }
}

fn corpus(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/corpus/paper-evals")
        .join(name)
}

fn open(name: &str) -> Session {
    session(std::fs::read(corpus(name)).unwrap())
}

// ---------------------------------------------------------------- text revisions

fn two_authors() -> Doc {
    doc(&format!(
        "<w:p>{}{}{}{}</w:p><w:p>{}{}</w:p>{}",
        run("The total was "),
        del(11, B, "forty-two"),
        ins(12, A, "forty-seven"),
        run(" units."),
        run("Second "),
        ins(13, B, "new "),
        p("Third."),
    ))
}

#[test]
fn accepting_and_rejecting_everything_gives_the_two_texts() {
    let d = two_authors();
    let mut s = d.session();
    let current = texts(&s, "body");
    let original = texts(&s, "original:body");
    assert_eq!(current[0], "The total was forty-seven units.");
    assert_eq!(original[0], "The total was forty-two units.");

    let r = accept(&mut s, all());
    assert_eq!(whats(&r), ["revision_accepted"; 3]);
    assert_eq!(r.items[0].after, Some(json!("accepted")));
    let xml = main(&s);
    has_no_revision_markup(&xml);
    assert_eq!(texts(&s, "body"), current);
    // both views read the same once nothing is pending
    assert_eq!(texts(&s, "original:body"), current);
    assert!(pending(&s).is_empty());
    verify_passes(&s);

    let mut s = d.session();
    reject(&mut s, all());
    let xml = main(&s);
    has_no_revision_markup(&xml);
    // deleted text is live text again, with its spacing
    assert!(
        xml.contains(r#"<w:r><w:t xml:space="preserve">forty-two</w:t></w:r>"#),
        "{xml}"
    );
    assert_eq!(texts(&s, "body"), original);
    assert_eq!(texts(&s, "original:body"), original);
    assert_eq!(
        s.engine().find("forty-two", &json!({})).unwrap()["count"],
        1
    );
    verify_passes(&s);
    // nothing but the main document was written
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
fn a_filter_selects_by_author_kind_id_and_place_and_leaves_the_rest_as_it_was() {
    let d = two_authors();
    let bob_del = del(11, B, "forty-two");
    let bob_ins = ins(13, B, "new ");
    let alice = ins(12, A, "forty-seven");

    // author (case and spacing do not matter)
    let mut s = d.session();
    accept(&mut s, json!({"author": " alice "}));
    let xml = main(&s);
    assert!(xml.contains(&bob_del) && xml.contains(&bob_ins), "{xml}");
    assert!(!xml.contains("w:id=\"12\""));
    assert_eq!(pending(&s), ["11:del", "13:ins"]);

    // kind: a group, or the exact kind
    let mut s = d.session();
    reject(&mut s, json!({"kind": "insertion"}));
    assert_eq!(pending(&s), ["11:del"]);
    assert_eq!(texts(&s, "body")[..2], ["The total was  units.", "Second "]);
    let mut s = d.session();
    accept(&mut s, json!({"kind": ["del"]}));
    assert_eq!(pending(&s), ["12:ins", "13:ins"]);

    // ids, as strings or numbers
    let mut s = d.session();
    accept(&mut s, json!({"ids": [11, "13"]}));
    assert_eq!(pending(&s), ["12:ins"]);
    assert!(main(&s).contains(&alice));

    // place: a paragraph, and text found in pending deleted text
    let mut s = d.session();
    reject(&mut s, json!({"in": "p2"}));
    assert_eq!(pending(&s), ["11:del", "12:ins"]);
    let mut s = d.session();
    reject(
        &mut s,
        json!({"in": {"text": "forty-two"}, "author": "Bob"}),
    );
    assert_eq!(pending(&s), ["12:ins", "13:ins"]);
    assert_eq!(
        texts(&s, "body")[0],
        "The total was forty-twoforty-seven units."
    );

    // every part of a filter must hold
    let mut s = d.session();
    accept(&mut s, json!({"author": "Bob", "kind": "insertion"}));
    assert_eq!(pending(&s), ["11:del", "12:ins"]);
}

#[test]
fn a_selection_that_names_nothing_is_refused_with_what_exists() {
    let d = two_authors();
    let mut s = d.session();
    let r = refused(&mut s, json!({"op": "accept_revisions"}));
    assert_eq!(kind(&r), "invalid_op");
    assert_eq!(
        r.options[0].ops[0],
        json!({"op": "accept_revisions", "all": true})
    );
    let r = refused(
        &mut s,
        json!({"op": "accept_revisions", "all": true, "author": "Bob"}),
    );
    assert_eq!(kind(&r), "invalid_op");
    let r = refused(&mut s, json!({"op": "reject_revisions", "author": "Carol"}));
    assert_eq!(kind(&r), "target_not_found");
    assert!(
        r.why.contains("Alice (1)") && r.why.contains("Bob (2)"),
        "{}",
        r.why
    );
    assert_eq!(
        r.options[0].ops[0],
        json!({"op": "reject_revisions", "author": "Alice"})
    );
    let r = refused(
        &mut s,
        json!({"op": "accept_revisions", "ids": ["12", "99"]}),
    );
    assert_eq!(kind(&r), "target_not_found");
    assert!(r.why.contains("id 99"), "{}", r.why);
    let r = refused(&mut s, json!({"op": "accept_revisions", "kind": "typo"}));
    assert_eq!(kind(&r), "invalid_op");
    assert!(
        r.why.contains("insertion, deletion, move or formatting"),
        "{}",
        r.why
    );
    let r = refused(
        &mut s,
        json!({"op": "accept_revisions", "author": "Alice", "kind": "deletion"}),
    );
    assert_eq!(kind(&r), "target_not_found");
    assert!(r.why.contains("3 pending"), "{}", r.why);
    let r = refused(&mut s, json!({"op": "accept_revisions", "in": "p3"}));
    assert_eq!(kind(&r), "target_not_found");
    let r = refused(
        &mut s,
        json!({"op": "accept_revisions", "in": "No such heading"}),
    );
    assert_eq!(kind(&r), "target_not_found");

    let mut clean = doc(&p("Nothing pending.")).session();
    let r = refused(&mut clean, json!({"op": "accept_revisions", "all": true}));
    assert_eq!(kind(&r), "target_not_found");
    assert!(r.why.contains("no pending revisions"), "{}", r.why);
}

#[test]
fn a_change_inside_another_authors_insertion_follows_the_insertion() {
    let nested = format!(
        r#"<w:p>{}<w:ins w:id="1" {A}>{}{}</w:ins></w:p>"#,
        run("Base: "),
        run("kept "),
        del(2, B, "dropped"),
    );
    let d = doc(&nested);
    let listed = read(&d.session(), "revisions");
    assert_eq!(listed["revisions"][1]["inside"], "1");
    assert_eq!(
        listed["revisions"][0]["depends"],
        json!({"revisions": ["2"], "removed_when": "rejected"})
    );

    // accept the insertion: Bob's deletion is still pending, now in plain text
    let mut s = d.session();
    accept(&mut s, json!({"author": "Alice"}));
    assert!(main(&s).contains(&format!("{}{}</w:p>", run("kept "), del(2, B, "dropped"))));
    // reject the insertion: Bob's deletion of text that never was goes with it
    let mut s = d.session();
    let r = reject(&mut s, json!({"ids": ["1"]}));
    assert_eq!(whats(&r), ["revision_rejected", "revision_removed"]);
    assert_eq!(
        r.items[1].before,
        Some(json!({"id": "2", "kind": "del", "author": "Bob"}))
    );
    assert_eq!(main(&s).matches("<w:p>").count(), 1);
    assert!(main(&s).contains(&format!("<w:p>{}</w:p>", run("Base: "))));
    // reject Bob's deletion: the text is Alice's pending insertion again
    let mut s = d.session();
    reject(&mut s, json!({"author": "Bob"}));
    assert!(main(&s).contains(&format!(
        r#"<w:ins w:id="1" {A}>{}{}</w:ins>"#,
        run("kept "),
        run("dropped")
    )));
    // accept Bob's deletion of everything Alice inserted: her empty insertion goes too
    let only = format!(
        r#"<w:p>{}<w:ins w:id="1" {A}>{}</w:ins></w:p>"#,
        run("Base: "),
        del(2, B, "x")
    );
    let mut s = doc(&only).session();
    let r = accept(&mut s, json!({"author": "Bob"}));
    assert_eq!(whats(&r), ["revision_accepted", "revision_removed"]);
    has_no_revision_markup(&main(&s));
}

// ---------------------------------------------------------------- paragraph marks

fn mark(kind: &str, id: u32, who: &str) -> String {
    format!(r#"<w:rPr><w:{kind} w:id="{id}" {who}/></w:rPr>"#)
}

#[test]
fn a_paragraph_whose_mark_goes_joins_the_next_one() {
    let body = format!(
        "{}{}{}{}{}",
        // a deleted mark: the two halves are one sentence again when accepted
        format!(
            r#"<w:p><w:pPr><w:jc w:val="center"/>{}</w:pPr>{}</w:p>"#,
            mark("del", 1, B),
            run("This sentence continues ")
        ),
        format!(
            r#"<w:p><w:pPr><w:jc w:val="right"/></w:pPr>{}</w:p>"#,
            run("onto the following line.")
        ),
        // an inserted mark: a tracked split
        format!(
            r#"<w:p><w:pPr>{}</w:pPr>{}</w:p>"#,
            mark("ins", 2, A),
            run("A tracked split divides ")
        ),
        p("this once-single sentence."),
        // a whole inserted paragraph at the end of the body
        format!(
            r#"<w:p><w:pPr>{}</w:pPr>{}</w:p>"#,
            mark("ins", 3, A),
            ins(4, A, "Appended.")
        ),
    );
    let d = doc(&body);
    let s = d.session();
    assert_eq!(
        pending(&s),
        [
            "1:paragraph_mark_del",
            "2:paragraph_mark_ins",
            "3:paragraph_mark_ins",
            "4:ins"
        ]
    );

    let mut s = d.session();
    let r = accept(&mut s, all());
    assert_eq!(
        texts(&s, "body"),
        [
            "This sentence continues onto the following line.",
            "A tracked split divides ",
            "this once-single sentence.",
            "Appended."
        ]
    );
    let xml = main(&s);
    // the joined paragraph has the properties of the mark that survived
    assert!(
        xml.contains(&format!(
            r#"<w:p><w:pPr><w:jc w:val="right"/></w:pPr>{}{}</w:p>"#,
            run("This sentence continues "),
            run("onto the following line.")
        )),
        "{xml}"
    );
    // an accepted inserted mark leaves no empty property containers behind
    assert!(
        xml.contains(&format!("<w:p>{}</w:p>", run("A tracked split divides "))),
        "{xml}"
    );
    has_no_revision_markup(&xml);
    assert!(whats(&r).contains(&"paragraph_ids".to_string()));
    let shifted = r.items.iter().find(|i| i.what == "paragraph_ids").unwrap();
    assert_eq!(shifted.before, Some(json!("5 paragraphs")));
    verify_passes(&s);

    let mut s = d.session();
    reject(&mut s, all());
    assert_eq!(
        texts(&s, "body"),
        [
            "This sentence continues ",
            "onto the following line.",
            "A tracked split divides this once-single sentence."
        ]
    );
    has_no_revision_markup(&main(&s));
    verify_passes(&s);
}

#[test]
fn a_paragraph_mark_with_nothing_to_join_stays_and_says_so() {
    // the only paragraph of a cell, and a paragraph before a table
    let body = format!(
        "{}{}{}",
        format!(
            r#"<w:p><w:pPr>{}</w:pPr>{}</w:p>"#,
            mark("del", 1, A),
            run("Kept text before a table")
        ),
        format!(
            r#"<w:tbl><w:tr><w:tc><w:p><w:pPr>{}</w:pPr>{}</w:p></w:tc></w:tr></w:tbl>"#,
            mark("ins", 2, A),
            ins(3, A, "cell")
        ),
        p("End."),
    );
    let d = doc(&body);
    let mut s = d.session();
    let r = accept(&mut s, json!({"ids": ["1"]}));
    assert!(
        r.warnings
            .iter()
            .any(|w| w.contains("1 paragraph mark(s) could not be removed")),
        "{:?}",
        r.warnings
    );
    assert_eq!(texts(&s, "body")[0], "Kept text before a table");
    let mut s = d.session();
    reject(&mut s, json!({"ids": ["2", "3"]}));
    // the cell keeps its (now empty) paragraph
    assert!(
        main(&s).contains("<w:tc><w:p></w:p></w:tc>") || main(&s).contains("<w:tc><w:p/></w:tc>"),
        "{}",
        main(&s)
    );
    has_no_revision_markup(&main(&s).replace(&mark("del", 1, A), ""));
    verify_passes(&s);
}

#[test]
fn a_section_break_goes_with_its_paragraph_mark() {
    let body = format!(
        "{}{}",
        format!(
            r#"<w:p><w:pPr>{}<w:sectPr><w:pgSz w:w="15840" w:h="12240"/></w:sectPr></w:pPr>{}</w:p>"#,
            mark("ins", 1, A),
            ins(2, A, "Landscape part.")
        ),
        p("After."),
    );
    let mut s = doc(&body).session();
    let r = reject(&mut s, all());
    assert_eq!(texts(&s, "body"), ["After."]);
    assert!(
        whats(&r).contains(&"section_break_removed".to_string()),
        "{:?}",
        whats(&r)
    );
    assert_eq!(main(&s).matches("<w:sectPr").count(), 1);
}

// ---------------------------------------------------------------- moves

fn moved() -> Doc {
    doc(&format!(
        "{}{}{}",
        format!(
            r#"<w:p><w:moveFromRangeStart w:id="61" {A} w:name="move1"/><w:moveFrom w:id="62" {A}>{}</w:moveFrom><w:moveFromRangeEnd w:id="61"/></w:p>"#,
            run("The clause that moved.")
        ),
        p("Between."),
        format!(
            r#"<w:p><w:moveToRangeStart w:id="63" {A} w:name="move1"/><w:moveTo w:id="64" {A}>{}</w:moveTo><w:moveToRangeEnd w:id="63"/></w:p>"#,
            run("The clause that moved.")
        ),
    ))
}

#[test]
fn both_ends_of_a_move_are_decided_together() {
    let d = moved();
    let listed = read(&d.session(), "revisions");
    assert_eq!(listed["total"], 2);
    assert_eq!(listed["revisions"][0]["move"], "move1");
    assert_eq!(listed["revisions"][1]["kind"], "moveTo");

    // naming one end by id decides the whole move, markers included
    let mut s = d.session();
    let r = accept(&mut s, json!({"ids": ["64"]}));
    assert_eq!(whats(&r), ["revision_accepted"; 2]);
    assert_eq!(
        texts(&s, "body"),
        ["", "Between.", "The clause that moved."]
    );
    has_no_revision_markup(&main(&s));
    assert!(!main(&s).contains("Range"), "{}", main(&s));

    let mut s = d.session();
    reject(&mut s, json!({"kind": "move"}));
    assert_eq!(
        texts(&s, "body"),
        ["The clause that moved.", "Between.", ""]
    );
    assert!(
        !main(&s).contains("Range") && !main(&s).contains("w:move"),
        "{}",
        main(&s)
    );
    verify_passes(&s);

    // a move is not an insertion or a deletion for the kind filter
    let mut s = d.session();
    let r = refused(
        &mut s,
        json!({"op": "accept_revisions", "kind": "insertion"}),
    );
    assert_eq!(kind(&r), "target_not_found");
}

// ---------------------------------------------------------------- property changes

#[test]
fn rejecting_a_formatting_change_puts_the_old_properties_back() {
    let body = format!(
        "{}{}{}{}",
        // run formatting: was italic 14pt, now bold
        format!(
            r#"<w:p><w:r><w:rPr><w:b/><w:rPrChange w:id="91" {B}><w:rPr><w:i/><w:sz w:val="28"/></w:rPr></w:rPrChange></w:rPr><w:t>Delivery follows.</w:t></w:r></w:p>"#
        ),
        // paragraph formatting: was right-aligned, now centred; a section break and a mark revision stay
        format!(
            r#"<w:p><w:pPr><w:jc w:val="center"/><w:rPr><w:ins w:id="5" {A}/></w:rPr><w:sectPr><w:pgSz w:w="1" w:h="2"/></w:sectPr><w:pPrChange w:id="92" {B}><w:pPr><w:jc w:val="right"/></w:pPr></w:pPrChange></w:pPr>{}</w:p>"#,
            run("Centred.")
        ),
        // the paragraph mark's own formatting: was plain
        format!(
            r#"<w:p><w:pPr><w:rPr><w:b/><w:rPrChange w:id="93" {B}><w:rPr/></w:rPrChange></w:rPr></w:pPr>{}</w:p>"#,
            run("Mark.")
        ),
        // a table: properties, grid, row, cell and an exception row (the old cell spanned the old two-column grid)
        format!(
            r#"<w:tbl><w:tblPr><w:tblW w:w="9360" w:type="dxa"/><w:tblPrChange w:id="94" {B}><w:tblPr><w:tblW w:w="9000" w:type="dxa"/></w:tblPr></w:tblPrChange></w:tblPr><w:tblGrid><w:gridCol w:w="9360"/><w:tblGridChange w:id="95"><w:tblGrid><w:gridCol w:w="4500"/><w:gridCol w:w="4500"/></w:tblGrid></w:tblGridChange></w:tblGrid><w:tr><w:tblPrEx><w:jc w:val="center"/><w:tblPrExChange w:id="96" {B}><w:tblPrEx/></w:tblPrExChange></w:tblPrEx><w:trPr><w:cantSplit/><w:trPrChange w:id="97" {B}><w:trPr><w:tblHeader/></w:trPr></w:trPrChange></w:trPr><w:tc><w:tcPr><w:tcW w:w="9360" w:type="dxa"/><w:shd w:val="clear" w:fill="FFFF00"/><w:tcPrChange w:id="98" {B}><w:tcPr><w:tcW w:w="9000" w:type="dxa"/><w:gridSpan w:val="2"/></w:tcPr></w:tcPrChange></w:tcPr>{}</w:tc></w:tr></w:tbl>"#,
            p("Cell")
        ),
    );
    let d = doc(&format!("{body}{}", p("End.")));
    let listed = read(&d.session(), "revisions");
    let first = &listed["revisions"][0];
    assert_eq!(
        (
            first["kind"].as_str(),
            first["was"].as_str(),
            first["now"].as_str()
        ),
        (Some("rPrChange"), Some("i, sz=28"), Some("b"))
    );

    let mut s = d.session();
    accept(&mut s, json!({"kind": "formatting"}));
    let xml = main(&s);
    assert!(!xml.contains("Change"), "{xml}");
    assert!(xml.contains(r#"<w:r><w:rPr><w:b/></w:rPr><w:t>Delivery follows.</w:t></w:r>"#));
    assert!(xml.contains(r#"<w:tblPr><w:tblW w:w="9360" w:type="dxa"/></w:tblPr><w:tblGrid><w:gridCol w:w="9360"/></w:tblGrid>"#), "{xml}");
    assert_eq!(pending(&s), ["5:paragraph_mark_ins"]);
    verify_passes(&s);

    let mut s = d.session();
    reject(&mut s, json!({"author": "Bob"}));
    reject(&mut s, json!({"ids": ["95"]}));
    let xml = main(&s);
    assert!(!xml.contains("Change"), "{xml}");
    assert!(
        xml.contains(
            r#"<w:r><w:rPr><w:i/><w:sz w:val="28"/></w:rPr><w:t>Delivery follows.</w:t></w:r>"#
        ),
        "{xml}"
    );
    // the old paragraph properties, then what is not part of them, in schema order
    assert!(xml.contains(&format!(r#"<w:pPr><w:jc w:val="right"/><w:rPr><w:ins w:id="5" {A}/></w:rPr><w:sectPr><w:pgSz w:w="1" w:h="2"/></w:sectPr></w:pPr>"#)), "{xml}");
    // a mark that was plain has no properties left at all
    assert!(
        xml.contains(&format!("<w:p>{}</w:p>", run("Mark."))),
        "{xml}"
    );
    assert!(xml.contains(r#"<w:tblPr><w:tblW w:w="9000" w:type="dxa"/></w:tblPr><w:tblGrid><w:gridCol w:w="4500"/><w:gridCol w:w="4500"/></w:tblGrid><w:tr><w:trPr><w:tblHeader/></w:trPr><w:tc><w:tcPr><w:tcW w:w="9000" w:type="dxa"/><w:gridSpan w:val="2"/></w:tcPr>"#), "{xml}");
    assert_eq!(read(&s, "p1")["paragraphs"][0]["format"], "italic");
    verify_passes(&s);
}

#[test]
fn a_tracked_section_change_keeps_the_header_references() {
    let d = doc(&p("Text.")).header(1, &p("Head"));
    let xml = d.main_xml().replace(
        r#"<w:pgSz w:w="12240" w:h="15840"/></w:sectPr>"#,
        &format!(r#"<w:pgSz w:w="15840" w:h="12240" w:orient="landscape"/><w:sectPrChange w:id="7" {A}><w:sectPr><w:pgSz w:w="12240" w:h="15840"/></w:sectPr></w:sectPrChange></w:sectPr>"#),
    );
    let bytes = repack(&d, &xml);
    let mut s = session(bytes);
    assert_eq!(pending(&s), ["7:sectPrChange"]);
    // a place that is a whole story covers what no paragraph holds
    let r = refused(&mut s, json!({"op": "reject_revisions", "in": "p1"}));
    assert_eq!(kind(&r), "target_not_found");
    reject(&mut s, json!({"in": "body"}));
    let after = main(&s);
    assert!(after.contains(r#"<w:sectPr><w:headerReference w:type="default" r:id="rIdP1"/><w:pgSz w:w="12240" w:h="15840"/></w:sectPr>"#), "{after}");
    verify_passes(&s);
}

/// The package of `d` with another main document.
fn repack(d: &Doc, main_xml: &str) -> Vec<u8> {
    let mut pkg = lumeo_core::Package::open_bytes(d.bytes()).unwrap();
    pkg.set_part("word/document.xml", main_xml.as_bytes().to_vec())
        .unwrap();
    pkg.to_bytes().unwrap()
}

// ---------------------------------------------------------------- tables

fn cell(inner: &str) -> String {
    format!("<w:tc><w:tcPr><w:tcW w:w=\"100\" w:type=\"dxa\"/></w:tcPr>{inner}</w:tc>")
}

fn rows_table() -> Doc {
    let inserted = format!(
        r#"<w:tr><w:trPr><w:ins w:id="70" {A}/></w:trPr>{}{}</w:tr>"#,
        cell(&format!(
            r#"<w:p><w:pPr>{}</w:pPr>{}</w:p>"#,
            mark("ins", 71, A),
            ins(72, A, "Filing fee")
        )),
        cell(&format!(
            r#"<w:p><w:pPr>{}</w:pPr>{}</w:p>"#,
            mark("ins", 73, A),
            ins(74, A, "$100")
        )),
    );
    let deleted = format!(
        r#"<w:tr><w:trPr><w:cantSplit/><w:del w:id="75" {B}/></w:trPr>{}{}</w:tr>"#,
        cell(&format!(
            r#"<w:p><w:pPr>{}</w:pPr>{}</w:p>"#,
            mark("del", 76, B),
            del(77, B, "Old charge")
        )),
        cell(&format!(
            r#"<w:p><w:pPr>{}</w:pPr>{}</w:p>"#,
            mark("del", 78, B),
            del(79, B, "$50")
        )),
    );
    doc(&format!(
        "<w:tbl><w:tblPr/><w:tr>{}{}</w:tr>{inserted}{deleted}</w:tbl>{}",
        cell(&p("Item")),
        cell(&p("Amount")),
        p("After the table."),
    ))
}

#[test]
fn inserted_and_deleted_rows_stay_or_go_whole() {
    let d = rows_table();
    let listed = read(&d.session(), "revisions");
    assert_eq!(listed["revisions"][0]["kind"], "row_ins");
    assert_eq!(listed["revisions"][0]["text"], "Filing fee | $100");
    assert_eq!(listed["revisions"][0]["at"], "body/p3 (table row)");

    let mut s = d.session();
    accept(&mut s, all());
    let xml = main(&s);
    has_no_revision_markup(&xml);
    assert_eq!(xml.matches("<w:tr>").count(), 2, "{xml}");
    assert!(!xml.contains("Old charge"));
    // an emptied w:trPr is gone, one that still says something stays
    assert!(!xml.contains("<w:trPr"), "{xml}");
    verify_passes(&s);

    let mut s = d.session();
    reject(&mut s, all());
    let xml = main(&s);
    has_no_revision_markup(&xml);
    assert!(
        !xml.contains("Filing fee") && xml.contains("<w:trPr><w:cantSplit/></w:trPr>"),
        "{xml}"
    );
    assert!(xml.contains(r#"<w:t xml:space="preserve">Old charge</w:t>"#));
    verify_passes(&s);

    // one author's rows only; the place filter reaches a row through its paragraphs
    let mut s = d.session();
    reject(&mut s, json!({"author": "Alice"}));
    assert_eq!(pending(&s).len(), 5);
    let mut s = d.session();
    accept(&mut s, json!({"in": "t1/r3"}));
    assert_eq!(pending(&s).len(), 5);
    assert!(!main(&s).contains("Old charge"));
}

#[test]
fn a_table_whose_rows_all_go_is_removed() {
    let body = format!(
        "{}<w:tbl><w:tblPr/><w:tr><w:trPr><w:ins w:id=\"1\" {A}/></w:trPr>{}</w:tr></w:tbl>{}",
        p("Before."),
        cell(&format!("<w:p>{}</w:p>", ins(2, A, "only row"))),
        p("After."),
    );
    let mut s = doc(&body).session();
    reject(&mut s, json!({"ids": ["1"]}));
    let xml = main(&s);
    assert!(!xml.contains("<w:tbl>"), "{xml}");
    assert_eq!(texts(&s, "body"), ["Before.", "After."]);
    verify_passes(&s);
}

#[test]
fn tracked_cells_and_vertical_merges() {
    let body = format!(
        "<w:tbl><w:tblPr/><w:tr>{}<w:tc><w:tcPr><w:tcW w:w=\"1\" w:type=\"dxa\"/><w:cellIns w:id=\"1\" {A}/></w:tcPr>{}</w:tc><w:tc><w:tcPr><w:cellDel w:id=\"2\" {A}/></w:tcPr>{}</w:tc></w:tr><w:tr><w:tc><w:tcPr><w:tcW w:w=\"1\" w:type=\"dxa\"/><w:cellMerge w:id=\"3\" {A} w:vMerge=\"cont\" w:vMergeOrig=\"rest\"/></w:tcPr>{}</w:tc></w:tr></w:tbl>{}",
        cell(&p("stays")),
        p("new cell"),
        p("old cell"),
        p("merged"),
        p("End."),
    );
    let d = doc(&body);
    assert_eq!(
        pending(&d.session()),
        ["1:cellIns", "2:cellDel", "3:cellMerge"]
    );
    let mut s = d.session();
    accept(&mut s, all());
    let xml = main(&s);
    assert!(
        xml.contains("new cell") && !xml.contains("old cell"),
        "{xml}"
    );
    assert!(
        xml.contains(r#"<w:tcPr><w:tcW w:w="1" w:type="dxa"/><w:vMerge/></w:tcPr>"#),
        "{xml}"
    );
    has_no_revision_markup(&xml);
    let mut s = d.session();
    reject(&mut s, all());
    let xml = main(&s);
    assert!(
        !xml.contains("new cell") && xml.contains("old cell"),
        "{xml}"
    );
    assert!(xml.contains(r#"<w:vMerge w:val="restart"/>"#), "{xml}");
    has_no_revision_markup(&xml);
}

// ---------------------------------------------------------------- numbering and what cannot be resolved

#[test]
fn numbering_changes_and_revisions_the_file_cannot_undo() {
    let body = format!(
        "{}{}{}",
        format!(
            r#"<w:p><w:pPr><w:numPr><w:ilvl w:val="0"/><w:numId w:val="3"/><w:ins w:id="1" {A}/></w:numPr></w:pPr>{}</w:p>"#,
            run("Newly numbered")
        ),
        format!(
            r#"<w:p><w:pPr><w:numPr><w:ilvl w:val="0"/><w:numId w:val="3"/><w:numberingChange w:id="2" {A} w:original="%1:1:0:."/></w:numPr></w:pPr>{}</w:p>"#,
            run("Renumbered")
        ),
        format!(
            r#"<w:p><w:pPr><w:numPr><w:ilvl w:val="1"/><w:numId w:val="3"/></w:numPr><w:pPrChange w:id="3" {A}><w:pPr><w:numPr><w:ilvl w:val="0"/><w:numId w:val="3"/></w:numPr></w:pPr></w:pPrChange></w:pPr>{}</w:p>"#,
            run("Demoted")
        ),
    );
    let d = doc(&body);
    assert_eq!(
        pending(&d.session()),
        ["1:numbering_ins", "2:numberingChange", "3:pPrChange"]
    );

    let mut s = d.session();
    accept(&mut s, all());
    let xml = main(&s);
    assert_eq!(xml.matches(r#"<w:numId w:val="3"/>"#).count(), 3);
    assert!(!xml.contains("w:author"), "{xml}");

    // the old number of a w:numberingChange is only a text: it cannot be put back
    let mut s = d.session();
    let r = refused(&mut s, json!({"op": "reject_revisions", "all": true}));
    assert_eq!(kind(&r), "unsupported_structure");
    assert!(
        r.why.contains("id 2 (numberingChange, Alice, body/p2)"),
        "{}",
        r.why
    );
    assert!(r.why.contains("1 of the 3 selected"), "{}", r.why);
    // the offered fix leaves it pending and decides the rest
    assert_eq!(
        r.options[0].ops[0],
        json!({"op": "reject_revisions", "ids": ["1", "3"]})
    );
    commit(&mut s, r.options[0].ops[0].clone());
    let xml = main(&s);
    assert!(
        xml.contains(&format!("<w:p>{}</w:p>", run("Newly numbered"))),
        "{xml}"
    );
    assert!(xml.contains(r#"<w:pPr><w:numPr><w:ilvl w:val="0"/><w:numId w:val="3"/></w:numPr></w:pPr><w:r><w:t xml:space="preserve">Demoted"#), "{xml}");
    assert_eq!(pending(&s), ["2:numberingChange"]);
}

#[test]
fn a_revision_inside_an_equation_is_refused_by_kind_and_nothing_changes() {
    let body = format!(
        r#"<w:p>{}<m:oMath><m:r><m:rPr><w:ins w:id="8" {A}/></m:rPr><m:t>x</m:t></m:r></m:oMath>{}</w:p>"#,
        run("Formula "),
        ins(9, A, "tail"),
    );
    let d = doc(&body);
    let mut s = d.session();
    let before = main(&s);
    let r = refused(&mut s, json!({"op": "accept_revisions", "all": true}));
    assert_eq!(kind(&r), "unsupported_structure");
    assert!(r.why.contains("id 8 (ins in equation"), "{}", r.why);
    assert_eq!(main(&s), before);
    commit(&mut s, r.options[0].ops[0].clone());
    assert_eq!(pending(&s), ["8:ins in equation"]);
}

// ---------------------------------------------------------------- what depends on removed content

fn with_dependents() -> Doc {
    let comment = |id: u32, para: &str, text: &str| {
        format!(
            r#"<w:comment w:id="{id}" w:author="C"><w:p w14:paraId="{para}"><w:r><w:t>{text}</w:t></w:r></w:p></w:comment>"#
        )
    };
    let cref = |id: u32| format!(r#"<w:r><w:commentReference w:id="{id}"/></w:r>"#);
    let body = format!(
        "{}{}{}{}",
        // Morgan's insertion carries a footnote, a comment with a reply, and a bookmark
        format!(
            r#"<w:p><w:commentRangeStart w:id="0"/><w:ins w:id="40" {A}><w:bookmarkStart w:id="5" w:name="Whole"/><w:r><w:t>Surcharge applies</w:t></w:r><w:bookmarkEnd w:id="5"/><w:bookmarkStart w:id="6" w:name="Half"/><w:r><w:footnoteReference w:id="2"/></w:r>{}{}</w:ins><w:commentRangeEnd w:id="0"/><w:bookmarkEnd w:id="6"/></w:p>"#,
            cref(0),
            cref(1),
        ),
        // a kept comment and a kept footnote
        format!(
            r#"<w:p><w:commentRangeStart w:id="2"/>{}<w:commentRangeEnd w:id="2"/>{}<w:r><w:footnoteReference w:id="1"/></w:r></w:p>"#,
            run("Liability cap"),
            cref(2)
        ),
        // a footnote referenced from live text and from a deletion: it stays
        format!(
            r#"<w:p>{}<w:r><w:footnoteReference w:id="3"/></w:r><w:del w:id="41" {B}><w:r><w:delText>gone</w:delText></w:r><w:r><w:footnoteReference w:id="3"/></w:r></w:del></w:p>"#,
            run("Shared note")
        ),
        p("End."),
    );
    let note = |id: u32, text: &str| {
        format!(
            r#"<w:footnote w:id="{id}"><w:p><w:r><w:footnoteRef/></w:r><w:r><w:t>{text}</w:t></w:r></w:p></w:footnote>"#
        )
    };
    doc(&body)
        .footnotes(&format!("{}{}{}", note(1, "kept note"), note(2, "surcharge note"), note(3, "shared")))
        .comments(&format!(
            "{}{}{}",
            comment(0, "0A", "why a surcharge?"),
            comment(1, "0B", "agreed"),
            comment(2, "0C", "legal")
        ))
        .part("commentsExtended.xml", "commentsExtended", &format!(r#"{XML}<w15:commentsEx xmlns:w15="http://schemas.microsoft.com/office/word/2012/wordml"><w15:commentEx w15:paraId="0A" w15:done="0"/><w15:commentEx w15:paraId="0B" w15:paraIdParent="0A" w15:done="0"/><w15:commentEx w15:paraId="0C" w15:done="0"/></w15:commentsEx>"#))
        .part("commentsIds.xml", "commentsIds", &format!(r#"{XML}<w16cid:commentsIds xmlns:w16cid="http://schemas.microsoft.com/office/word/2016/wordml/cid"><w16cid:commentId w16cid:paraId="0A" w16cid:durableId="D1"/><w16cid:commentId w16cid:paraId="0B" w16cid:durableId="D2"/><w16cid:commentId w16cid:paraId="0C" w16cid:durableId="D3"/></w16cid:commentsIds>"#))
        .part("commentsExtensible.xml", "commentsExtensible", &format!(r#"{XML}<w16cex:commentsExtensible xmlns:w16cex="http://schemas.microsoft.com/office/word/2018/wordml/cex"><w16cex:commentExtensible w16cex:durableId="D1"/><w16cex:commentExtensible w16cex:durableId="D2"/><w16cex:commentExtensible w16cex:durableId="D3"/></w16cex:commentsExtensible>"#))
}

#[test]
fn comments_and_notes_leave_with_the_content_that_anchored_them() {
    let d = with_dependents();
    let listed = read(&d.session(), "revisions");
    assert_eq!(
        listed["revisions"][0]["depends"],
        json!({"comments": ["0", "1"], "footnotes": ["2"], "removed_when": "rejected"})
    );
    assert_eq!(
        listed["revisions"][1]["depends"]["removed_when"],
        "accepted"
    );

    let mut s = d.session();
    let r = reject(&mut s, json!({"ids": ["40"]}));
    assert_eq!(
        whats(&r),
        [
            "revision_rejected",
            "bookmark_removed",
            "footnote_removed",
            "comment_removed",
            "comment_removed"
        ]
    );
    assert_eq!(r.items[2].location, "footnote:2");
    assert_eq!(
        r.items[3].before,
        Some(json!({"author": "C", "text": "why a surcharge?"}))
    );
    let xml = main(&s);
    // the paragraph stays (its mark was not inserted), empty but for the
    // bookmark end whose start was moved out of the removed text
    assert!(
        xml.contains(
            r#"<w:p><w:bookmarkStart w:id="6" w:name="Half"/><w:bookmarkEnd w:id="6"/></w:p>"#
        ),
        "{xml}"
    );
    assert!(
        !xml.contains("Whole") && !xml.contains(r#"w:id="0""#),
        "{xml}"
    );
    let notes = part(&s, "word/footnotes.xml");
    assert!(
        notes.contains("kept note")
            && notes.contains("shared")
            && !notes.contains("surcharge note")
    );
    let comments = part(&s, "word/comments.xml");
    assert!(
        comments.contains("legal")
            && !comments.contains("surcharge")
            && !comments.contains("agreed")
    );
    assert_eq!(
        part(&s, "word/commentsExtended.xml")
            .matches("<w15:commentEx ")
            .count(),
        1
    );
    assert_eq!(
        part(&s, "word/commentsIds.xml")
            .matches("<w16cid:commentId ")
            .count(),
        1
    );
    assert!(part(&s, "word/commentsExtensible.xml").contains("D3"));
    assert!(!part(&s, "word/commentsExtensible.xml").contains("D1"));
    assert!(
        r.warnings.iter().any(|w| w.contains("bookmark 'Whole'")),
        "{:?}",
        r.warnings
    );
    verify_passes(&s);

    // a note that is still referenced elsewhere stays
    let r = accept(&mut s, json!({"ids": ["41"]}));
    assert_eq!(whats(&r), ["revision_accepted"]);
    assert!(part(&s, "word/footnotes.xml").contains("shared"));
    verify_passes(&s);

    // accepting the insertion keeps everything
    let mut s = d.session();
    let r = accept(&mut s, json!({"ids": ["40"]}));
    assert_eq!(whats(&r), ["revision_accepted"]);
    assert!(part(&s, "word/comments.xml").contains("why a surcharge?"));
    verify_passes(&s);
}

#[test]
fn a_reply_goes_with_its_comment_even_when_its_own_mark_is_elsewhere() {
    let d = with_dependents();
    // the reply's reference stands in live text; only the parent's is in the insertion
    let xml = d.main_xml().replace(
        r#"<w:r><w:commentReference w:id="1"/></w:r></w:ins>"#,
        r#"</w:ins><w:r><w:commentReference w:id="1"/></w:r>"#,
    );
    let mut s = session(repack(&d, &xml));
    let r = reject(&mut s, json!({"ids": ["40"]}));
    // comment 1 is still referenced, so it is not removed for its own sake,
    // but it answers comment 0, which is
    assert_eq!(
        whats(&r).iter().filter(|w| *w == "comment_removed").count(),
        2,
        "{:?}",
        whats(&r)
    );
    assert!(!main(&s).contains("commentReference w:id=\"1\""));
    verify_passes(&s);
}

// ---------------------------------------------------------------- verify

#[test]
fn repeated_revision_ids_in_a_file_as_it_arrived_are_a_warning() {
    // Word opens such a file; the same id on a paragraph mark and on its text is common
    let body = format!(
        r#"<w:p><w:pPr>{}</w:pPr>{}</w:p>{}"#,
        mark("del", 41, A),
        del(41, A, "Obsolete clause."),
        p("Next."),
    );
    let d = doc(&body);
    let mut s = d.session();
    let report = serde_json::to_value(s.verify().unwrap()).unwrap();
    assert_eq!(report["passed"], true, "{report}");
    let check = report["checks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["name"] == "docx.revision_ids")
        .unwrap();
    assert_eq!(check["status"], "warn");
    assert_eq!(check["locations"], json!(["revision id 41"]));
    // an edit elsewhere moves nothing from warning to failure
    commit(
        &mut s,
        json!({"op": "insert_paragraph", "before": "p1", "text": "Preamble."}),
    );
    let report = serde_json::to_value(s.verify().unwrap()).unwrap();
    assert_eq!(report["passed"], true, "{report}");
    // the ids the engine writes are above every id in the document
    commit(
        &mut s,
        json!({"op": "replace_text", "target": {"text": "Next"}, "with": "Then", "track": {"author": "Z"}}),
    );
    assert_eq!(pending(&s)[2..], ["42:del", "43:ins"]);
    // one id names both elements
    accept(&mut s, json!({"ids": ["41"]}));
    assert_eq!(texts(&s, "body"), ["Preamble.", "Then."]);
    assert_eq!(pending(&s), ["42:del", "43:ins"]);
    verify_passes(&s);
}

// ---------------------------------------------------------------- a revision of one's own insertion

#[test]
fn a_tracked_edit_of_ones_own_insertion_is_layered_only_on_request() {
    let body = format!(
        r#"{}<w:p>{}<w:ins w:id="501" {A}>{}</w:ins></w:p>"#,
        heading(1, "Pending amendments"),
        run("Renewal: "),
        run("the renewal price is provisional"),
    );
    let d = doc(&body).styles();
    let op = json!({"op": "replace_text", "target": {"text": "provisional"}, "with": "final",
        "track": {"author": "Alice", "date": "2026-07-13T09:00:00Z"}});
    let mut s = d.session();
    // the default follows Word: its own pending insertion is edited in place
    let r = refused(&mut s, op.clone());
    assert_eq!(kind(&r), "unsupported_structure");
    assert_eq!(r.options.len(), 2);
    assert!(r.options[0].ops[0].get("track").is_none());
    assert_eq!(r.options[1].ops[0]["track"]["separate_revision"], true);
    assert!(r.why.contains("separate_revision"), "{}", r.why);

    let before = main(&s);
    let rec = commit(&mut s, r.options[1].ops[0].clone());
    assert_eq!(rec.items[0].what, "tracked_text");
    let xml = main(&s);
    let at = r#"w:author="Alice" w:date="2026-07-13T09:00:00Z""#;
    assert!(xml.contains(&format!(
        r#"<w:ins w:id="501" {A}>{}<w:del w:id="502" {at}><w:r><w:delText xml:space="preserve">provisional</w:delText></w:r></w:del><w:ins w:id="503" {at}><w:r><w:t>final</w:t></w:r></w:ins></w:ins>"#,
        run("the renewal price is "),
    )), "{xml}");
    assert_eq!(read(&s, "revisions")["revisions"][1]["inside"], "501");
    verify_passes(&s);
    // rejecting the correction restores the first insertion, element for element
    let mut back = Session::new(s.engine().box_clone(), None);
    reject(&mut back, json!({"ids": ["502", "503"]}));
    assert_eq!(
        main(&back).replace(
            &format!("{}{}", run("the renewal price is "), run("provisional")),
            &run("the renewal price is provisional")
        ),
        before
    );
    // accepting it leaves the corrected text pending under the first insertion
    accept(&mut s, json!({"ids": ["502", "503"]}));
    assert_eq!(pending(&s), ["501:ins"]);
    assert_eq!(texts(&s, "body")[1], "Renewal: the renewal price is final");

    // the same switch for a tracked paragraph deletion
    let mut s = d.session();
    let del_op = json!({"op": "delete_paragraph", "target": "p2", "track": {"author": "Alice"}});
    let r = refused(&mut s, del_op.clone());
    assert!(r.why.contains("separate_revision"), "{}", r.why);
    let mut layered = del_op;
    layered["track"]["separate_revision"] = json!(true);
    commit(&mut s, layered);
    verify_passes(&s);
    assert_eq!(texts(&s, "body")[1], "");
    assert_eq!(texts(&s, "original:body")[1], "Renewal: ");
}

// ---------------------------------------------------------------- compare

/// Write the original to a file and apply `compare` to the revised document.
fn redline(original: &Doc, revised: &Doc) -> (Session, Receipt, tempfile::TempDir) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("original.docx");
    std::fs::write(&path, original.bytes()).unwrap();
    let mut s = revised.session();
    let r = commit(&mut s, compare_op(&path));
    (s, r, dir)
}

fn compare_op(path: &std::path::Path) -> Value {
    json!({"op": "compare", "original": path.display().to_string(),
        "track": {"author": "Review Lead", "date": "2026-07-13T09:00:00Z"}})
}

/// The redline resolved both ways.
fn both_ways(s: &Session) -> (Session, Session) {
    let mut acc = Session::new(s.engine().box_clone(), None);
    accept(&mut acc, all());
    let mut rej = Session::new(s.engine().box_clone(), None);
    reject(&mut rej, all());
    (acc, rej)
}

/// A main document with adjacent runs of the same formatting joined, so two
/// documents that differ only in how the text is cut into runs compare equal.
fn joined(xml: &str) -> String {
    let mut s = xml
        .replace(r#" xml:space="preserve""#, "")
        .replace("<w:rPr></w:rPr>", "")
        .replace("<w:pPr></w:pPr>", "")
        .replace("<w:p></w:p>", "<w:p/>");
    for rpr in ["", "<w:rPr><w:b/></w:rPr>", "<w:rPr><w:i/></w:rPr>"] {
        let cut = format!("</w:t></w:r><w:r>{rpr}<w:t>");
        let open = format!("<w:r>{rpr}<w:t>");
        let mut from = 0;
        while let Some(i) = s[from..].find(&cut).map(|i| i + from) {
            let start = s[..i].rfind("<w:r>").unwrap_or(0);
            if s[start..].starts_with(&open) {
                s.replace_range(i..i + cut.len(), "");
                from = start;
            } else {
                from = i + cut.len();
            }
        }
    }
    s
}

fn agreement(
    level: &str,
    days: &str,
    extra: &str,
    rows: &[(&str, &str)],
    tail: &str,
    last: &str,
) -> Doc {
    let table: String = rows
        .iter()
        .map(|(a, b)| format!("<w:tr>{}{}</w:tr>", cell(&p(a)), cell(&p(b))))
        .collect();
    doc(&format!(
        "{}{}{}{}{}<w:tbl><w:tblPr/>{table}</w:tbl>{}{last}",
        heading(1, "Commercial terms"),
        format!(r#"<w:p>{}<w:r><w:rPr><w:b/></w:rPr><w:t>{level}</w:t></w:r>{}</w:p>"#, run("The service level is "), run(" for the renewal term.")),
        extra,
        p(&format!("Either party must give {days} days of written notice.")),
        p("Either party must give 30 days of written notice."),
        format!(r#"<w:p><w:r><w:rPr><w:b/></w:rPr><w:t xml:space="preserve">The report </w:t></w:r><w:r><w:rPr><w:i/></w:rPr><w:t>{tail}</w:t></w:r></w:p>"#),
    ))
    .styles()
}

#[test]
fn a_redline_accepts_to_the_revised_and_rejects_to_the_original() {
    let original = agreement(
        "standard",
        "30",
        &p("Paragraph scheduled for deletion."),
        &[
            ("Item", "State"),
            ("Row A", "delete"),
            ("Row B", "retain"),
            ("Support", "$2,000"),
        ],
        "is final.",
        "",
    );
    let revised = agreement(
        "premium",
        "45",
        "",
        &[
            ("Item", "State"),
            ("Row B", "retain"),
            ("Row C", "insert"),
            ("Support", "$2,500"),
        ],
        "is now final.",
        &p("The supplier will provide a quarterly review."),
    );
    let (s, r, _dir) = redline(&original, &revised);
    let xml = main(&s);
    let who = r#"w:author="Review Lead" w:date="2026-07-13T09:00:00Z""#;
    // a changed word: the deletion carries the original's formatting, the unchanged words are untouched
    assert!(xml.contains(&format!(
        r#"{}<w:del w:id="2" {who}><w:r><w:rPr><w:b/></w:rPr><w:delText>standard</w:delText></w:r></w:del><w:ins w:id="1" {who}><w:r><w:rPr><w:b/></w:rPr><w:t>premium</w:t></w:r></w:ins>{}"#,
        run("The service level is "),
        run(" for the renewal term."),
    )), "{xml}");
    // of two identical clauses the changed one is paired with its changed self
    assert!(
        xml.contains(r#"<w:delText>30</w:delText>"#) && xml.contains(">45</w:t>"),
        "{xml}"
    );
    assert!(
        xml.contains(&p("Either party must give 30 days of written notice.")),
        "{xml}"
    );
    // a number is one word
    assert!(
        xml.contains("<w:delText>2,000</w:delText>") && xml.contains(">2,500</w:t>"),
        "{xml}"
    );
    // an insertion inside a run splits it and keeps its formatting
    assert!(
        xml.contains(
            r#"<w:r><w:rPr><w:i/></w:rPr><w:t xml:space="preserve">is </w:t></w:r><w:ins "#
        ),
        "{xml}"
    );
    assert!(xml.contains(r#"<w:r><w:rPr><w:i/></w:rPr><w:t xml:space="preserve">now </w:t></w:r></w:ins><w:r><w:rPr><w:i/></w:rPr><w:t>final.</w:t></w:r>"#), "{xml}");
    let kinds: Vec<String> = pending(&s)
        .iter()
        .map(|k| k.split(':').nth(1).unwrap().to_string())
        .collect();
    for k in [
        "paragraph_mark_del",
        "paragraph_mark_ins",
        "row_del",
        "row_ins",
        "del",
        "ins",
    ] {
        assert!(kinds.contains(&k.to_string()), "{k}: {kinds:?}");
    }
    // ids are unique, the unchanged heading has no marks
    let mut ids: Vec<String> = pending(&s)
        .iter()
        .map(|k| k.split(':').next().unwrap().to_string())
        .collect();
    let n = ids.len();
    ids.sort();
    ids.dedup();
    assert_eq!(ids.len(), n);
    assert!(xml.contains(&heading(1, "Commercial terms")));
    assert_eq!(r.items[0].what, "redline");
    let after = r.items[0].after.as_ref().unwrap();
    assert_eq!(
        (
            after["rows_inserted"].as_u64(),
            after["rows_deleted"].as_u64()
        ),
        (Some(1), Some(1))
    );
    assert_eq!(
        after["paragraphs_deleted"], 3,
        "one paragraph and the two of the deleted row"
    );
    verify_passes(&s);

    // the current text is the revised text (deleted paragraphs read empty until accepted)
    let live: Vec<String> = texts(&s, "body")
        .into_iter()
        .filter(|t| !t.is_empty())
        .collect();
    assert_eq!(live, texts(&revised.session(), "body"));
    let (acc, rej) = both_ways(&s);
    assert_eq!(texts(&acc, "body"), texts(&revised.session(), "body"));
    assert_eq!(texts(&rej, "body"), texts(&original.session(), "body"));
    assert_eq!(joined(&main(&acc)), joined(&revised.main_xml()));
    assert_eq!(joined(&main(&rej)), joined(&original.main_xml()));
}

#[test]
fn formatting_only_differences_become_formatting_changes() {
    let original = doc(&format!(
        r#"<w:p><w:pPr><w:jc w:val="left"/></w:pPr>{}<w:r><w:rPr><w:i/></w:rPr><w:t>important</w:t></w:r>{}</w:p>{}"#,
        run("An "),
        run(" clause."),
        p("Same."),
    ));
    let revised = doc(&format!(
        r#"<w:p><w:pPr><w:jc w:val="center"/></w:pPr>{}{}</w:p>{}"#,
        run("An "),
        r#"<w:r><w:rPr><w:b/></w:rPr><w:t>important clause.</w:t></w:r>"#,
        p("Same."),
    ));
    let (s, r, _dir) = redline(&original, &revised);
    assert_eq!(
        pending(&s)
            .iter()
            .map(|k| k.split(':').nth(1).unwrap().to_string())
            .collect::<Vec<_>>(),
        ["pPrChange", "rPrChange", "rPrChange"]
    );
    assert_eq!(r.items[0].after.as_ref().unwrap()["formatting_changes"], 3);
    let listed = read(&s, "revisions");
    assert_eq!(listed["revisions"][0]["was"], "jc=left");
    assert_eq!(listed["revisions"][1]["was"], "i");
    assert_eq!(listed["revisions"][2]["was"], "none");
    verify_passes(&s);
    let (acc, rej) = both_ways(&s);
    assert_eq!(joined(&main(&acc)), joined(&revised.main_xml()));
    assert_eq!(joined(&main(&rej)), joined(&original.main_xml()));
}

#[test]
fn a_replaced_paragraph_and_changed_cells_are_marked_in_place() {
    let original = doc(&format!(
        "{}{}<w:tbl><w:tblPr/><w:tr>{}{}</w:tr><w:tr>{}{}</w:tr></w:tbl>{}",
        p("Intro."),
        p("Wholly different words stood here."),
        cell(&p("Service")),
        cell(&p("Fee")),
        cell(&p("Training")),
        cell(&p("$800")),
        p("End."),
    ));
    let revised = doc(&format!(
        "{}{}<w:tbl><w:tblPr/><w:tr>{}{}</w:tr><w:tr>{}{}</w:tr></w:tbl>{}",
        p("Intro."),
        p("Nothing alike now."),
        cell(&p("Service")),
        cell(&p("Fee")),
        cell(&p("Review")),
        cell(&p("$600")),
        p("End."),
    ));
    let (s, _, _dir) = redline(&original, &revised);
    // one paragraph against one, one row against one: no paragraph or row is added
    assert_eq!(
        texts(&s, "body").len(),
        texts(&revised.session(), "body").len()
    );
    let kinds = pending(&s);
    assert!(
        kinds
            .iter()
            .all(|k| k.ends_with(":ins") || k.ends_with(":del")),
        "{kinds:?}"
    );
    assert_eq!(
        texts(&s, "original:body"),
        texts(&original.session(), "body")
    );
    let (acc, rej) = both_ways(&s);
    assert_eq!(joined(&main(&acc)), joined(&revised.main_xml()));
    assert_eq!(joined(&main(&rej)), joined(&original.main_xml()));
}

#[test]
fn compare_refuses_what_it_cannot_carry_and_says_what_it_did_not_compare() {
    let dir = tempfile::tempdir().unwrap();
    let write = |name: &str, d: &Doc| {
        let path = dir.path().join(name);
        std::fs::write(&path, d.bytes()).unwrap();
        path
    };
    let plain = doc(&format!("{}{}", p("One."), p("Two.")));
    let plain_path = write("plain.docx", &plain);

    // the author of the redline is needed
    let mut s = plain.session();
    let r = refused(
        &mut s,
        json!({"op": "compare", "original": plain_path.display().to_string()}),
    );
    assert_eq!(kind(&r), "invalid_op");
    assert!(r.why.contains("\"track\""), "{}", r.why);
    // a path that is not there
    let r = refused(&mut s, compare_op(&dir.path().join("missing.docx")));
    assert!(r.why.contains("could not open the original"), "{}", r.why);

    // identical documents: nothing is written, and the receipt says so
    let rec = commit(&mut s, compare_op(&plain_path));
    assert!(
        rec.warnings
            .iter()
            .any(|w| w.contains("no revision was written")),
        "{:?}",
        rec.warnings
    );
    assert_eq!(main(&s), plain.main_xml());

    // pending revisions on either side
    let pending_doc = doc(&format!(
        "<w:p>{}{}</w:p>{}",
        run("One."),
        ins(1, A, " More."),
        p("Two.")
    ));
    let mut s = pending_doc.session();
    let r = refused(&mut s, compare_op(&plain_path));
    assert_eq!(kind(&r), "unsupported_structure");
    assert!(r.why.contains("1 pending revision"), "{}", r.why);
    assert_eq!(
        r.options[0].ops[0],
        json!({"op": "accept_revisions", "all": true})
    );
    commit(&mut s, Value::Array(r.options[0].ops.clone()));
    assert_eq!(pending(&s), ["1:ins"]);
    assert_eq!(texts(&s, "original:body"), ["One.", "Two."]);
    let mut s = plain.session();
    let r = refused(&mut s, compare_op(&write("pending.docx", &pending_doc)));
    assert!(
        r.why.contains("the original") && r.why.contains("pending revision"),
        "{}",
        r.why
    );

    // a footnote that only the original has cannot be carried over
    let noted = doc(&format!(
        r#"<w:p>{}<w:r><w:footnoteReference w:id="1"/></w:r></w:p>{}"#,
        run("One."),
        p("Two."),
    ))
    .footnotes(r#"<w:footnote w:id="1"><w:p><w:r><w:t>note</w:t></w:r></w:p></w:footnote>"#);
    let mut s = plain.session();
    let r = refused(&mut s, compare_op(&write("noted.docx", &noted)));
    assert_eq!(kind(&r), "unsupported_structure");
    assert!(
        r.why.contains("p1 of the original holds a footnote"),
        "{}",
        r.why
    );
    // the other way round the new footnote is simply an insertion
    let mut s = noted.session();
    let rec = commit(&mut s, compare_op(&plain_path));
    assert!(
        rec.warnings
            .iter()
            .any(|w| w.contains("word/footnotes.xml")),
        "{:?}",
        rec.warnings
    );
    assert_eq!(pending(&s), ["1:ins"]);
    let (_, rej) = both_ways(&s);
    assert!(!main(&rej).contains("footnoteReference"));
    assert!(!part(&rej, "word/footnotes.xml").contains("note</w:t>"));

    // a deleted hyperlink comes over as deleted text, with a warning
    let linked = doc(&format!(
        r#"<w:p>{}<w:hyperlink r:id="rIdL"><w:r><w:t>our site</w:t></w:r></w:hyperlink></w:p>{}"#,
        run("One. See "),
        p("Two."),
    ))
    .link("rIdL", "https://example.com/");
    let mut s = plain.session();
    let rec = commit(&mut s, compare_op(&write("linked.docx", &linked)));
    assert!(
        rec.warnings.iter().any(|w| w.contains("without its link")),
        "{:?}",
        rec.warnings
    );
    assert_eq!(texts(&s, "original:body")[0], "One. See our site");
    verify_passes(&s);
}

// ---------------------------------------------------------------- the eval fixtures

const HYGIENE: &str = "filtered-revision-resolution--eval_fixture_04_review_and_hygiene.docx";
const DECISIONS: &str = "review-decisions-with-dependent-content--review-decisions.docx";
const SURGERY: &str = "same-author-tracked-layering--eval_fixture_02_edit_surgery.docx";

#[test]
fn one_reviewers_revisions_are_accepted_under_a_tracked_changes_restriction() {
    let mut s = open(HYGIENE);
    let before = main(&s);
    let current = texts(&s, "body");
    let op = json!({"op": "accept_revisions", "author": "Alice Editor"});
    let r = refused(&mut s, op.clone());
    assert_eq!(kind(&r), "protected_content");
    let rec = commit(&mut s, r.options[0].ops[0].clone());
    let after = main(&s);
    // accepting changes no current text
    assert_eq!(texts(&s, "body"), current);
    let authors: Vec<String> = read(&s, "revisions")["revisions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["author"].as_str().unwrap().to_string())
        .collect();
    assert_eq!(authors.len(), 13);
    assert!(!authors.contains(&"Alice Editor".to_string()));
    // Bob's deletion nested in Alice's insertion is pending in plain text now
    assert!(after.contains(r#"</w:r><w:del w:id="4802" w:author="Bob Reviewer" w:date="2026-07-13T09:00:00Z"><w:r><w:delText>nested historical clause</w:delText></w:r></w:del></w:p>"#));
    // every element of the other reviewers is byte for byte as it was
    for kept in [
        r#"<w:del w:id="11" w:author="Bob Reviewer" w:date="2026-06-02T14:45:00Z"><w:r><w:delText xml:space="preserve">forty-two</w:delText></w:r></w:del>"#,
        r#"<w:rPrChange w:id="91" w:author="Bob Reviewer" w:date="2026-06-02T14:45:00Z"><w:rPr><w:i/><w:sz w:val="28"/></w:rPr></w:rPrChange>"#,
        r#"<w:tblPrChange w:id="4901" w:author="Casey Approver" w:date="2026-07-13T09:00:00Z"><w:tblPr><w:tblW w:w="9000" w:type="dxa"/></w:tblPr></w:tblPrChange>"#,
        r#"<w:trPr><w:del w:id="4705" w:author="Bob Reviewer" w:date="2026-06-02T14:45:00Z"/></w:trPr>"#,
    ] {
        assert!(before.contains(kept) && after.contains(kept), "{kept}");
    }
    assert!(
        !after.contains("w:move"),
        "the move and its range markers are resolved"
    );
    assert_eq!(
        rec.items
            .iter()
            .filter(|i| i.what == "revision_accepted")
            .count(),
        10
    );
    // the restriction is as it was
    assert_eq!(
        part(&s, "word/settings.xml"),
        part(&open(HYGIENE), "word/settings.xml")
    );
    let v = s.verify().unwrap();
    assert!(v.passed, "{}", serde_json::to_string_pretty(&v).unwrap());
}

#[test]
fn review_decisions_take_their_footnote_and_comment_thread_along() {
    let mut s = open(DECISIONS);
    let rec = commit(
        &mut s,
        json!([
            {"op": "reject_revisions", "author": "Morgan Finance"},
            {"op": "accept_revisions", "author": "Alice Editor"}
        ]),
    );
    assert_eq!(
        whats(&rec),
        [
            "revision_rejected",
            "footnote_removed",
            "revision_accepted",
            "revision_accepted",
            "comment_removed",
            "comment_removed",
            "paragraph_ids"
        ]
    );
    assert_eq!(
        texts(&s, "body"),
        [
            "Services agreement: review copy",
            "Charges",
            "The annual fee is $24,000, payable quarterly.",
            "",
            "Pilot period",
            "Delivery",
            "Delivery is scheduled for July 27.",
            "The liability cap remains one year of fees."
        ]
    );
    assert_eq!(pending(&s), ["42:del", "43:ins"]);
    let comments = read(&s, "comments");
    assert_eq!(comments["total"], 2, "{comments}");
    assert!(!part(&s, "word/footnotes.xml").contains("surcharge"));
    assert!(part(&s, "word/footnotes.xml").contains("quarterly invoice schedule"));
    for (name, left) in [
        ("commentsIds", 2),
        ("commentsExtended", 2),
        ("commentsExtensible", 2),
    ] {
        assert_eq!(
            part(&s, &format!("word/{name}.xml"))
                .matches("10000")
                .count()
                / if name == "commentsIds" { 2 } else { 1 },
            left + usize::from(name == "commentsExtended"),
            "{name}"
        );
    }
    verify_passes(&s);
}

#[test]
fn every_fixture_resolves_both_ways_and_stays_valid() {
    for name in [HYGIENE, DECISIONS, SURGERY] {
        for accept_all in [true, false] {
            let mut s = open(name);
            let original = texts(&s, "original:body");
            let current = texts(&s, "body");
            let op = if accept_all {
                "accept_revisions"
            } else {
                "reject_revisions"
            };
            commit(
                &mut s,
                json!({"op": op, "all": true, "acknowledge_protection": true}),
            );
            assert!(pending(&s).is_empty(), "{name}");
            let now: Vec<String> = texts(&s, "body");
            let want = if accept_all { &current } else { &original };
            // paragraphs whose mark went are joined: compare the running text
            assert_eq!(now.concat(), want.concat(), "{name} {op}");
            assert_eq!(texts(&s, "original:body"), now, "{name} {op}");
            let v = s.verify().unwrap();
            assert!(
                v.passed,
                "{name} {op}: {}",
                serde_json::to_string_pretty(&v).unwrap()
            );
            // and the result opens again from its bytes
            let again = session(s.engine().to_bytes().unwrap());
            assert_eq!(texts(&again, "body"), now);
        }
    }
}

#[test]
fn the_fixture_pair_gives_a_redline_that_resolves_to_either_document() {
    let original = corpus("compare-redline-algebra--eval_fixture_compare_original.docx");
    let mut s = open("compare-redline-algebra--eval_fixture_compare_revised.docx");
    let revised_xml = main(&s);
    let rec = commit(&mut s, compare_op(&original));
    assert!(
        rec.warnings.iter().all(|w| w.starts_with("new revision")),
        "{:?}",
        rec.warnings
    );
    let after = rec.items[0].after.as_ref().unwrap();
    assert_eq!(after["revisions"], 27, "{after}");
    verify_passes(&s);
    let (acc, rej) = both_ways(&s);
    let original_xml = part(
        &open("compare-redline-algebra--eval_fixture_compare_original.docx"),
        "word/document.xml",
    );
    assert_eq!(joined(&main(&acc)), joined(&revised_xml));
    assert_eq!(joined(&main(&rej)), joined(&original_xml));
    // only the main document differs from the revised package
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

// ---------------------------------------------------------------- compare: whole blocks, fields, other stories

fn table(rows: &[&[&str]]) -> String {
    let body: String = rows
        .iter()
        .map(|r| {
            format!(
                "<w:tr>{}</w:tr>",
                r.iter().map(|c| cell(&p(c))).collect::<String>()
            )
        })
        .collect();
    format!("<w:tbl><w:tblPr/>{body}</w:tbl>")
}

fn algebra(original: &Doc, revised: &Doc) -> (Session, Receipt) {
    let (s, r, _dir) = redline(original, revised);
    verify_passes(&s);
    let (acc, rej) = both_ways(&s);
    assert_eq!(texts(&acc, "body"), texts(&revised.session(), "body"));
    assert_eq!(texts(&rej, "body"), texts(&original.session(), "body"));
    assert_eq!(joined(&main(&acc)), joined(&revised.main_xml()));
    assert_eq!(joined(&main(&rej)), joined(&original.main_xml()));
    verify_passes(&acc);
    verify_passes(&rej);
    (s, r)
}

#[test]
fn whole_tables_and_paragraphs_at_the_edges_are_inserted_and_deleted() {
    let original = doc(&format!(
        "{}{}{}{}",
        p("First."),
        table(&[&["Old table", "x"], &["second row", "y"]]),
        p("Middle."),
        p("Dropped last paragraph."),
    ));
    let revised = doc(&format!(
        "{}{}{}{}{}",
        p("Brand new opening."),
        p("First."),
        p("Middle."),
        table(&[&["Entirely new", "1"]]),
        p("New closing paragraph."),
    ));
    let (s, r) = algebra(&original, &revised);
    let after = r.items[0].after.as_ref().unwrap();
    assert_eq!(
        (
            after["rows_deleted"].as_u64(),
            after["rows_inserted"].as_u64()
        ),
        (Some(2), Some(1))
    );
    // the deleted table stands where it stood: between First and Middle
    let xml = main(&s);
    let (first, old, middle) = (
        xml.find("First.").unwrap(),
        xml.find("Old table").unwrap(),
        xml.find("Middle.").unwrap(),
    );
    assert!(first < old && old < middle, "{xml}");
    assert!(xml.contains(r#"<w:delText xml:space="preserve">Old table</w:delText>"#));
}

#[test]
fn cells_are_compared_paragraph_by_paragraph() {
    let two = format!("{}{}", p("Line one."), p("Line two."));
    let original = doc(&format!(
        "<w:tbl><w:tblPr/><w:tr>{}{}</w:tr><w:tr>{}{}</w:tr></w:tbl>{}",
        cell(&p("Line one.")),
        cell(&two),
        cell(&p("same")),
        cell(&p("Price 10")),
        p("End."),
    ));
    let revised = doc(&format!(
        "<w:tbl><w:tblPr/><w:tr>{}{}</w:tr><w:tr>{}{}</w:tr></w:tbl>{}",
        cell(&two),
        cell(&p("Line two.")),
        cell(&p("same")),
        cell(&p("Price 12")),
        p("End."),
    ));
    let (s, _) = algebra(&original, &revised);
    let kinds: Vec<String> = pending(&s)
        .iter()
        .map(|k| k.split(':').nth(1).unwrap().to_string())
        .collect();
    assert_eq!(
        kinds,
        [
            "paragraph_mark_ins",
            "ins",
            "paragraph_mark_del",
            "del",
            "del",
            "ins"
        ]
    );
}

#[test]
fn a_removed_field_comes_over_whole_and_a_changed_control_is_refused() {
    let field = r#"<w:r><w:fldChar w:fldCharType="begin"/></w:r><w:r><w:instrText xml:space="preserve"> PAGE </w:instrText></w:r><w:r><w:fldChar w:fldCharType="separate"/></w:r><w:r><w:t>3</w:t></w:r><w:r><w:fldChar w:fldCharType="end"/></w:r>"#;
    let original = doc(&format!(
        "<w:p>{}{field}{}</w:p>{}",
        run("Page "),
        run(" of the report."),
        p("End.")
    ));
    let revised = doc(&format!(
        "<w:p>{}</w:p>{}",
        run("Part of the report."),
        p("End.")
    ));
    let (s, _, _dir) = redline(&original, &revised);
    let xml = main(&s);
    assert!(
        xml.contains(r#"<w:delInstrText xml:space="preserve"> PAGE </w:delInstrText>"#),
        "{xml}"
    );
    verify_passes(&s);
    let (acc, rej) = both_ways(&s);
    assert_eq!(texts(&acc, "body"), ["Part of the report.", "End."]);
    assert_eq!(texts(&rej, "body"), ["Page 3 of the report.", "End."]);
    assert_eq!(read(&rej, "fields")["total"], 1);
    verify_passes(&rej);
    // and the other way round the field is an insertion
    let (s, _, _dir) = redline(&revised, &original);
    let (acc, rej) = both_ways(&s);
    assert_eq!(texts(&acc, "body"), ["Page 3 of the report.", "End."]);
    assert_eq!(texts(&rej, "body"), ["Part of the report.", "End."]);
    assert_eq!(read(&rej, "fields")["total"], 0);
    verify_passes(&acc);

    // a content control on both sides is compared through its paragraphs
    let sdt = |text: &str| {
        format!(
            r#"<w:sdt><w:sdtPr><w:tag w:val="c"/></w:sdtPr><w:sdtContent>{}</w:sdtContent></w:sdt>"#,
            p(text)
        )
    };
    let a = doc(&format!("{}{}", p("Intro."), sdt("control value")));
    let b = doc(&format!("{}{}", p("Intro."), sdt("another value")));
    let (s, _) = algebra(&a, &b);
    assert_eq!(pending(&s).len(), 2);
    // one that only the revised document has is marked through its text
    let none = doc(&format!("{}{}", p("Intro."), p("Tail.")));
    let with = doc(&format!(
        "{}{}{}",
        p("Intro."),
        sdt("new control"),
        p("Tail.")
    ));
    let (s, r, _dir) = redline(&none, &with);
    assert_eq!(pending(&s), ["2:paragraph_mark_ins", "1:ins"]);
    assert!(
        r.warnings.iter().any(|w| w.contains("content control")),
        "{:?}",
        r.warnings
    );

    // a block-level equation that changed cannot be marked
    let math = |x: &str| {
        format!(
            "{}<m:oMathPara><m:oMath><m:r><m:t>{x}</m:t></m:r></m:oMath></m:oMathPara>",
            p("Intro.")
        )
    };
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("a.docx");
    std::fs::write(&path, doc(&math("a+b")).bytes()).unwrap();
    let mut s = doc(&math("a-b")).session();
    let r = refused(&mut s, compare_op(&path));
    assert_eq!(kind(&r), "unsupported_structure");
    assert!(r.why.contains("an equation or a drawing"), "{}", r.why);
    // the same equation on both sides is no difference
    let mut s = doc(&math("a+b")).session();
    let rec = commit(&mut s, compare_op(&path));
    assert!(rec
        .warnings
        .iter()
        .any(|w| w.contains("no revision was written")));
}

// ---------------------------------------------------------------- other stories

#[test]
fn revisions_in_headers_notes_and_text_boxes_are_resolved_where_they_are() {
    let boxed = |inner: &str| {
        format!(
            r#"<w:p><w:r><mc:AlternateContent><mc:Choice Requires="wps"><w:drawing><wps:txbx><w:txbxContent>{inner}</w:txbxContent></wps:txbx></w:drawing></mc:Choice><mc:Fallback><w:pict><v:textbox><w:txbxContent>{inner}</w:txbxContent></v:textbox></w:pict></mc:Fallback></mc:AlternateContent></w:r></w:p>"#
        )
    };
    let d = doc(&format!(
        "{}<w:p>{}<w:r><w:footnoteReference w:id=\"1\"/></w:r></w:p>{}",
        heading(1, "Terms"),
        run("Body text"),
        boxed(&format!("<w:p>{}{}</w:p>", run("Box "), ins(3, A, "added"))),
    ))
    .styles()
    .header(
        1,
        &format!("<w:p>{}{}</w:p>", run("Draft "), del(1, B, "v1")),
    )
    .footnotes(&format!(
        r#"<w:footnote w:id="1"><w:p>{}{}</w:p></w:footnote>"#,
        run("Note "),
        ins(2, A, "extended")
    ));
    let s = d.session();
    let at: Vec<String> = read(&s, "revisions")["revisions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["at"].as_str().unwrap().to_string())
        .collect();
    assert_eq!(at, ["header1/p1", "footnote:1/p1", "textbox:1/p1"]);

    // a story as the place
    let mut s = d.session();
    reject(&mut s, json!({"in": "header1"}));
    assert_eq!(texts(&s, "header1"), ["Draft v1"]);
    assert_eq!(pending(&s), ["2:ins", "3:ins"]);
    // a heading's section covers only body paragraphs: nothing pending there
    let r = refused(&mut s, json!({"op": "accept_revisions", "in": "Terms"}));
    assert_eq!(kind(&r), "target_not_found");

    let mut s = d.session();
    let rec = reject(&mut s, all());
    assert_eq!(texts(&s, "footnote:1"), ["Note "]);
    assert_eq!(texts(&s, "textbox:1"), ["Box "]);
    // the text box's fallback copy follows the box
    assert!(
        whats(&rec).contains(&"text_box_fallback".to_string()),
        "{:?}",
        whats(&rec)
    );
    assert!(!main(&s).contains("added"), "{}", main(&s));
    assert!(pending(&s).is_empty());
    verify_passes(&s);
    let mut changed: Vec<String> = s
        .engine()
        .package()
        .parts_info()
        .into_iter()
        .filter(|p| p.state != "original")
        .map(|p| p.name)
        .collect();
    changed.sort();
    assert_eq!(
        changed,
        [
            "word/document.xml",
            "word/footnotes.xml",
            "word/header1.xml"
        ]
    );
}

#[test]
fn ten_thousand_revisions_resolve_quickly() {
    let mut body = String::new();
    for i in 0..5000u32 {
        body.push_str(&format!(
            "<w:p>{}{}{}</w:p>",
            run(&format!("Clause {i} has ")),
            del(2 * i + 1, B, "old"),
            ins(2 * i + 2, A, "new"),
        ));
    }
    let d = doc(&body);
    let started = std::time::Instant::now();
    let mut s = d.session();
    accept(&mut s, json!({"author": "Alice"}));
    assert_eq!(read(&s, "revisions")["total"], 5000);
    reject(&mut s, all());
    assert_eq!(texts(&s, "p5000"), ["Clause 4999 has oldnew"]);
    assert!(started.elapsed().as_secs() < 30, "{:?}", started.elapsed());

    // and a redline of two long documents that differ in a few places
    let long = |change: bool| {
        let mut b = String::new();
        for i in 0..3000u32 {
            let word = if change && i % 500 == 7 {
                "amended"
            } else {
                "standard"
            };
            b.push_str(&p(&format!(
                "Clause {i} keeps its {word} wording for the term."
            )));
        }
        doc(&b)
    };
    let started = std::time::Instant::now();
    let (s, r, _dir) = redline(&long(false), &long(true));
    assert_eq!(r.items[0].after.as_ref().unwrap()["revisions"], 12);
    assert_eq!(pending(&s).len(), 12);
    assert!(started.elapsed().as_secs() < 30, "{:?}", started.elapsed());
}

#[test]
fn a_paragraph_left_with_only_range_markers_is_empty() {
    // a whole inserted paragraph that carries a bookmark and the start of
    // another one, standing before a table
    let body = format!(
        "{}{}{}{}",
        p("Before."),
        format!(
            r#"<w:p><w:pPr>{}</w:pPr><w:bookmarkStart w:id="1" w:name="Inside"/>{}<w:bookmarkEnd w:id="1"/><w:bookmarkStart w:id="2" w:name="Spanning"/></w:p>"#,
            mark("ins", 5, A),
            ins(6, A, "Inserted clause."),
        ),
        format!("<w:tbl><w:tblPr/><w:tr>{}</w:tr></w:tbl>", cell(&p("cell"))),
        format!(r#"<w:p>{}<w:bookmarkEnd w:id="2"/></w:p>"#, run("After.")),
    );
    let d = doc(&body);
    let mut s = d.session();
    let r = reject(&mut s, all());
    let xml = main(&s);
    // the paragraph is gone; the bookmark that lay in it went with it, the
    // one that reaches into the last paragraph keeps both ends
    assert_eq!(texts(&s, "body"), ["Before.", "cell", "After."]);
    assert!(!xml.contains("Inside"), "{xml}");
    assert!(
        xml.contains(r#"</w:p><w:bookmarkStart w:id="2" w:name="Spanning"/><w:tbl>"#),
        "{xml}"
    );
    assert!(
        whats(&r).contains(&"bookmark_removed".to_string()),
        "{:?}",
        whats(&r)
    );
    verify_passes(&s);

    // another reviewer's change recorded on a paragraph mark that goes is reported
    let both = format!(
        r#"<w:p><w:pPr><w:rPr><w:ins w:id="1" {A}/><w:del w:id="2" {B}/></w:rPr></w:pPr>{}</w:p>{}"#,
        ins(3, A, "Came and went."),
        p("Stays."),
    );
    let mut s = doc(&both).session();
    let r = reject(&mut s, json!({"author": "Alice"}));
    assert_eq!(texts(&s, "body"), ["Stays."]);
    assert_eq!(
        r.items
            .iter()
            .find(|i| i.what == "revision_removed")
            .unwrap()
            .before,
        Some(json!({"id": "2", "kind": "paragraph_mark_del", "author": "Bob"}))
    );
    assert!(pending(&s).is_empty());
    // decided together, neither is reported as lost
    for accept_all in [true, false] {
        let mut s = doc(&both).session();
        let r = if accept_all {
            accept(&mut s, all())
        } else {
            reject(&mut s, all())
        };
        // accepted, the text stays and Bob's deleted mark joins it to the next paragraph
        let want = if accept_all {
            "Came and went.Stays."
        } else {
            "Stays."
        };
        assert_eq!(texts(&s, "body"), [want]);
        assert!(
            !whats(&r).contains(&"revision_removed".to_string()),
            "{:?}",
            whats(&r)
        );
    }
}

#[test]
fn an_endnote_leaves_with_its_reference_and_a_tracked_control_wrapper_is_only_accepted() {
    let body = format!(
        "{}{}{}",
        format!(
            r#"<w:p>{}<w:del w:id="1" {B}><w:r><w:delText>struck</w:delText></w:r><w:r><w:endnoteReference w:id="1"/></w:r></w:del></w:p>"#,
            run("Kept ")
        ),
        format!(
            r#"<w:customXmlInsRangeStart w:id="5" {A}/><w:sdt><w:sdtPr><w:tag w:val="t"/></w:sdtPr><w:sdtContent>{}</w:sdtContent></w:sdt><w:customXmlInsRangeEnd w:id="5"/>"#,
            p("In a new control.")
        ),
        p("End."),
    );
    let d = doc(&body).part(
        "endnotes.xml",
        "endnotes",
        &format!(
            r#"{XML}<w:endnotes {NS}><w:endnote w:id="1"><w:p><w:r><w:t>the endnote</w:t></w:r></w:p></w:endnote></w:endnotes>"#
        ),
    );
    assert_eq!(pending(&d.session()), ["1:del", "5:customXmlInsRangeStart"]);

    let mut s = d.session();
    let r = accept(&mut s, all());
    assert_eq!(
        whats(&r),
        ["revision_accepted", "revision_accepted", "endnote_removed"]
    );
    assert!(!part(&s, "word/endnotes.xml").contains("the endnote"));
    let xml = main(&s);
    assert!(
        !xml.contains("customXml") && xml.contains("<w:sdt>"),
        "{xml}"
    );
    verify_passes(&s);

    // taking the wrapper away again is not something the engine does: refused by id and kind
    let mut s = d.session();
    let before = main(&s);
    let r = refused(&mut s, json!({"op": "reject_revisions", "all": true}));
    assert_eq!(kind(&r), "unsupported_structure");
    assert!(
        r.why.contains("id 5 (customXmlInsRangeStart, Alice, body)"),
        "{}",
        r.why
    );
    assert_eq!(main(&s), before);
    // rejecting the deletion keeps the endnote
    commit(&mut s, r.options[0].ops[0].clone());
    assert!(part(&s, "word/endnotes.xml").contains("the endnote"));
    assert_eq!(texts(&s, "body")[0], "Kept struck");
    assert_eq!(pending(&s), ["5:customXmlInsRangeStart"]);
}
