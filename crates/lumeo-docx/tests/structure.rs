//! Structure ops on generated documents: tables on the visual grid, list
//! numbering, content controls and their data, pictures.

mod common;

use common::*;
use lumeo_core::{content_types, rels, Package, Session};
use serde_json::{json, Value};

const REL: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";

/// A document with parts the builder cannot make: binary parts and parts
/// with relationships of their own.
fn build(d: &Doc, add: impl FnOnce(&mut Package)) -> Session {
    let mut pkg = Package::open_bytes(d.bytes()).unwrap();
    add(&mut pkg);
    session(pkg.to_bytes().unwrap())
}

fn options(r: &lumeo_core::Refusal) -> Vec<Value> {
    r.options
        .iter()
        .filter_map(|o| o.ops.first().cloned())
        .collect()
}

fn checks(s: &Session) -> Value {
    serde_json::to_value(s.verify().unwrap()).unwrap()
}

fn check_status(s: &Session, name: &str) -> String {
    checks(s)["checks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["name"] == name)
        .unwrap_or_else(|| panic!("no check {name}"))["status"]
        .as_str()
        .unwrap()
        .to_string()
}

// ---------------------------------------------------------------- tables

fn tc(props: &str, text: &str) -> String {
    let p = if text.is_empty() {
        "<w:p/>".to_string()
    } else {
        format!("<w:p><w:r><w:t>{text}</w:t></w:r></w:p>")
    };
    format!("<w:tc><w:tcPr>{props}</w:tcPr>{p}</w:tc>")
}

fn w(n: u32) -> String {
    format!(r#"<w:tcW w:w="{n}" w:type="dxa"/>"#)
}

fn tr(props: &str, cells: &[String]) -> String {
    let pr = if props.is_empty() {
        String::new()
    } else {
        format!("<w:trPr>{props}</w:trPr>")
    };
    format!("<w:tr>{pr}{}</w:tr>", cells.concat())
}

fn tbl(grid: &[u32], rows: &[String]) -> String {
    let cols: String = grid
        .iter()
        .map(|g| format!(r#"<w:gridCol w:w="{g}"/>"#))
        .collect();
    format!(
        r#"<w:tbl><w:tblPr><w:tblW w:w="{}" w:type="dxa"/></w:tblPr><w:tblGrid>{cols}</w:tblGrid>{}</w:tbl>"#,
        grid.iter().sum::<u32>(),
        rows.concat()
    )
}

/// The grid of a table as rows of `col[+span][^|v] text`.
fn grid(s: &Session, table: &str) -> Vec<Vec<String>> {
    read(s, table)["rows"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| {
            let mut out = vec![];
            if let Some(b) = r["grid_before"].as_u64() {
                out.push(format!("before {b}"));
            }
            for c in r["cells"].as_array().unwrap() {
                let span = c["span"]
                    .as_u64()
                    .map_or(String::new(), |n| format!("+{n}"));
                let merge = match c["vmerge"].as_str() {
                    Some("start") => "^",
                    Some(_) => "v",
                    None => "",
                };
                out.push(format!(
                    "{}{span}{merge} {}",
                    c["col"],
                    c["text"].as_str().unwrap().replace('\n', "/")
                ));
            }
            if let Some(a) = r["grid_after"].as_u64() {
                out.push(format!("after {a}"));
            }
            out
        })
        .collect()
}

fn mixed_table() -> Doc {
    let nested = "<w:tc><w:p><w:r><w:t>outer</w:t></w:r></w:p><w:tbl><w:tr><w:tc><w:p><w:r><w:t>inner</w:t></w:r></w:p></w:tc></w:tr></w:tbl><w:p/></w:tc>";
    doc(&format!(
        "{}{}{}",
        p("Before."),
        tbl(
            &[1000, 2000, 3000],
            &[
                tr(
                    r#"<w:gridBefore w:val="1"/>"#,
                    &[tc(&w(2000), "b1"), tc(&w(3000), "c1")]
                ),
                tr(
                    "",
                    &[
                        tc(&format!(r#"{}<w:gridSpan w:val="2"/>"#, w(3000)), "wide"),
                        tc(
                            &format!(r#"{}<w:vMerge w:val="restart"/>"#, w(3000)),
                            "tall"
                        )
                    ]
                ),
                tr(
                    "",
                    &[
                        tc(&w(1000), "a3"),
                        format!(
                            r#"<w:tc><w:tcPr>{}</w:tcPr><w:p><w:r><w:rPr><w:b/></w:rPr><w:t xml:space="preserve">Fee: </w:t></w:r><w:r><w:t>$10</w:t></w:r><w:r><w:rPr><w:i/></w:rPr><w:t xml:space="preserve"> each</w:t></w:r></w:p></w:tc>"#,
                            w(2000)
                        ),
                        tc(&format!("{}<w:vMerge/>", w(3000)), "")
                    ]
                ),
                tr(
                    "",
                    &[
                        format!(
                            r#"<w:tc><w:tcPr>{}</w:tcPr><w:p><w:pPr><w:jc w:val="right"/><w:rPr><w:sz w:val="30"/></w:rPr></w:pPr></w:p></w:tc>"#,
                            w(1000)
                        ),
                        format!(
                            "<w:tc><w:tcPr>{}</w:tcPr>{}{}</w:tc>",
                            w(2000),
                            p("one"),
                            p("two")
                        ),
                        nested.to_string()
                    ]
                ),
            ]
        ),
        p("After.")
    ))
}

#[test]
fn a_cell_is_set_by_its_place_on_the_visual_grid() {
    let mut s = mixed_table().session();
    assert_eq!(
        grid(&s, "t1"),
        [
            vec!["before 1", "2 b1", "3 c1"],
            vec!["1+2 wide", "3^ tall"],
            vec!["1 a3", "2 Fee: $10 each", "3v "],
            vec!["1 ", "2 one/two", "3 outer/inner/"],
        ]
    );
    // the first stored cell of row 1 is at grid column 2
    let r = commit(
        &mut s,
        json!({"op": "set_cell", "table": "t1", "row": 1, "col": 2, "text": "B!"}),
    );
    assert_eq!(r.items[0].location, "t1/r1/c1");
    assert_eq!(r.items[0].before, Some(json!("b1")));
    // any column of a span, any row of a vertical merge
    commit(
        &mut s,
        json!([
            {"op": "set_cell", "table": "t1", "row": 2, "col": 2, "text": "wider"},
            {"op": "set_cell", "table": {"text": "a3"}, "row": 3, "col": 3, "text": "taller"},
        ]),
    );
    assert_eq!(grid(&s, "t1")[0], ["before 1", "2 B!", "3 c1"]);
    assert_eq!(grid(&s, "t1")[1], ["1+2 wider", "3^ taller"]);
    // only the characters that differ are rewritten: the label and the unit keep their runs
    commit(
        &mut s,
        json!({"op": "set_cell", "table": "t1", "row": 3, "col": 2, "text": "Fee: $12 each"}),
    );
    assert!(main(&s).contains(r#"<w:r><w:rPr><w:b/></w:rPr><w:t xml:space="preserve">Fee: </w:t></w:r><w:r><w:t>$12</w:t></w:r><w:r><w:rPr><w:i/></w:rPr><w:t xml:space="preserve"> each</w:t></w:r>"#));
    // text typed into an empty cell takes the formatting of its paragraph mark
    commit(
        &mut s,
        json!({"op": "set_cell", "table": "t1", "row": 4, "col": 1, "text": "new"}),
    );
    assert!(main(&s).contains(r#"<w:p><w:pPr><w:jc w:val="right"/><w:rPr><w:sz w:val="30"/></w:rPr></w:pPr><w:r><w:rPr><w:sz w:val="30"/></w:rPr><w:t>new</w:t></w:r></w:p>"#));
    verify_passes(&s);

    // a column the row leaves empty is no cell
    let r = refused(
        &mut s,
        json!({"op": "set_cell", "table": "t1", "row": 1, "col": 1, "text": "x"}),
    );
    assert_eq!(kind(&r), "target_not_found");
    assert!(r.why.contains("w:gridBefore"), "{}", r.why);
    assert_eq!(options(&r)[0]["col"], 2);
    // several paragraphs with text: say which
    let r = refused(
        &mut s,
        json!({"op": "set_cell", "table": "t1", "row": 4, "col": 2, "text": "x"}),
    );
    assert_eq!(kind(&r), "ambiguous_target");
    assert_eq!(options(&r).len(), 2);
    commit(&mut s, options(&r)[1].clone());
    assert_eq!(grid(&s, "t1")[3][1], "2 one/x");
    // a nested table is not overwritten by a cell's text
    let r = refused(
        &mut s,
        json!({"op": "set_cell", "table": "t1", "row": 4, "col": 3, "text": "x"}),
    );
    assert_eq!(kind(&r), "unsupported_structure");
    assert!(r.why.contains("t1/r4/c3/t1"), "{}", r.why);
    commit(
        &mut s,
        json!([
            {"op": "set_cell", "table": "t1/r4/c3/t1", "row": 1, "col": 1, "text": "deep"},
            {"op": "set_cell", "table": "t1", "row": 4, "col": 3, "paragraph": 1, "text": "shell"},
        ]),
    );
    assert_eq!(grid(&s, "t1")[3][2], "3 shell/deep/");

    for (op, why) in [
        (
            json!({"op": "set_cell", "table": "t1", "row": 9, "col": 1, "text": "x"}),
            "has 4 row(s)",
        ),
        (
            json!({"op": "set_cell", "table": "t1", "row": 1, "col": 4, "text": "x"}),
            "3 grid column(s)",
        ),
        (
            json!({"op": "set_cell", "table": "t1", "row": 1, "col": 3, "text": "c1"}),
            "already reads",
        ),
        (
            json!({"op": "set_cell", "table": "t1", "row": 1, "col": 3}),
            "needs \"text\"",
        ),
        (
            json!({"op": "set_cell", "table": "t1", "row": 0, "col": 3, "text": "x"}),
            "whole number from 1",
        ),
        (
            json!({"op": "set_cell", "table": "t7", "row": 1, "col": 1, "text": "x"}),
            "no table 7",
        ),
        (
            json!({"op": "set_cell", "table": "p1", "row": 1, "col": 1, "text": "x"}),
            "not inside a table",
        ),
    ] {
        let r = refused(&mut s, op.clone());
        assert!(r.why.contains(why), "{op}: {}", r.why);
    }
    // a row or cell address is not a table: the refusal names the table
    let r = refused(
        &mut s,
        json!({"op": "set_cell", "table": "t1/r1/c1", "row": 1, "col": 3, "text": "x"}),
    );
    assert_eq!(options(&r)[0]["table"], "t1");
}

#[test]
fn a_cell_takes_runs_and_tracked_text() {
    let mut s = mixed_table().session();
    commit(
        &mut s,
        json!({"op": "set_cell", "table": "t1", "row": 1, "col": 3,
               "runs": [{"text": "Total: ", "bold": true}, {"text": "9"}]}),
    );
    assert!(main(&s).contains(r#"<w:p><w:r><w:rPr><w:b/></w:rPr><w:t xml:space="preserve">Total: </w:t></w:r><w:r><w:t>9</w:t></w:r></w:p>"#), "{}", main(&s));
    let r = commit(
        &mut s,
        json!({"op": "set_cell", "table": "t1", "row": 1, "col": 3, "text": "Total: 10",
               "track": {"author": "Ann", "date": "2026-07-13T09:00:00Z"}}),
    );
    assert_eq!(r.items[0].what, "tracked_cell_text");
    let xml = main(&s);
    assert!(xml.contains(r#"<w:del w:id="1" w:author="Ann" w:date="2026-07-13T09:00:00Z"><w:r><w:delText>9</w:delText></w:r></w:del><w:ins w:id="2" w:author="Ann" w:date="2026-07-13T09:00:00Z"><w:r><w:t>10</w:t></w:r></w:ins>"#), "{xml}");
    // tracked runs: the old runs are deleted, the new ones inserted
    commit(
        &mut s,
        json!({"op": "set_cell", "table": "t1", "row": 1, "col": 2, "runs": ["plain"],
               "track": {"author": "Ann"}}),
    );
    let xml = main(&s);
    assert!(xml.contains(r#"<w:del w:id="3" w:author="Ann"><w:r><w:delText>b1</w:delText></w:r></w:del><w:ins w:id="4" w:author="Ann"><w:r><w:t>plain</w:t></w:r></w:ins>"#), "{xml}");
    // tracked text typed into an empty cell is an insertion
    commit(
        &mut s,
        json!({"op": "set_cell", "table": "t1", "row": 4, "col": 1, "text": "late", "track": {"author": "Ann"}}),
    );
    assert!(main(&s).contains(r#"<w:ins w:id="5" w:author="Ann"><w:r><w:rPr><w:sz w:val="30"/></w:rPr><w:t>late</w:t></w:r></w:ins>"#));
    assert_eq!(resolved_text(&main(&s), false)[1..3], ["b1", "Total: 9"]);
    verify_passes(&s);
    // runs cannot rewrite a paragraph that holds more than plain text
    let r = refused(
        &mut s,
        json!({"op": "set_cell", "table": "t1", "row": 1, "col": 3, "runs": ["x"]}),
    );
    assert_eq!(kind(&r), "unsupported_structure");
    assert!(
        r.why.contains("<w:del>") || r.why.contains("<w:ins>"),
        "{}",
        r.why
    );
}

fn merged_rows() -> Doc {
    doc(&tbl(
        &[1000, 2000],
        &[
            format!(
                r#"<w:tr w14:paraId="0A0A0A0A"><w:trPr><w:tblHeader/><w:trHeight w:val="400"/></w:trPr><w:tc><w:tcPr>{}<w:shd w:val="clear" w:fill="EEEEEE"/></w:tcPr><w:p w14:paraId="0B0B0B0B"><w:pPr><w:jc w:val="center"/></w:pPr><w:r><w:rPr><w:b/></w:rPr><w:t>H1</w:t></w:r></w:p></w:tc><w:tc><w:tcPr>{}</w:tcPr><w:p><w:r><w:rPr><w:b/></w:rPr><w:t>H2</w:t></w:r></w:p></w:tc></w:tr>"#,
                w(1000),
                w(2000)
            ),
            tr(
                "",
                &[
                    tc(&format!(r#"{}<w:vMerge w:val="restart"/>"#, w(1000)), "a"),
                    tc(&w(2000), "b"),
                ],
            ),
            tr(
                "",
                &[
                    tc(&format!("{}<w:vMerge/>", w(1000)), ""),
                    tc(&w(2000), "c"),
                ],
            ),
            tr("", &[tc(&w(1000), "d"), tc(&w(2000), "e")]),
        ],
    ))
}

#[test]
fn a_new_row_copies_a_row_and_keeps_merges_whole() {
    let mut s = merged_rows().session();
    // between the two rows of a vertical merge: the merge runs on through the new row
    let r = commit(
        &mut s,
        json!({"op": "insert_table_row", "table": "t1", "after": 2, "cells": [null, "x"]}),
    );
    assert_eq!(r.items[0].location, "t1/r3");
    assert_eq!(r.items[1].what, "row_numbers");
    assert_eq!(r.items[2].what, "paragraph_ids");
    assert_eq!(r.items[2].after, Some(json!("p7-p10")));
    assert_eq!(
        grid(&s, "t1"),
        [
            vec!["1 H1", "2 H2"],
            vec!["1^ a", "2 b"],
            vec!["1v ", "2 x"],
            vec!["1v ", "2 c"],
            vec!["1 d", "2 e"],
        ]
    );
    // appended, shaped like the header row: its formatting, not its header flag or its ids
    commit(
        &mut s,
        json!({"op": "insert_table_row", "table": "t1", "like": 1, "cells": ["F1", "F2"]}),
    );
    let xml = main(&s);
    assert!(xml.ends_with(&format!(
        r#"<w:tr><w:trPr><w:trHeight w:val="400"/></w:trPr><w:tc><w:tcPr>{}<w:shd w:val="clear" w:fill="EEEEEE"/></w:tcPr><w:p><w:pPr><w:jc w:val="center"/></w:pPr><w:r><w:rPr><w:b/></w:rPr><w:t>F1</w:t></w:r></w:p></w:tc><w:tc><w:tcPr>{}</w:tcPr><w:p><w:r><w:rPr><w:b/></w:rPr><w:t>F2</w:t></w:r></w:p></w:tc></w:tr></w:tbl><w:sectPr><w:pgSz w:w="12240" w:h="15840"/></w:sectPr></w:body></w:document>"#,
        w(1000),
        w(2000)
    )), "{xml}");
    // before the first row
    commit(
        &mut s,
        json!({"op": "insert_table_row", "table": "t1", "before": 1, "cells": ["top"]}),
    );
    assert_eq!(grid(&s, "t1")[0], ["1 top", "2 "]);
    assert_eq!(main(&s).matches("<w:tblHeader/>").count(), 1);
    verify_passes(&s);

    for (op, why) in [
        (
            json!({"op": "insert_table_row", "table": "t1", "cells": ["1", "2", "3"]}),
            "has 2 cell(s)",
        ),
        (
            json!({"op": "insert_table_row", "table": "t1", "after": 3, "cells": ["no"]}),
            "continues a vertically merged cell",
        ),
        (
            json!({"op": "insert_table_row", "table": "t1", "after": 3, "before": 2}),
            "not both",
        ),
        (
            json!({"op": "insert_table_row", "table": "t1", "after": 30}),
            "no row 30",
        ),
        (
            json!({"op": "insert_table_row", "table": "t1", "cells": "x"}),
            "list of cell texts",
        ),
    ] {
        let r = refused(&mut s, op.clone());
        assert!(r.why.contains(why), "{op}: {}", r.why);
    }

    // tracked: the row, its paragraph marks and its text are insertions
    let mut s = merged_rows().session();
    let r = commit(
        &mut s,
        json!({"op": "insert_table_row", "table": "t1", "after": 4, "cells": ["n1"],
               "track": {"author": "Ann"}}),
    );
    assert_eq!(r.items[0].what, "tracked_table_row");
    assert!(main(&s).ends_with(&format!(
        r#"<w:tr><w:trPr><w:ins w:id="1" w:author="Ann"/></w:trPr><w:tc><w:tcPr>{}</w:tcPr><w:p><w:pPr><w:rPr><w:ins w:id="2" w:author="Ann"/></w:rPr></w:pPr><w:ins w:id="3" w:author="Ann"><w:r><w:t>n1</w:t></w:r></w:ins></w:p></w:tc><w:tc><w:tcPr>{}</w:tcPr><w:p><w:pPr><w:rPr><w:ins w:id="4" w:author="Ann"/></w:rPr></w:pPr></w:p></w:tc></w:tr></w:tbl><w:sectPr><w:pgSz w:w="12240" w:h="15840"/></w:sectPr></w:body></w:document>"#,
        w(1000),
        w(2000)
    )), "{}", main(&s));
    verify_passes(&s);
}

#[test]
fn deleting_a_row_keeps_what_a_merged_cell_holds() {
    let mut s = merged_rows().session();
    // the merge of rows 2-3 starts in the deleted row: its content moves down,
    // and a merge of one row is no merge
    let r = commit(
        &mut s,
        json!({"op": "delete_table_row", "table": "t1", "row": 2}),
    );
    assert_eq!(r.items[0].before, Some(json!(["a", "b"])));
    assert_eq!(r.items[1].what, "merged_cell");
    assert_eq!(
        grid(&s, "t1"),
        [vec!["1 H1", "2 H2"], vec!["1 a", "2 c"], vec!["1 d", "2 e"]]
    );
    assert!(!main(&s).contains("vMerge"));
    verify_passes(&s);

    // a longer merge stays a merge; deleting its last row shortens it
    let three = |extra: &str| {
        doc(&tbl(
            &[1000, 2000],
            &[
                tr(
                    "",
                    &[
                        tc(&format!(r#"{}<w:vMerge w:val="restart"/>"#, w(1000)), "a"),
                        tc(&w(2000), "b"),
                    ],
                ),
                tr(
                    "",
                    &[tc(&format!("{}<w:vMerge/>", w(1000)), ""), tc(&w(2000), "c")],
                ),
                tr(
                    "",
                    &[
                        tc(&format!("{}<w:vMerge/>", w(1000)), ""),
                        format!("<w:tc><w:tcPr>{}</w:tcPr><w:p>{extra}<w:r><w:t>d</w:t></w:r></w:p></w:tc>", w(2000)),
                    ],
                ),
            ],
        ))
    };
    let mut s = three("").session();
    commit(
        &mut s,
        json!({"op": "delete_table_row", "table": "t1", "row": 1}),
    );
    assert_eq!(grid(&s, "t1"), [vec!["1^ a", "2 c"], vec!["1v ", "2 d"]]);
    commit(
        &mut s,
        json!({"op": "delete_table_row", "table": "t1", "row": 2}),
    );
    assert_eq!(grid(&s, "t1"), [vec!["1 a", "2 c"]]);
    verify_passes(&s);
    let r = refused(
        &mut s,
        json!({"op": "delete_table_row", "table": "t1", "row": 1}),
    );
    assert!(r.why.contains("only row"), "{}", r.why);

    // a row that anchors a comment goes only as a tracked deletion
    let mut s = three(r#"<w:commentRangeStart w:id="0"/>"#).session();
    let r = refused(
        &mut s,
        json!({"op": "delete_table_row", "table": "t1", "row": 3}),
    );
    assert_eq!(kind(&r), "unsupported_structure");
    assert!(r.why.contains("anchors a comment"), "{}", r.why);
    let r = commit(
        &mut s,
        json!({"op": "delete_table_row", "table": "t1", "row": 3, "track": {"author": "Ann"}}),
    );
    assert_eq!(r.items[0].what, "tracked_table_row_deletion");
    let xml = main(&s);
    assert!(
        xml.contains(r#"<w:tr><w:trPr><w:del w:id="1" w:author="Ann"/></w:trPr>"#),
        "{xml}"
    );
    assert!(
        xml.contains(
            r#"<w:del w:id="3" w:author="Ann"><w:r><w:delText>d</w:delText></w:r></w:del>"#
        ),
        "{xml}"
    );
    let r = refused(
        &mut s,
        json!({"op": "delete_table_row", "table": "t1", "row": 3, "track": {"author": "Ann"}}),
    );
    assert!(r.why.contains("already marked"), "{}", r.why);
}

fn spans_table() -> Doc {
    doc(&tbl(
        &[1000, 2000, 3000],
        &[
            tr(
                "",
                &[
                    tc(&w(1000), "a1"),
                    tc(&format!(r#"{}<w:gridSpan w:val="2"/>"#, w(5000)), "wide"),
                ],
            ),
            tr(
                r#"<w:gridBefore w:val="1"/><w:wBefore w:w="1000" w:type="dxa"/>"#,
                &[tc(&w(2000), "b2"), tc(&w(3000), "c2")],
            ),
            tr(
                "",
                &[tc(&w(1000), "a3"), tc(&w(2000), "b3"), tc(&w(3000), "c3")],
            ),
        ],
    ))
}

#[test]
fn columns_are_inserted_and_deleted_on_the_grid() {
    let mut s = spans_table().session();
    // between columns 2 and 3: the span of row 1 covers the place and is widened
    let r = commit(
        &mut s,
        json!({"op": "insert_table_column", "table": "t1", "after": 2, "cells": [null, "n2", "n3"]}),
    );
    assert_eq!(r.items[0].after.as_ref().unwrap()["col"], 3);
    assert_eq!(r.items[0].after.as_ref().unwrap()["width"], 2000);
    assert_eq!(r.items[1].what, "spans_widened");
    assert_eq!(
        grid(&s, "t1"),
        [
            vec!["1 a1", "2+3 wide"],
            vec!["before 1", "2 b2", "3 n2", "4 c2"],
            vec!["1 a3", "2 b3", "3 n3", "4 c3"],
        ]
    );
    let xml = main(&s);
    assert!(xml.contains(r#"<w:tblW w:w="8000" w:type="dxa"/></w:tblPr><w:tblGrid><w:gridCol w:w="1000"/><w:gridCol w:w="2000"/><w:gridCol w:w="2000"/><w:gridCol w:w="3000"/></w:tblGrid>"#), "{xml}");
    assert!(xml.contains(r#"<w:tcW w:w="7000" w:type="dxa"/><w:gridSpan w:val="3"/>"#));
    verify_passes(&s);
    // before column 1, with a width: the gap of row 2 grows, the others get a cell
    commit(
        &mut s,
        json!({"op": "insert_table_column", "table": "t1", "before": 1, "width": 500, "cells": ["z1"]}),
    );
    assert_eq!(
        grid(&s, "t1"),
        [
            vec!["1 z1", "2 a1", "3+3 wide"],
            vec!["before 2", "3 b2", "4 n2", "5 c2"],
            vec!["1 ", "2 a3", "3 b3", "4 n3", "5 c3"],
        ]
    );
    let xml = main(&s);
    assert!(
        xml.contains(r#"<w:gridBefore w:val="2"/><w:wBefore w:w="1500" w:type="dxa"/>"#),
        "{xml}"
    );
    assert!(xml.contains(r#"<w:tblGrid><w:gridCol w:w="500"/><w:gridCol w:w="1000"/>"#));
    // appended
    commit(&mut s, json!({"op": "insert_table_column", "table": "t1"}));
    assert_eq!(grid(&s, "t1")[2].len(), 6);
    verify_passes(&s);
    for (op, why) in [
        (
            json!({"op": "insert_table_column", "table": "t1", "after": 4, "cells": ["x"]}),
            "gets no cell of its own",
        ),
        (
            json!({"op": "insert_table_column", "table": "t1", "after": 9}),
            "no column 9",
        ),
        (
            json!({"op": "insert_table_column", "table": "t1", "width": "wide"}),
            "twentieths of a point",
        ),
    ] {
        let r = refused(&mut s, op.clone());
        assert!(r.why.contains(why), "{op}: {}", r.why);
    }

    // deleting: cells of the column go, spans and gaps over it get narrower
    let mut s = spans_table().session();
    let r = commit(
        &mut s,
        json!({"op": "delete_table_column", "table": "t1", "col": 3}),
    );
    assert_eq!(
        r.items[0].before,
        Some(json!({"col": 3, "cells": [null, "c2", "c3"]}))
    );
    assert_eq!(
        grid(&s, "t1"),
        [
            vec!["1 a1", "2 wide"],
            vec!["before 1", "2 b2"],
            vec!["1 a3", "2 b3"]
        ]
    );
    let xml = main(&s);
    assert!(!xml.contains("gridSpan"), "{xml}");
    assert!(xml.contains(r#"<w:tblW w:w="3000" w:type="dxa"/></w:tblPr><w:tblGrid><w:gridCol w:w="1000"/><w:gridCol w:w="2000"/></w:tblGrid>"#), "{xml}");
    commit(
        &mut s,
        json!({"op": "delete_table_column", "table": "t1", "col": 1}),
    );
    assert_eq!(grid(&s, "t1"), [vec!["1 wide"], vec!["1 b2"], vec!["1 b3"]]);
    assert!(!main(&s).contains("gridBefore") && !main(&s).contains("wBefore"));
    verify_passes(&s);
    let r = refused(
        &mut s,
        json!({"op": "delete_table_column", "table": "t1", "col": 1}),
    );
    assert!(r.why.contains("only grid column"), "{}", r.why);

    // a row whose only cell is in the column would be left empty
    let mut s = doc(&tbl(
        &[1000, 2000],
        &[
            tr("", &[tc(&w(1000), "a"), tc(&w(2000), "b")]),
            tr(r#"<w:gridAfter w:val="1"/>"#, &[tc(&w(1000), "only")]),
        ],
    ))
    .session();
    let r = refused(
        &mut s,
        json!({"op": "delete_table_column", "table": "t1", "col": 1}),
    );
    assert!(r.why.contains("without cells"), "{}", r.why);
    commit(
        &mut s,
        json!({"op": "delete_table_column", "table": "t1", "col": 2}),
    );
    assert_eq!(grid(&s, "t1"), [vec!["1 a"], vec!["1 only"]]);
    assert!(!main(&s).contains("gridAfter"));
    verify_passes(&s);
}

fn plain_table() -> Doc {
    let rows: Vec<String> = (1..=3)
        .map(|r| {
            tr(
                "",
                &(1..=3)
                    .map(|c| tc(&w(1000 * c), &format!("r{r}c{c}")))
                    .collect::<Vec<_>>(),
            )
        })
        .collect();
    doc(&tbl(&[1000, 2000, 3000], &rows))
}

#[test]
fn cells_merge_into_one_and_split_again() {
    let mut s = plain_table().session();
    let r = commit(
        &mut s,
        json!({"op": "merge_cells", "table": "t1", "row": 1, "col": 1, "to_row": 2, "to_col": 2}),
    );
    assert_eq!(r.items[0].location, "t1/r1/c1");
    assert_eq!(
        r.items[0].before,
        Some(json!(["r1c1", "r1c2", "r2c1", "r2c2"]))
    );
    assert_eq!(
        grid(&s, "t1"),
        [
            vec!["1+2^ r1c1/r1c2/r2c1/r2c2", "3 r1c3"],
            vec!["1+2v ", "3 r2c3"],
            vec!["1 r3c1", "2 r3c2", "3 r3c3"],
        ]
    );
    let xml = main(&s);
    assert!(xml.contains(r#"<w:tc><w:tcPr><w:tcW w:w="3000" w:type="dxa"/><w:gridSpan w:val="2"/><w:vMerge w:val="restart"/></w:tcPr>"#), "{xml}");
    assert!(xml.contains(r#"<w:tc><w:tcPr><w:tcW w:w="3000" w:type="dxa"/><w:gridSpan w:val="2"/><w:vMerge/></w:tcPr><w:p/></w:tc>"#), "{xml}");
    verify_passes(&s);
    // the same range again is one cell already
    let r = refused(
        &mut s,
        json!({"op": "merge_cells", "table": "t1", "row": 2, "col": 2, "to_row": 1, "to_col": 1}),
    );
    assert!(r.why.contains("one cell already"), "{}", r.why);
    // a range that cuts through the merged cell: the refusal offers the whole cells around it
    let r = refused(
        &mut s,
        json!({"op": "merge_cells", "table": "t1", "row": 2, "col": 2, "to_row": 3, "to_col": 3}),
    );
    assert_eq!(kind(&r), "unsupported_structure");
    assert_eq!(
        options(&r)[0],
        json!({"op": "merge_cells", "table": "t1", "row": 1, "col": 1, "to_row": 3, "to_col": 3})
    );
    // splitting the merged cell, named by any place it covers, undoes the merge
    let r = commit(
        &mut s,
        json!({"op": "split_cell", "table": "t1", "row": 2, "col": 2}),
    );
    assert_eq!(r.items[0].before, Some(json!({"cols": 2, "rows": 2})));
    assert_eq!(
        grid(&s, "t1"),
        [
            vec!["1 r1c1/r1c2/r2c1/r2c2", "2 ", "3 r1c3"],
            vec!["1 ", "2 ", "3 r2c3"],
            vec!["1 r3c1", "2 r3c2", "3 r3c3"],
        ]
    );
    let xml = main(&s);
    assert!(
        !xml.contains("vMerge") && !xml.contains("gridSpan"),
        "{xml}"
    );
    assert!(
        xml.contains(
            r#"</w:p></w:tc><w:tc><w:tcPr><w:tcW w:w="2000" w:type="dxa"/></w:tcPr><w:p/></w:tc>"#
        ),
        "{xml}"
    );
    verify_passes(&s);
    // merging everything and a single row
    commit(
        &mut s,
        json!([
            {"op": "merge_cells", "table": "t1", "row": 3, "col": 1, "to_row": 3, "to_col": 3},
            {"op": "merge_cells", "table": "t1", "row": 1, "col": 1, "to_row": 3, "to_col": 3},
        ]),
    );
    assert_eq!(grid(&s, "t1")[0].len(), 1);
    assert_eq!(grid(&s, "t1")[2], ["1+3v "]);
    verify_passes(&s);

    // dividing one cell into columns: the grid grows, the other rows span the new columns
    let mut s = plain_table().session();
    let r = refused(
        &mut s,
        json!({"op": "split_cell", "table": "t1", "row": 2, "col": 2}),
    );
    assert_eq!(kind(&r), "invalid_op");
    assert_eq!(options(&r)[0]["cols"], 2);
    commit(
        &mut s,
        json!({"op": "split_cell", "table": "t1", "row": 2, "col": 2, "cols": 3}),
    );
    assert_eq!(
        grid(&s, "t1"),
        [
            vec!["1 r1c1", "2+3 r1c2", "5 r1c3"],
            vec!["1 r2c1", "2 r2c2", "3 ", "4 ", "5 r2c3"],
            vec!["1 r3c1", "2+3 r3c2", "5 r3c3"],
        ]
    );
    let xml = main(&s);
    assert!(xml.contains(r#"<w:tblW w:w="6000" w:type="dxa"/></w:tblPr><w:tblGrid><w:gridCol w:w="1000"/><w:gridCol w:w="666"/><w:gridCol w:w="666"/><w:gridCol w:w="668"/><w:gridCol w:w="3000"/></w:tblGrid>"#), "{xml}");
    verify_passes(&s);
    let r = refused(
        &mut s,
        json!({"op": "split_cell", "table": "t1", "row": 1, "col": 3, "cols": 2}),
    );
    assert!(r.why.contains("merged over 3 column(s)"), "{}", r.why);
    // a gap in the range is not a block of cells
    let mut s = spans_table().session();
    let r = refused(
        &mut s,
        json!({"op": "merge_cells", "table": "t1", "row": 2, "col": 1, "to_row": 3, "to_col": 2}),
    );
    assert!(r.why.contains("leaves it empty"), "{}", r.why);
}

#[test]
fn verify_names_tables_whose_rows_or_merges_are_broken() {
    let broken = doc(&format!(
        "{}{}{}",
        // a row that stops short of the grid
        tbl(
            &[1000, 2000],
            &[
                tr("", &[tc("", "a"), tc("", "b")]),
                tr("", &[tc("", "short")])
            ]
        ),
        // a continued merge nothing starts
        tbl(
            &[1000, 2000],
            &[
                tr("", &[tc("", "a"), tc("", "b")]),
                tr("", &[tc("<w:vMerge/>", ""), tc("", "d")])
            ]
        ),
        p("x")
    ));
    let s = broken.session();
    assert_eq!(check_status(&s, "docx.table_grid"), "fail");
    assert_eq!(check_status(&s, "docx.table_merges"), "fail");
    let report = checks(&s);
    let text = report.to_string();
    assert!(
        text.contains("body/t1: its rows do not all cover"),
        "{text}"
    );
    assert!(
        text.contains("body/t2: a cell continues a vertical merge"),
        "{text}"
    );
    // what was broken before an edit is a warning after it, not a failure
    let mut s = broken.session();
    commit(
        &mut s,
        json!({"op": "replace_text", "target": {"text": "x"}, "with": "y"}),
    );
    assert_eq!(check_status(&s, "docx.table_grid"), "warn");
    assert!(s.verify().unwrap().passed);
    assert_eq!(
        check_status(&plain_table().session(), "docx.table_grid"),
        "pass"
    );
}

// ---------------------------------------------------------------- lists

fn lvl(i: u32, fmt: &str, text: &str, more: &str) -> String {
    format!(
        r#"<w:lvl w:ilvl="{i}"><w:start w:val="1"/><w:numFmt w:val="{fmt}"/>{more}<w:lvlText w:val="{text}"/></w:lvl>"#
    )
}

fn numbering_xml() -> String {
    format!(
        r#"{XML}<w:numbering {NS}><w:abstractNum w:abstractNumId="0">{}{}{}</w:abstractNum><w:abstractNum w:abstractNumId="1">{}</w:abstractNum><w:num w:numId="1"><w:abstractNumId w:val="0"/></w:num><w:num w:numId="2"><w:abstractNumId w:val="1"/></w:num><w:num w:numId="3"><w:abstractNumId w:val="0"/><w:lvlOverride w:ilvl="0"><w:startOverride w:val="5"/></w:lvlOverride></w:num></w:numbering>"#,
        lvl(0, "decimal", "%1.", ""),
        lvl(1, "lowerLetter", "(%2)", r#"<w:pStyle w:val="Sub"/>"#),
        lvl(2, "lowerRoman", "%1.%2.%3", ""),
        lvl(0, "bullet", "\u{f0b7}", ""),
    )
}

fn item(num: u32, level: u32, text: &str) -> String {
    format!(
        r#"<w:p><w:pPr><w:numPr><w:ilvl w:val="{level}"/><w:numId w:val="{num}"/></w:numPr></w:pPr><w:r><w:t>{text}</w:t></w:r></w:p>"#
    )
}

fn list_doc() -> Doc {
    doc(&[
        item(1, 0, "one"),
        item(1, 0, "two"),
        item(1, 1, "sub"),
        item(1, 1, "sub2"),
        item(1, 2, "deep"),
        item(1, 0, "three"),
        item(1, 1, "sub again"),
        p("Plain."),
        item(2, 0, "bullet"),
        item(1, 0, "four"),
        r#"<w:p><w:pPr><w:pStyle w:val="Sub"/></w:pPr><w:r><w:t>styled</w:t></w:r></w:p>"#.to_string(),
        r#"<w:p><w:pPr><w:pStyle w:val="Sub"/><w:numPr><w:numId w:val="0"/></w:numPr></w:pPr><w:r><w:t>switched off</w:t></w:r></w:p>"#.to_string(),
        p("1. typed"),
    ]
    .concat())
    .part("numbering.xml", "numbering", &numbering_xml())
    .part("styles.xml", "styles", &format!(
        r#"{XML}<w:styles {NS}><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style><w:style w:type="paragraph" w:styleId="Sub"><w:name w:val="Sub"/><w:pPr><w:numPr><w:numId w:val="1"/></w:numPr></w:pPr></w:style></w:styles>"#
    ))
}

fn labels(s: &Session) -> Vec<String> {
    read(s, "body")["paragraphs"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| {
            format!(
                "{} {}",
                p["label"].as_str().unwrap_or("-"),
                p["text"].as_str().unwrap()
            )
        })
        .collect()
}

#[test]
fn reads_show_the_label_word_shows() {
    let s = list_doc().session();
    assert_eq!(
        labels(&s),
        [
            "1. one",
            "2. two",
            "(a) sub",
            "(b) sub2",
            "2.b.i deep",
            "3. three",
            "(a) sub again",
            "- Plain.",
            "\u{2022} bullet",
            "4. four",
            // the style names the list, the list's level that names the style gives the level
            "(a) styled",
            "- switched off",
            "- 1. typed",
        ]
    );
    let p = &read(&s, "p11")["paragraphs"][0];
    assert_eq!((&p["list"], &p["label"]), (&json!("1/1"), &json!("(a)")));
    let lists = read(&s, "numbering");
    assert_eq!(lists["total"], 2);
    let first = &lists["numbering"][0];
    assert_eq!(
        (
            &first["numId"],
            &first["paragraphs"],
            &first["first_label"],
            &first["last_label"]
        ),
        (&json!("1"), &json!(9), &json!("1."), &json!("(a)"))
    );
    assert_eq!(first["levels"], json!([0, 1, 2]));
    assert_eq!(
        first["used"][1],
        json!({"level": 1, "format": "lowerLetter", "start": 1, "pattern": "(%2)"})
    );
    assert_eq!(lists["numbering"][1]["format"], "bullet");
    verify_passes(&s);
    // a list no w:num defines
    let s = doc(&item(9, 0, "lost"))
        .part("numbering.xml", "numbering", &numbering_xml())
        .session();
    assert_eq!(check_status(&s, "docx.numbering"), "fail");
    assert!(checks(&s)
        .to_string()
        .contains("list 9 (w:numId) has no w:num"));
    assert_eq!(
        read(&s, "numbering")["numbering"][0]["problem"],
        "the numbering part does not define this list"
    );
}

#[test]
fn numbering_restarts_and_continues_from_a_paragraph() {
    let mut s = list_doc().session();
    let r = commit(
        &mut s,
        json!({"op": "restart_numbering", "target": {"text": "three"}}),
    );
    assert_eq!(r.items[0].what, "numbering_restart");
    assert_eq!(r.items[0].before, Some(json!({"label": "3.", "list": "1"})));
    assert_eq!(r.items[0].after.as_ref().unwrap()["label"], "1.");
    assert_eq!(r.items[0].after.as_ref().unwrap()["list"], "4");
    // the item and the rest of its list moved; the items before it did not
    assert_eq!(r.items[1].what, "list_membership");
    assert_eq!(
        labels(&s)[..11],
        [
            "1. one",
            "2. two",
            "(a) sub",
            "(b) sub2",
            "2.b.i deep",
            "1. three",
            "(a) sub again",
            "- Plain.",
            "\u{2022} bullet",
            "2. four",
            "(a) styled",
        ]
    );
    let numbering = part(&s, "word/numbering.xml");
    assert!(numbering.ends_with(r#"<w:num w:numId="3"><w:abstractNumId w:val="0"/><w:lvlOverride w:ilvl="0"><w:startOverride w:val="5"/></w:lvlOverride></w:num><w:num w:numId="4"><w:abstractNumId w:val="0"/><w:lvlOverride w:ilvl="0"><w:startOverride w:val="1"/></w:lvlOverride></w:num></w:numbering>"#), "{numbering}");
    // the paragraph styled into the list gets the new list directly, at its level
    assert!(main(&s).contains(r#"<w:p><w:pPr><w:pStyle w:val="Sub"/><w:numPr><w:ilvl w:val="1"/><w:numId w:val="4"/></w:numPr></w:pPr><w:r><w:t>styled</w:t></w:r></w:p>"#), "{}", main(&s));
    verify_passes(&s);

    // a sub-level restarts at another number; continue puts the list back together
    commit(
        &mut s,
        json!({"op": "restart_numbering", "target": {"text": "sub2"}, "start": 7}),
    );
    assert_eq!(labels(&s)[2..5], ["(a) sub", "(g) sub2", "2.g.i deep"]);
    let r = commit(
        &mut s,
        json!({"op": "continue_numbering", "target": {"text": "three"}, "from": {"text": "two"}}),
    );
    assert_eq!(r.items[0].after.as_ref().unwrap()["label"], "3.");
    assert_eq!(labels(&s)[5], "3. three");
    assert_eq!(labels(&s)[9], "4. four");
    verify_passes(&s);

    // set_list_level moves one item
    let r = commit(
        &mut s,
        json!({"op": "set_list_level", "target": {"text": "four"}, "level": 1}),
    );
    assert_eq!(r.items[0].after, Some(json!({"level": 1, "label": "(b)"})));
    for (op, why) in [
        (
            json!({"op": "restart_numbering", "target": {"text": "Plain."}}),
            "not an automatic list item",
        ),
        (
            json!({"op": "restart_numbering", "target": {"text": "1. typed"}}),
            "typed text",
        ),
        (
            json!({"op": "restart_numbering", "target": {"text": "switched off"}}),
            "not an automatic list item",
        ),
        (
            json!({"op": "restart_numbering", "target": {"text": "bullet"}}),
            "bullets have no number",
        ),
        (
            json!({"op": "restart_numbering", "target": {"text": "two"}, "start": -1}),
            "from 0 to 32767",
        ),
        (
            json!({"op": "set_list_level", "target": {"text": "two"}, "level": 0}),
            "already at level 0",
        ),
        (
            json!({"op": "set_list_level", "target": {"text": "two"}, "level": 6}),
            "no level 6",
        ),
        (
            json!({"op": "set_list_level", "target": {"text": "two"}, "level": "deeper"}),
            "from 0 (top level) to 8",
        ),
        (
            json!({"op": "continue_numbering", "target": {"text": "one"}}),
            "no list to continue",
        ),
        (
            json!({"op": "continue_numbering", "target": {"text": "two"}, "from": {"text": "one"}}),
            "already belongs to the same list",
        ),
    ] {
        let r = refused(&mut s, op.clone());
        assert!(r.why.contains(why), "{op}: {}", r.why);
    }

    // continue without "from": the nearest numbered item of another list before it
    let mut s = doc(&[
        item(1, 0, "a"),
        item(1, 0, "b"),
        p("Break."),
        item(3, 0, "c"),
        item(3, 0, "d"),
    ]
    .concat())
    .part("numbering.xml", "numbering", &numbering_xml())
    .session();
    assert_eq!(labels(&s), ["1. a", "2. b", "- Break.", "5. c", "6. d"]);
    commit(
        &mut s,
        json!({"op": "continue_numbering", "target": {"text": "c"}}),
    );
    assert_eq!(labels(&s), ["1. a", "2. b", "- Break.", "3. c", "4. d"]);

    // tracked: the old numbering is kept as the paragraph's change record
    let r = commit(
        &mut s,
        json!({"op": "restart_numbering", "target": {"text": "d"}, "track": {"author": "Ann"}}),
    );
    assert_eq!(r.items[0].after.as_ref().unwrap()["revisions"], json!([1]));
    assert!(main(&s).contains(r#"<w:p><w:pPr><w:numPr><w:ilvl w:val="0"/><w:numId w:val="4"/></w:numPr><w:pPrChange w:id="1" w:author="Ann"><w:pPr><w:numPr><w:ilvl w:val="0"/><w:numId w:val="1"/></w:numPr></w:pPr></w:pPrChange></w:pPr><w:r><w:t>d</w:t></w:r></w:p>"#), "{}", main(&s));
    assert_eq!(labels(&s)[3..], ["3. c", "1. d"]);
    verify_passes(&s);
}

// ---------------------------------------------------------------- content controls

fn sdt(pr: &str, content: &str) -> String {
    format!("<w:sdt><w:sdtPr>{pr}</w:sdtPr><w:sdtContent>{content}</w:sdtContent></w:sdt>")
}

fn run(text: &str) -> String {
    format!("<w:r><w:t>{text}</w:t></w:r>")
}

fn tag(t: &str, id: u32) -> String {
    format!(r#"<w:tag w:val="{t}"/><w:id w:val="{id}"/>"#)
}

fn form() -> Doc {
    let inline = |pr: String, content: String| format!("<w:p>{}</w:p>", sdt(&pr, &content));
    doc(&[
        inline(
            format!(r#"<w:alias w:val="Client"/>{}<w:text/>"#, tag("client", 1)),
            r#"<w:r><w:rPr><w:b/></w:rPr><w:t>old</w:t></w:r><w:r><w:t xml:space="preserve"> name</w:t></w:r>"#.into(),
        ),
        inline(
            format!(r#"<w:rPr><w:i/></w:rPr>{}<w:showingPlcHdr/><w:text/>"#, tag("status", 2)),
            r#"<w:r><w:rPr><w:rStyle w:val="PlaceholderText"/></w:rPr><w:t>Click here.</w:t></w:r>"#.into(),
        ),
        inline(
            format!(r#"{}<w14:checkbox><w14:checked w14:val="0"/><w14:checkedState w14:val="2611" w14:font="Segoe UI Symbol"/><w14:uncheckedState w14:val="2610" w14:font="Segoe UI Symbol"/></w14:checkbox>"#, tag("accept", 3)),
            run("\u{2610}"),
        ),
        inline(
            format!(r#"{}<w:dropDownList w:lastValue="NY"><w:listItem w:displayText="California" w:value="CA"/><w:listItem w:displayText="New York" w:value="NY"/></w:dropDownList>"#, tag("state", 4)),
            run("New York"),
        ),
        inline(
            format!(r#"{}<w:comboBox w:lastValue="SEA"><w:listItem w:displayText="Seattle" w:value="SEA"/></w:comboBox>"#, tag("city", 5)),
            run("Seattle"),
        ),
        inline(
            format!(r#"{}<w:date w:fullDate="2020-01-01T00:00:00Z"><w:dateFormat w:val="dd/MM/yyyy"/><w:lid w:val="en-GB"/></w:date>"#, tag("signed", 6)),
            run("01/01/2020"),
        ),
        inline(
            format!(r#"{}<w:date><w:dateFormat w:val="d. MMMM yyyy"/><w:lid w:val="de-DE"/></w:date>"#, tag("datum", 7)),
            run("1. Januar 2020"),
        ),
        inline(
            format!(r#"{}<w:lock w:val="contentLocked"/><w:text/>"#, tag("locked", 8)),
            run("fixed"),
        ),
        inline(
            format!(r#"{}<w:lock w:val="sdtLocked"/><w:text/>"#, tag("kept", 9)),
            run("editable"),
        ),
        // block level, rich text, two paragraphs
        sdt(
            &tag("notes", 10),
            r#"<w:p><w:pPr><w:jc w:val="both"/></w:pPr><w:r><w:rPr><w:sz w:val="28"/></w:rPr><w:t>first</w:t></w:r></w:p><w:p><w:r><w:t>second</w:t></w:r></w:p>"#,
        ),
        inline(tag("outer", 11), sdt(&format!("{}<w:text/>", tag("inner", 12)), &run("nested"))),
        inline(
            format!(r#"{}<w14:checkbox/>"#, tag("plain-box", 13)),
            run("\u{2610}"),
        ),
        inline(r#"<w:alias w:val="Twin"/><w:tag w:val="twin"/><w:id w:val="14"/><w:text w:multiLine="1"/>"#.to_string(), run("t1")),
        inline(r#"<w:alias w:val="Twin"/><w:tag w:val="twin"/><w:id w:val="15"/><w:text/>"#.to_string(), run("t2")),
    ]
    .concat())
}

fn control<'a>(list: &'a Value, tag: &str) -> &'a Value {
    list["controls"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["tag"] == tag)
        .unwrap_or_else(|| panic!("no control {tag}"))
}

#[test]
fn controls_are_filled_by_their_type() {
    let mut s = form().session();
    let before = read(&s, "controls");
    assert_eq!(
        control(&before, "state"),
        &json!({"at": "body/p4", "tag": "state", "id": "4", "type": "drop_down", "text": "New York", "value": "NY",
                "choices": [{"text": "California", "value": "CA"}, {"text": "New York", "value": "NY"}]})
    );
    assert_eq!(control(&before, "locked")["lock"], "contentLocked");
    assert_eq!(control(&before, "status")["filled"], false);
    assert_eq!(control(&before, "signed")["date_format"], "dd/MM/yyyy");
    assert_eq!(control(&before, "accept")["value"], false);

    let r = commit(
        &mut s,
        json!([
            {"op": "fill_control", "tag": "client", "value": "Northwind"},
            {"op": "fill_control", "tag": "status", "value": "Ready"},
            {"op": "fill_control", "tag": "accept", "value": true},
            {"op": "fill_control", "tag": "state", "value": "CA"},
            {"op": "fill_control", "tag": "city", "value": "Portland"},
            {"op": "fill_control", "tag": "signed", "value": "2027-02-03"},
            {"op": "fill_control", "tag": "datum", "value": "2027-02-03", "display": "3. Februar 2027"},
            {"op": "fill_control", "tag": "kept", "value": "changed"},
            {"op": "fill_control", "tag": "notes", "value": "only"},
            {"op": "fill_control", "tag": "inner", "value": "deep"},
            {"op": "fill_control", "tag": "plain-box", "value": true},
            {"op": "fill_control", "control_id": "14", "value": "line 1\nline 2"},
        ]),
    );
    assert_eq!(r.items[0].location, "body/p1");
    assert_eq!(r.items[0].before, Some(json!("old name")));
    assert_eq!(
        r.items[1].after.as_ref().unwrap()["placeholder_cleared"],
        true
    );
    assert_eq!(r.items[3].after.as_ref().unwrap()["value"], "CA");
    assert_eq!(
        r.items[5].after.as_ref().unwrap()["value"],
        "2027-02-03T00:00:00Z"
    );
    let xml = main(&s);
    for expected in [
        // the first run's formatting, the control's own properties untouched
        r#"<w:sdtPr><w:alias w:val="Client"/><w:tag w:val="client"/><w:id w:val="1"/><w:text/></w:sdtPr><w:sdtContent><w:r><w:rPr><w:b/></w:rPr><w:t>Northwind</w:t></w:r></w:sdtContent>"#,
        // placeholder: flag and placeholder style gone, the control's run properties used
        r#"<w:sdtPr><w:rPr><w:i/></w:rPr><w:tag w:val="status"/><w:id w:val="2"/><w:text/></w:sdtPr><w:sdtContent><w:r><w:rPr><w:i/></w:rPr><w:t>Ready</w:t></w:r></w:sdtContent>"#,
        // checkbox: state, glyph and the glyph's font
        r#"<w14:checkbox><w14:checked w14:val="1"/><w14:checkedState w14:val="2611" w14:font="Segoe UI Symbol"/><w14:uncheckedState w14:val="2610" w14:font="Segoe UI Symbol"/></w14:checkbox></w:sdtPr><w:sdtContent><w:r><w:rPr><w:rFonts w:ascii="Segoe UI Symbol" w:hAnsi="Segoe UI Symbol" w:eastAsia="Segoe UI Symbol" w:cs="Segoe UI Symbol"/></w:rPr><w:t>☑</w:t></w:r></w:sdtContent>"#,
        // drop-down: chosen by value, shown by text, items kept
        r#"<w:dropDownList w:lastValue="CA"><w:listItem w:displayText="California" w:value="CA"/><w:listItem w:displayText="New York" w:value="NY"/></w:dropDownList></w:sdtPr><w:sdtContent><w:r><w:t>California</w:t></w:r></w:sdtContent>"#,
        // combo box: free text is no choice, so no stored choice remains
        r#"<w:comboBox><w:listItem w:displayText="Seattle" w:value="SEA"/></w:comboBox></w:sdtPr><w:sdtContent><w:r><w:t>Portland</w:t></w:r></w:sdtContent>"#,
        // date: stored in full, shown in the control's format
        r#"<w:date w:fullDate="2027-02-03T00:00:00Z"><w:dateFormat w:val="dd/MM/yyyy"/><w:lid w:val="en-GB"/></w:date></w:sdtPr><w:sdtContent><w:r><w:t>03/02/2027</w:t></w:r></w:sdtContent>"#,
        r#"<w:date w:fullDate="2027-02-03T00:00:00Z"><w:dateFormat w:val="d. MMMM yyyy"/><w:lid w:val="de-DE"/></w:date></w:sdtPr><w:sdtContent><w:r><w:t>3. Februar 2027</w:t></w:r></w:sdtContent>"#,
        r#"<w:lock w:val="sdtLocked"/><w:text/></w:sdtPr><w:sdtContent><w:r><w:t>changed</w:t></w:r></w:sdtContent>"#,
        // block level: one paragraph with its formatting, the other paragraphs go
        r#"<w:sdtContent><w:p><w:pPr><w:jc w:val="both"/></w:pPr><w:r><w:rPr><w:sz w:val="28"/></w:rPr><w:t>only</w:t></w:r></w:p></w:sdtContent>"#,
        r#"<w:sdtContent><w:r><w:t>deep</w:t></w:r></w:sdtContent></w:sdt></w:sdtContent>"#,
        // a checkbox that names no glyphs uses Word's
        r#"<w14:checkbox><w14:checked w14:val="1"/></w14:checkbox></w:sdtPr><w:sdtContent><w:r><w:rPr><w:rFonts w:ascii="MS Gothic" w:hAnsi="MS Gothic" w:eastAsia="MS Gothic" w:cs="MS Gothic"/></w:rPr><w:t>☒</w:t></w:r></w:sdtContent>"#,
        r#"<w:text w:multiLine="1"/></w:sdtPr><w:sdtContent><w:r><w:t>line 1</w:t><w:br/><w:t>line 2</w:t></w:r></w:sdtContent>"#,
    ] {
        assert!(xml.contains(expected), "missing {expected}\n{xml}");
    }
    assert!(!xml.contains("showingPlcHdr") && !xml.contains("PlaceholderText"));
    let after = read(&s, "controls");
    assert_eq!(control(&after, "accept")["value"], true);
    assert_eq!(control(&after, "signed")["text"], "03/02/2027");
    assert_eq!(control(&after, "state")["value"], "CA");
    verify_passes(&s);
    // unchecking writes the other glyph; a drop-down choice by its text, whatever its case
    commit(
        &mut s,
        json!([
            {"op": "fill_control", "tag": "accept", "value": false},
            {"op": "fill_control", "tag": "state", "value": "new york"},
            {"op": "fill_control", "tag": "city", "value": "Seattle"},
        ]),
    );
    let xml = main(&s);
    assert!(xml.contains(r#"<w14:checked w14:val="0"/>"#) && xml.contains("<w:t>☐</w:t>"));
    assert!(xml.contains(r#"<w:dropDownList w:lastValue="NY">"#));
    assert!(xml.contains(r#"<w:comboBox w:lastValue="SEA">"#));
    verify_passes(&s);
}

#[test]
fn controls_that_cannot_be_filled_are_refused_with_the_reason() {
    let mut s = form().session();
    // a content lock is honoured, and can be acknowledged
    let r = refused(
        &mut s,
        json!({"op": "fill_control", "tag": "locked", "value": "x"}),
    );
    assert_eq!(kind(&r), "protected_content");
    assert!(r.why.contains("contentLocked"), "{}", r.why);
    commit(&mut s, options(&r)[0].clone());
    assert!(main(&s).contains(
        r#"<w:lock w:val="contentLocked"/><w:text/></w:sdtPr><w:sdtContent><w:r><w:t>x</w:t></w:r>"#
    ));
    // a drop-down takes only its choices: each is offered
    let r = refused(
        &mut s,
        json!({"op": "fill_control", "tag": "state", "value": "Texas"}),
    );
    assert_eq!(kind(&r), "invalid_op");
    assert_eq!(
        options(&r),
        [
            json!({"op": "fill_control", "tag": "state", "value": "California"}),
            json!({"op": "fill_control", "tag": "state", "value": "New York"})
        ]
    );
    // a name two controls share: each is offered by what only it has
    let r = refused(
        &mut s,
        json!({"op": "fill_control", "tag": "twin", "value": "x"}),
    );
    assert_eq!(kind(&r), "ambiguous_target");
    assert_eq!(
        options(&r),
        [
            json!({"op": "fill_control", "control_id": "14", "value": "x"}),
            json!({"op": "fill_control", "control_id": "15", "value": "x"})
        ]
    );
    let r = refused(
        &mut s,
        json!({"op": "fill_control", "title": "client", "value": "x"}),
    );
    assert_eq!(kind(&r), "target_not_found");
    assert_eq!(
        options(&r)[0],
        json!({"op": "fill_control", "tag": "client", "value": "x"})
    );
    for (op, why) in [
        (
            json!({"op": "fill_control", "tag": "outer", "value": "x"}),
            "holds another control (tag 'inner'",
        ),
        (
            json!({"op": "fill_control", "tag": "accept", "value": "yes"}),
            "true (checked) or false (unchecked)",
        ),
        (
            json!({"op": "fill_control", "tag": "signed", "value": "3 Feb 2027"}),
            "YYYY-MM-DD",
        ),
        (
            json!({"op": "fill_control", "tag": "signed", "value": "2027-02-30"}),
            "YYYY-MM-DD",
        ),
        (
            json!({"op": "fill_control", "tag": "datum", "value": "2027-02-03"}),
            "\"display\"",
        ),
        (
            json!({"op": "fill_control", "tag": "client", "value": "a\nb"}),
            "single-line",
        ),
        (
            json!({"op": "fill_control", "tag": "client", "value": 7}),
            "must be a string",
        ),
        (
            json!({"op": "fill_control", "tag": "client", "value": "x", "display": "y"}),
            "date control",
        ),
        (
            json!({"op": "fill_control", "value": "x"}),
            "name the control",
        ),
        (
            json!({"op": "fill_control", "tag": "nobody", "value": "x"}),
            "no content control has tag 'nobody'",
        ),
    ] {
        let r = refused(&mut s, op.clone());
        assert!(r.why.contains(why), "{op}: {}", r.why);
    }
    // form protection lets fills through and refuses other edits
    let mut s = form()
        .settings(r#"<w:documentProtection w:edit="forms" w:enforcement="1"/>"#)
        .session();
    commit(
        &mut s,
        json!({"op": "fill_control", "tag": "client", "value": "Allowed"}),
    );
    let r = refused(
        &mut s,
        json!({"op": "replace_text", "target": {"text": "Allowed"}, "with": "No"}),
    );
    assert_eq!(kind(&r), "protected_content");
    // a control whose stored state and glyph disagree, and a stored choice that is no item
    let s = doc(&format!(
        "<w:p>{}{}</w:p>",
        sdt(
            &format!(r#"{}<w14:checkbox><w14:checked w14:val="1"/></w14:checkbox>"#, tag("box", 1)),
            &run("\u{2610}")
        ),
        sdt(
            &format!(r#"{}<w:dropDownList w:lastValue="ZZ"><w:listItem w:displayText="A" w:value="a"/></w:dropDownList>"#, tag("pick", 1)),
            &run("A")
        ),
    ))
    .session();
    assert_eq!(check_status(&s, "docx.controls"), "fail");
    let text = checks(&s).to_string();
    assert!(
        text.contains("stored as checked but shows the other state's box"),
        "{text}"
    );
    assert!(text.contains("stores the choice 'ZZ'"), "{text}");
    assert!(text.contains("2 content controls share the id 1"), "{text}");
}

#[test]
fn a_repeating_section_gets_one_item_per_entry() {
    let item = |name: &str, qty: &str, id: u32| {
        format!(
            r#"<w:sdt><w:sdtPr><w:id w:val="{id}"/><w15:repeatingSectionItem/></w:sdtPr><w:sdtContent><w:p w14:paraId="0000000{id}"><w:bookmarkStart w:id="{id}" w:name="b{id}"/><w:bookmarkEnd w:id="{id}"/>{}{}</w:p></w:sdtContent></w:sdt>"#,
            sdt(
                &format!(
                    r#"<w:alias w:val="Name"/><w:tag w:val="name"/><w:id w:val="{}"/><w:text/>"#,
                    id + 100
                ),
                &run(name)
            ),
            sdt(
                &format!(
                    r#"<w:tag w:val="qty"/><w:id w:val="{}"/><w:text/>"#,
                    id + 200
                ),
                &run(qty)
            ),
        )
    };
    let body = format!(
        r#"{}<w:sdt><w:sdtPr><w:tag w:val="lines"/><w:id w:val="9"/><w15:repeatingSection/></w:sdtPr><w:sdtContent>{}{}</w:sdtContent></w:sdt>{}"#,
        p("Order"),
        item("Pen", "1", 1),
        item("Ink", "2", 2),
        p("End")
    )
    .replace("<w:sdt><w:sdtPr><w:tag w:val=\"lines\"", "<w:sdt xmlns:w15=\"http://schemas.microsoft.com/office/word/2012/wordml\"><w:sdtPr><w:tag w:val=\"lines\"");
    let mut s = doc(&body).session();
    assert_eq!(control(&read(&s, "controls"), "lines")["items"], 2);
    let r = commit(
        &mut s,
        json!({"op": "fill_control", "tag": "lines", "value": [
            {"name": "Laptop", "qty": "3"},
            null,
            {"Name": "Dock"},
        ]}),
    );
    assert_eq!(r.items[0].before, Some(json!({"items": 2})));
    assert_eq!(
        texts(&s, "body"),
        ["Order", "Laptop3", "Ink2", "Dock2", "End"]
    );
    // the copied item has ids of its own and none of the original's unique marks
    let xml = main(&s);
    assert_eq!(xml.matches("<w15:repeatingSectionItem/>").count(), 3);
    assert_eq!(xml.matches(r#"w14:paraId"#).count(), 2);
    assert_eq!(xml.matches("<w:bookmarkStart").count(), 2);
    verify_passes(&s);
    // fewer entries: items go from the end
    commit(
        &mut s,
        json!({"op": "fill_control", "tag": "lines", "value": [{"qty": "9"}]}),
    );
    assert_eq!(texts(&s, "body"), ["Order", "Laptop9", "End"]);
    for (value, why) in [
        (json!([]), "at least one item"),
        (json!("x"), "one entry per item"),
        (json!([{"price": "1"}]), "0 control(s) inside an item"),
        (json!(["text"]), "hold controls of their own"),
        (json!([7]), "must be an object"),
    ] {
        let r = refused(
            &mut s,
            json!({"op": "fill_control", "tag": "lines", "value": value}),
        );
        assert!(r.why.contains(why), "{value}: {}", r.why);
    }
}

// ---------------------------------------------------------------- bound controls

fn bound(tag_name: &str, id: u32, kind: &str, xpath: &str, shown: &str) -> String {
    format!(
        "<w:p>{}</w:p>",
        sdt(
            &format!(
                r#"{}{kind}<w:dataBinding w:prefixMappings="xmlns:f='urn:form'" w:xpath="{xpath}" w:storeItemID="{{AAAAAAAA-0000-0000-0000-000000000001}}"/>"#,
                tag(tag_name, id)
            ),
            &run(shown)
        )
    )
}

const STORE: &str = r#"<?xml version="1.0"?><f:form xmlns:f="urn:form"><f:name>Old Co</f:name><f:client code="C-1" state="NY"/><f:signed>2020-01-01T00:00:00</f:signed><f:agreed>false</f:agreed><f:lines><f:line>1</f:line><f:line>2</f:line></f:lines></f:form>"#;

fn bound_form() -> Session {
    let body = [
        bound("name", 1, "<w:text/>", "/f:form[1]/f:name[1]", "Old Co"),
        bound("name-again", 2, "<w:text/>", "/f:form/f:name", "Old Co"),
        bound("code", 3, "<w:text/>", "/f:form/f:client/@code", "C-1"),
        bound(
            "state",
            4,
            r#"<w:dropDownList><w:listItem w:displayText="California" w:value="CA"/><w:listItem w:displayText="New York" w:value="NY"/></w:dropDownList>"#,
            "/f:form/f:client/@state",
            "New York",
        ),
        bound(
            "signed",
            5,
            r#"<w:date w:fullDate="2020-01-01T00:00:00Z"><w:dateFormat w:val="MMMM d, yyyy"/><w:lid w:val="en-US"/><w:storeMappedDataAs w:val="dateTime"/></w:date>"#,
            "/f:form/f:signed",
            "January 1, 2020",
        ),
        bound("agreed", 6, r#"<w14:checkbox><w14:checked w14:val="0"/></w14:checkbox>"#, "/f:form/f:agreed", "\u{2610}"),
        bound("second-line", 7, "<w:text/>", "/f:form/f:lines/f:line[2]", "2"),
        bound("lost", 8, "<w:text/>", "/f:form/f:missing", "lost"),
        bound("odd", 9, "<w:text/>", "//f:name", "odd"),
    ]
    .concat();
    build(&doc(&body), |pkg| {
        pkg.add_part("customXml/item1.xml", STORE.as_bytes().to_vec())
            .unwrap();
        pkg.add_part(
            "customXml/itemProps1.xml",
            br#"<?xml version="1.0"?><ds:datastoreItem xmlns:ds="http://schemas.openxmlformats.org/officeDocument/2006/customXml" ds:itemID="{AAAAAAAA-0000-0000-0000-000000000001}"/>"#.to_vec(),
        )
        .unwrap();
        rels::add_relationship(
            pkg,
            "customXml/item1.xml",
            &format!("{REL}/customXmlProps"),
            "itemProps1.xml",
        )
        .unwrap();
        rels::add_relationship(
            pkg,
            "word/document.xml",
            &format!("{REL}/customXml"),
            "../customXml/item1.xml",
        )
        .unwrap();
        content_types::set_override(
            pkg,
            "customXml/itemProps1.xml",
            "application/vnd.openxmlformats-officedocument.customXmlProperties+xml",
        )
        .unwrap();
    })
}

#[test]
fn a_bound_control_and_its_data_change_together() {
    let mut s = bound_form();
    let list = read(&s, "controls");
    assert_eq!(control(&list, "name")["store"], "customXml/item1.xml");
    assert_eq!(control(&list, "name")["bound_to"], "/f:form[1]/f:name[1]");
    assert!(control(&list, "lost")["binding_problem"]
        .as_str()
        .unwrap()
        .contains("selects nothing in customXml/item1.xml"));
    verify_passes(&s);

    // filling one control writes the node and refreshes the other control bound to it
    let r = commit(
        &mut s,
        json!({"op": "fill_control", "tag": "name", "value": "Northstar & Co"}),
    );
    assert_eq!(
        r.items[0].after.as_ref().unwrap()["data"],
        json!({"part": "customXml/item1.xml", "before": "Old Co", "after": "Northstar & Co"})
    );
    assert_eq!(r.items[1].what, "bound_control");
    assert_eq!(r.items[1].location, "body/p2");
    let store = part(&s, "customXml/item1.xml");
    assert!(store.starts_with(r#"<?xml version="1.0"?><f:form xmlns:f="urn:form"><f:name>Northstar &amp; Co</f:name><f:client code="C-1" state="NY"/>"#), "{store}");
    assert_eq!(texts(&s, "body")[..2], ["Northstar & Co", "Northstar & Co"]);
    // typed values are stored as data, shown as text
    commit(
        &mut s,
        json!([
            {"op": "fill_control", "tag": "state", "value": "California"},
            {"op": "fill_control", "tag": "signed", "value": "2027-02-03"},
            {"op": "fill_control", "tag": "agreed", "value": true},
            {"op": "fill_control", "tag": "second-line", "value": "two"},
        ]),
    );
    let store = part(&s, "customXml/item1.xml");
    assert!(store.ends_with(r#"<f:client code="C-1" state="CA"/><f:signed>2027-02-03T00:00:00</f:signed><f:agreed>true</f:agreed><f:lines><f:line>1</f:line><f:line>two</f:line></f:lines></f:form>"#), "{store}");
    assert_eq!(
        texts(&s, "body")[3..7],
        ["California", "February 3, 2027", "\u{2612}", "two"]
    );
    verify_passes(&s);

    // the data set directly: every control bound to the node follows, by its type
    let r = commit(
        &mut s,
        json!([
            {"op": "set_custom_xml", "xpath": "/f:form/f:name", "value": "Third"},
            {"op": "set_custom_xml", "xpath": "/f:form/f:client/@state", "value": "NY"},
            {"op": "set_custom_xml", "xpath": "/f:form/f:signed", "value": "2028-12-25"},
            {"op": "set_custom_xml", "xpath": "/f:form/f:agreed", "value": false},
            {"op": "set_custom_xml", "xpath": "/f:form/f:client/@code", "value": "C-2", "store": "customXml/item1.xml"},
        ]),
    );
    assert_eq!(r.items[0].what, "custom_xml");
    assert_eq!(r.items[0].location, "customXml/item1.xml");
    assert_eq!(
        texts(&s, "body")[..6],
        [
            "Third",
            "Third",
            "C-2",
            "New York",
            "December 25, 2028",
            "\u{2610}"
        ]
    );
    let xml = main(&s);
    assert!(xml.contains(r#"<w:dropDownList w:lastValue="NY">"#));
    assert!(xml.contains(r#"<w:date w:fullDate="2028-12-25T00:00:00Z">"#));
    assert!(xml.contains(r#"<w14:checked w14:val="0"/>"#));
    verify_passes(&s);

    // data the engine cannot find or address is refused, the control left alone
    for (op, why) in [
        (
            json!({"op": "fill_control", "tag": "lost", "value": "x"}),
            "selects nothing in customXml/item1.xml",
        ),
        (
            json!({"op": "fill_control", "tag": "odd", "value": "x"}),
            "not an absolute path",
        ),
        (
            json!({"op": "set_custom_xml", "xpath": "/f:form/f:nowhere", "value": "x"}),
            "selects nothing",
        ),
        (
            json!({"op": "set_custom_xml", "xpath": "/f:form/f:name[name()='x']", "value": "x"}),
            "not a position",
        ),
        (
            json!({"op": "set_custom_xml", "xpath": "/f:form/f:lines", "value": "x"}),
            "holds other elements",
        ),
        (
            json!({"op": "set_custom_xml", "xpath": "/f:form/f:name", "value": "x", "store": "customXml/item9.xml"}),
            "no custom XML part is named",
        ),
        (
            json!({"op": "set_custom_xml", "xpath": "/f:form/f:name", "value": ["x"]}),
            "text to store",
        ),
    ] {
        let r = refused(&mut s, op.clone());
        assert!(r.why.contains(why), "{op}: {}", r.why);
    }
    let r = refused(
        &mut s,
        json!({"op": "fill_control", "tag": "lost", "value": "x"}),
    );
    assert_eq!(kind(&r), "unsupported_structure");
}

#[test]
fn verify_reports_a_control_that_disagrees_with_its_data() {
    // an edit that went around the binding (by another program: the engine's
    // own text ops refuse it): the shown text changed, the data did not
    let mut pkg = Package::open_bytes(bound_form().engine().package().to_bytes().unwrap()).unwrap();
    let xml = pkg.part_str("word/document.xml").unwrap();
    pkg.set_part(
        "word/document.xml",
        xml.replace(">C-1<", ">C-9<").into_bytes(),
    )
    .unwrap();
    let mut s = session(pkg.to_bytes().unwrap());
    assert_eq!(check_status(&s, "docx.bound_controls"), "fail");
    let text = checks(&s).to_string();
    assert!(
        text.contains(
            "the control tagged 'code' does not show the value customXml/item1.xml holds for it"
        ),
        "{text}"
    );
    let list = read(&s, "controls");
    assert_eq!(control(&list, "code")["in_sync"], false);
    assert_eq!(control(&list, "code")["data"], "C-1");
    // writing the data again puts them back in step
    commit(
        &mut s,
        json!({"op": "set_custom_xml", "xpath": "/f:form/f:client/@code", "value": "C-9"}),
    );
    assert_eq!(check_status(&s, "docx.bound_controls"), "pass");
}

// ---------------------------------------------------------------- pictures

/// A 1x1 PNG and a 1x1 GIF.
const PNG: &[u8] = &[
    0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0, 0, 0, 13, 0x49, 0x48, 0x44, 0x52, 0, 0, 0,
    1, 0, 0, 0, 1, 8, 6, 0, 0, 0, 0x1F, 0x15, 0xC4, 0x89, 0, 0, 0, 13, 0x49, 0x44, 0x41, 0x54,
    0x78, 0x9C, 0x62, 0, 1, 0, 0, 5, 0, 1, 0x0D, 0x0A, 0x2D, 0xB4, 0, 0, 0, 0, 0x49, 0x45, 0x4E,
    0x44, 0xAE, 0x42, 0x60, 0x82,
];
const GIF: &[u8] = b"GIF89a\x02\x00\x01\x00\x80\x00\x00\x00\x00\x00\xff\xff\xff!\xf9\x04\x01\x00\x00\x00\x00,\x00\x00\x00\x00\x02\x00\x01\x00\x00\x02\x02D\x01\x00;";

fn picture(rid: &str, name: &str) -> String {
    format!(
        r#"<w:r><w:drawing><wp:inline xmlns:wp="http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" xmlns:pic="http://schemas.openxmlformats.org/drawingml/2006/picture"><wp:extent cx="914400" cy="457200"/><wp:docPr id="1" name="{name}" descr="alt {name}"/><a:graphic><a:graphicData uri="http://schemas.openxmlformats.org/drawingml/2006/picture"><pic:pic><pic:blipFill><a:blip r:embed="{rid}"/></pic:blipFill><pic:spPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="914400" cy="457200"/></a:xfrm></pic:spPr></pic:pic></a:graphicData></a:graphic></wp:inline></w:drawing></w:r>"#
    )
}

/// Two pictures in the body on one media part, one on its own, one in a header.
fn pictures() -> Session {
    let para = |text: &str, pics: &str| {
        format!(r#"<w:p><w:r><w:t xml:space="preserve">{text} </w:t></w:r>{pics}</w:p>"#)
    };
    let d = doc(&[
        para("Current badge:", &picture("rId1", "Badge")),
        para("Archived badge:", &picture("rId1", "Badge")),
        para("Seal:", &picture("rId2", "Seal")),
        para(
            "Pair:",
            &format!("{}{}", picture("rId3", "Left"), picture("rId2", "Right")),
        ),
        p("No picture here."),
    ]
    .concat())
    .header(1, &format!("<w:p>{}</w:p>", picture("rId1", "Head")));
    build(&d, |pkg| {
        pkg.add_part("word/media/image1.png", PNG.to_vec()).unwrap();
        pkg.add_part("word/media/image2.png", PNG.to_vec()).unwrap();
        pkg.add_part("word/media/image7.gif", GIF.to_vec()).unwrap();
        let image = format!("{REL}/image");
        for (source, target) in [
            ("word/document.xml", "media/image1.png"),
            ("word/document.xml", "media/image2.png"),
            ("word/document.xml", "media/image7.gif"),
            ("word/header1.xml", "media/image1.png"),
        ] {
            rels::add_relationship(pkg, source, &image, target).unwrap();
        }
        for (part, ty) in [
            ("word/media/image1.png", "image/png"),
            ("word/media/image2.png", "image/png"),
            ("word/media/image7.gif", "image/gif"),
        ] {
            content_types::set_override(pkg, part, ty).unwrap();
        }
    })
}

fn image<'a>(list: &'a Value, id: &str) -> &'a Value {
    list["images"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["id"] == id)
        .unwrap_or_else(|| panic!("no image {id}"))
}

#[test]
fn one_picture_is_replaced_and_the_others_keep_their_image() {
    let mut s = pictures();
    let list = read(&s, "images");
    assert_eq!(list["total"], 6);
    assert_eq!(
        image(&list, "img1"),
        &json!({"id": "img1", "at": "body/p1", "paragraph_text": "Current badge:", "rid": "rId1", "bytes": PNG.len(),
                "format": "png", "pixels": "1x1", "content_type": "image/png", "part": "word/media/image1.png",
                "shared_with": ["img2", "img6"], "size": "1.00in x 0.50in", "name": "Badge", "alt_text": "alt Badge"})
    );
    assert_eq!(image(&list, "img6")["at"], "header1/p1");
    verify_passes(&s);

    // shared media part: the picture gets a part and a relationship of its own
    let r = commit(
        &mut s,
        json!({"op": "replace_image", "image": {"text": "Current badge:"}, "data": gif_b64()}),
    );
    assert_eq!(r.items[0].location, "body/p1");
    assert_eq!(
        r.items[0].after.as_ref().unwrap()["part"],
        "word/media/image8.gif"
    );
    assert_eq!(r.items[1].what, "media_part");
    let list = read(&s, "images");
    assert_eq!(image(&list, "img1")["part"], "word/media/image8.gif");
    assert_eq!(image(&list, "img1")["rid"], "rId4");
    assert_eq!(image(&list, "img1")["content_type"], "image/gif");
    assert_eq!(image(&list, "img1")["size"], "1.00in x 0.50in");
    assert_eq!(image(&list, "img2")["part"], "word/media/image1.png");
    assert_eq!(image(&list, "img2")["shared_with"], json!(["img6"]));
    let pkg = s.engine().package();
    assert_eq!(*pkg.part("word/media/image8.gif").unwrap(), GIF);
    assert_eq!(*pkg.part("word/media/image1.png").unwrap(), PNG);
    assert!(part(&s, "word/_rels/document.xml.rels").ends_with(&format!(
        r#"<Relationship Id="rId4" Type="{REL}/image" Target="media/image8.gif"/></Relationships>"#
    )));
    // the header keeps its part: only the body's part and relationships changed
    assert!(part(&s, "word/header1.xml").contains(r#"r:embed="rId1""#));
    verify_passes(&s);

    // a picture in the header, by its id: the header gets the relationship
    commit(
        &mut s,
        json!({"op": "replace_image", "image": "img6", "data": gif_b64(), "width": "2in"}),
    );
    assert!(part(&s, "word/_rels/header1.xml.rels").contains(r#"Target="media/image9.gif""#));
    let head = part(&s, "word/header1.xml");
    // one length given: the other keeps the new image's proportions (2x1 pixels)
    assert!(
        head.contains(r#"<wp:extent cx="1828800" cy="914400"/>"#),
        "{head}"
    );
    assert!(
        head.contains(r#"<a:ext cx="1828800" cy="914400"/>"#),
        "{head}"
    );
    assert_eq!(
        image(&read(&s, "images"), "img6")["size"],
        "2.00in x 1.00in"
    );

    // sole user, another type: the relationship moves to a new part and the old part goes
    // (img3 and img5 share image2.png, so first a picture nobody shares: img4)
    let r = commit(
        &mut s,
        json!({"op": "replace_image", "image": "Left", "data": base64(PNG)}),
    );
    assert_eq!(
        r.items[0].after.as_ref().unwrap()["part"],
        "word/media/image10.png"
    );
    assert!(!s.engine().package().has_part("word/media/image7.gif"));
    assert!(part(&s, "word/_rels/document.xml.rels").contains(r#"<Relationship Id="rId3" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/image" Target="media/image10.png"/>"#));
    assert!(!part(&s, "[Content_Types].xml").contains("image7.gif"));
    // sole user, same type: the bytes are replaced in place
    let other_png: Vec<u8> = PNG.iter().copied().chain([0]).collect();
    let r = commit(
        &mut s,
        json!({"op": "replace_image", "image": "img4", "data": base64(&other_png), "width": 914400, "height": "1cm"}),
    );
    assert_eq!(
        r.items[0].after.as_ref().unwrap()["part"],
        "word/media/image10.png"
    );
    assert_eq!(
        r.items[0].after.as_ref().unwrap()["size"],
        "1.00in x 0.39in"
    );
    assert_eq!(
        *s.engine().package().part("word/media/image10.png").unwrap(),
        other_png
    );
    verify_passes(&s);
    // the same image again changes nothing and says so
    let r = commit(
        &mut s,
        json!({"op": "replace_image", "image": "img4", "data": base64(&other_png)}),
    );
    assert!(r.items.is_empty());
    assert!(r.warnings[0].contains("already shows this image"));
}

fn gif_b64() -> String {
    base64(GIF)
}

fn base64(bytes: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for chunk in bytes.chunks(3) {
        let n = chunk.iter().fold(0u32, |a, &b| a << 8 | u32::from(b)) << (8 * (3 - chunk.len()));
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(T[(n >> (18 - 6 * i) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

#[test]
fn a_picture_must_be_named_exactly_and_the_image_must_be_an_image() {
    let mut s = pictures();
    // two pictures in one paragraph, two with one name
    let r = refused(
        &mut s,
        json!({"op": "replace_image", "image": {"text": "Pair:"}, "data": gif_b64()}),
    );
    assert_eq!(kind(&r), "ambiguous_target");
    assert_eq!(
        options(&r),
        [
            json!({"op": "replace_image", "image": "img4", "data": gif_b64()}),
            json!({"op": "replace_image", "image": "img5", "data": gif_b64()})
        ]
    );
    let r = refused(
        &mut s,
        json!({"op": "replace_image", "image": "Badge", "data": gif_b64()}),
    );
    assert_eq!(kind(&r), "ambiguous_target");
    assert!(
        r.why.contains("img1 at body/p1 \"Current badge:\" (Badge)"),
        "{}",
        r.why
    );
    let r = refused(
        &mut s,
        json!({"op": "replace_image", "image": "p5", "data": gif_b64()}),
    );
    assert_eq!(kind(&r), "target_not_found");
    assert!(r.why.contains("body/p5 holds no picture"), "{}", r.why);
    assert_eq!(options(&r).len(), 6);
    for (op, why) in [
        (
            json!({"op": "replace_image", "image": "img9", "data": gif_b64()}),
            "img1 to img6",
        ),
        (
            json!({"op": "replace_image", "image": "img1"}),
            "the new image is missing",
        ),
        (
            json!({"op": "replace_image", "image": "img1", "data": "aGVsbG8="}),
            "not a PNG, JPEG or GIF",
        ),
        (
            json!({"op": "replace_image", "image": "img1", "data": "***"}),
            "not valid base64",
        ),
        (
            json!({"op": "replace_image", "image": "img1", "data": gif_b64(), "path": "x.gif"}),
            "not both",
        ),
        (
            json!({"op": "replace_image", "image": "img1", "path": "/no/such/file.png"}),
            "cannot read",
        ),
        (
            json!({"op": "replace_image", "image": "img1", "data": gif_b64(), "width": "2 furlongs"}),
            "must be a length",
        ),
    ] {
        let r = refused(&mut s, op.clone());
        assert!(r.why.contains(why), "{op}: {}", r.why);
    }
    // a picture whose relationship leads nowhere fails verify
    let broken = build(
        &doc(&format!("<w:p>{}</w:p>", picture("rId1", "Lost"))),
        |pkg| {
            rels::add_relationship(
                pkg,
                "word/document.xml",
                &format!("{REL}/image"),
                "media/gone.png",
            )
            .unwrap();
        },
    );
    assert_eq!(check_status(&broken, "docx.images"), "fail");
    assert!(checks(&broken)
        .to_string()
        .contains("does not lead to a part of the package"));
}

#[test]
fn a_picture_control_takes_a_file() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("new.gif");
    std::fs::write(&file, GIF).unwrap();
    let body = format!(
        "<w:p>{}</w:p><w:p>{}</w:p>",
        sdt(
            &format!("{}<w:showingPlcHdr/><w:picture/>", tag("logo", 1)),
            &picture("rId1", "Logo")
        ),
        picture("rId1", "Other")
    );
    let mut s = build(&doc(&body), |pkg| {
        pkg.add_part("word/media/image1.png", PNG.to_vec()).unwrap();
        rels::add_relationship(
            pkg,
            "word/document.xml",
            &format!("{REL}/image"),
            "media/image1.png",
        )
        .unwrap();
        content_types::set_override(pkg, "word/media/image1.png", "image/png").unwrap();
    });
    let r = commit(
        &mut s,
        json!({"op": "fill_control", "tag": "logo", "value": file.display().to_string()}),
    );
    assert_eq!(r.items[0].what, "control_picture");
    let list = read(&s, "images");
    assert_eq!(image(&list, "img1")["part"], "word/media/image2.gif");
    assert_eq!(image(&list, "img2")["part"], "word/media/image1.png");
    assert!(!main(&s).contains("showingPlcHdr"));
    verify_passes(&s);
    let r = refused(
        &mut s,
        json!({"op": "fill_control", "tag": "logo", "value": true}),
    );
    assert!(r.why.contains("path of a PNG, JPEG or GIF"), "{}", r.why);
}

// ---------------------------------------------------------------- other stories, other stores

#[test]
fn tables_in_headers_and_locked_cells() {
    let locked = format!(
        "<w:tc><w:tcPr>{}</w:tcPr>{}</w:tc>",
        w(2000),
        sdt(
            &format!(r#"{}<w:lock w:val="sdtContentLocked"/>"#, tag("fixed", 1)),
            &p("frozen")
        )
    );
    let d = doc(&format!(
        "{}{}",
        p("Body."),
        tbl(&[1000, 2000], &[tr("", &[tc(&w(1000), "free"), locked])])
    ))
    .header(
        1,
        &tbl(
            &[1000, 2000],
            &[tr("", &[tc(&w(1000), "h1"), tc(&w(2000), "h2")])],
        ),
    );
    let mut s = d.session();
    assert_eq!(read(&s, "tables")["tables"][1]["id"], "header1/t1");
    let r = commit(
        &mut s,
        json!([
            {"op": "set_cell", "table": "header1/t1", "row": 1, "col": 2, "text": "Page"},
            {"op": "insert_table_row", "table": {"text": "h1", "story": "header1"}, "cells": ["x", "y"]},
        ]),
    );
    assert_eq!(r.items[0].location, "header1/t1/r1/c2");
    assert_eq!(texts(&s, "header1"), ["h1", "Page", "x", "y"]);
    assert_eq!(main(&s), d.main_xml(), "the body was not touched");
    // a cell whose text sits in a content-locked control
    let r = refused(
        &mut s,
        json!({"op": "set_cell", "table": "t1", "row": 1, "col": 2, "text": "thawed"}),
    );
    assert_eq!(kind(&r), "protected_content");
    assert!(r.why.contains("the control tagged 'fixed'"), "{}", r.why);
    commit(&mut s, options(&r)[0].clone());
    assert_eq!(texts(&s, "t1/r1/c2"), ["thawed"]);
    verify_passes(&s);
}

#[test]
fn a_row_shaped_on_another_row_must_not_cut_a_merge() {
    let mut s = doc(&tbl(
        &[1000, 1000, 1000],
        &[
            tr(
                "",
                &[tc(
                    &format!(r#"{}<w:gridSpan w:val="3"/>"#, w(3000)),
                    "title",
                )],
            ),
            tr(
                "",
                &[
                    tc(&format!(r#"{}<w:vMerge w:val="restart"/>"#, w(1000)), "a"),
                    tc(&w(1000), "b"),
                    tc(&w(1000), "c"),
                ],
            ),
            tr(
                "",
                &[
                    tc(&format!("{}<w:vMerge/>", w(1000)), ""),
                    tc(&w(1000), "d"),
                    tc(&w(1000), "e"),
                ],
            ),
        ],
    ))
    .session();
    let r = refused(
        &mut s,
        json!({"op": "insert_table_row", "table": "t1", "after": 2, "like": 1}),
    );
    assert_eq!(kind(&r), "unsupported_structure");
    assert!(r.why.contains("the merge would be cut"), "{}", r.why);
    // shaped on the title row where no merge passes: one wide cell
    commit(
        &mut s,
        json!({"op": "insert_table_row", "table": "t1", "like": 1, "cells": ["footer"]}),
    );
    assert_eq!(grid(&s, "t1")[3], ["1+3 footer"]);
    verify_passes(&s);
}

#[test]
fn document_properties_and_unbound_data_are_reached_too() {
    let core = r#"<?xml version="1.0"?><cp:coreProperties xmlns:cp="http://schemas.openxmlformats.org/package/2006/metadata/core-properties" xmlns:dc="http://purl.org/dc/elements/1.1/"><dc:title>Old title</dc:title></cp:coreProperties>"#;
    let body = format!(
        "<w:p>{}</w:p>",
        sdt(
            &format!(
                r#"{}<w:dataBinding w:prefixMappings="xmlns:ns0='http://purl.org/dc/elements/1.1/' xmlns:ns1='http://schemas.openxmlformats.org/package/2006/metadata/core-properties'" w:xpath="/ns1:coreProperties[1]/ns0:title[1]" w:storeItemID="{{6C3C8BC8-F283-45AE-878A-BAB7291924A1}}"/><w:text/>"#,
                tag("title", 1)
            ),
            &run("Old title")
        )
    );
    let mut s = build(&doc(&body), |pkg| {
        pkg.add_part("docProps/core.xml", core.as_bytes().to_vec())
            .unwrap();
        pkg.add_part(
            "customXml/item1.xml",
            br#"<notes xmlns:n="urn:n"><n:owner>me</n:owner></notes>"#.to_vec(),
        )
        .unwrap();
        rels::add_relationship(
            pkg,
            "",
            "http://schemas.openxmlformats.org/package/2006/relationships/metadata/core-properties",
            "docProps/core.xml",
        )
        .unwrap();
        rels::add_relationship(
            pkg,
            "word/document.xml",
            &format!("{REL}/customXml"),
            "../customXml/item1.xml",
        )
        .unwrap();
    });
    assert_eq!(
        control(&read(&s, "controls"), "title")["store"],
        "docProps/core.xml"
    );
    commit(
        &mut s,
        json!({"op": "fill_control", "tag": "title", "value": "New title"}),
    );
    assert!(part(&s, "docProps/core.xml").contains("<dc:title>New title</dc:title>"));
    // data no control is bound to: the path's prefixes are the part's own, or given
    let r = commit(
        &mut s,
        json!({"op": "set_custom_xml", "xpath": "/notes/n:owner", "value": "you"}),
    );
    assert!(r
        .warnings
        .iter()
        .any(|w| w.contains("no content control is bound")));
    commit(
        &mut s,
        json!({"op": "set_custom_xml", "xpath": "/notes/x:owner", "value": "them", "prefix_mappings": "xmlns:x='urn:n'"}),
    );
    assert_eq!(
        part(&s, "customXml/item1.xml"),
        r#"<notes xmlns:n="urn:n"><n:owner>them</n:owner></notes>"#
    );
    let r = refused(
        &mut s,
        json!({"op": "set_custom_xml", "xpath": "/notes/n:owner", "value": "them"}),
    );
    assert!(r.why.contains("nothing to change"), "{}", r.why);
    verify_passes(&s);
}
