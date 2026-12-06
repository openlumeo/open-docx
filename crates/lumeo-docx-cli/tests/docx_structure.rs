//! The CLI on the structure of Word documents: tables on their visual grid,
//! list numbering, content controls and their data, pictures. Run on the MIT
//! fixtures in tests/corpus/paper-evals and checked without any grader: what
//! changed, where, and that nothing else did.

#![cfg(feature = "docx")]

use serde_json::{json, Value};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

fn corpus(name: &str) -> String {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/corpus/paper-evals")
        .join(name)
        .display()
        .to_string()
}

const TABLES: &str = "visual-grid-table-surgery--eval_fixture_03_structured_surfaces.docx";
const CHECKLIST: &str = "numbering-restart--eval_fixture_03_structured_surfaces.docx";
const FORM: &str = "typed-content-control-fill--eval_fixture_03_structured_surfaces.docx";
const BOUND: &str = "data-bound-control-sync--bound-control-source.docx";
const BADGES: &str = "isolated-picture-replacement--eval_fixture_02_edit_surgery.docx";

/// Run the binary; returns (exit code, stdout, parsed stdout JSON or Null).
fn run(args: &[&str], stdin: Option<&str>) -> (i32, String, Value) {
    let mut child = Command::new(env!("CARGO_BIN_EXE_lumeo-docx"))
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    if let Some(s) = stdin {
        child.stdin.take().unwrap().write_all(s.as_bytes()).unwrap();
    } else {
        drop(child.stdin.take());
    }
    let out = child.wait_with_output().unwrap();
    let stdout = String::from_utf8(out.stdout).unwrap();
    let v = serde_json::from_str(stdout.trim()).unwrap_or(Value::Null);
    (out.status.code().unwrap(), stdout, v)
}

/// Apply ops to a fixture; returns the output path and the CLI's report.
fn apply(dir: &Path, fixture: &str, ops: Value) -> (String, Value) {
    let out = dir.join("out.docx").display().to_string();
    let (code, _, v) = run(
        &["apply", &corpus(fixture), "-", "--out", &out],
        Some(&ops.to_string()),
    );
    assert_eq!(code, 0, "{v}");
    assert_eq!(v["verify"], "passed", "{v}");
    assert_eq!(v["saved"], out);
    (out, v)
}

/// A refused apply: the refusal, and no file written.
fn refused(dir: &Path, fixture: &str, ops: Value) -> Value {
    let out = dir.join("refused.docx");
    let (code, _, v) = run(
        &[
            "apply",
            &corpus(fixture),
            "-",
            "--out",
            &out.display().to_string(),
        ],
        Some(&ops.to_string()),
    );
    assert_eq!(code, 2, "{v}");
    assert!(!out.exists(), "a refused apply writes nothing");
    v["refusal"].clone()
}

/// Parts that differ between a fixture and an output: `modified NAME`, `added NAME`.
fn changed(fixture: &str, out: &str) -> Vec<String> {
    let (code, _, v) = run(&["diff", &corpus(fixture), out], None);
    assert_eq!(code, 0);
    v["changes"]
        .as_array()
        .map(|a| {
            a.iter()
                .map(|l| {
                    let mut words = l.as_str().unwrap().split(' ');
                    format!("{} {}", words.next().unwrap(), words.next().unwrap())
                })
                .collect()
        })
        .unwrap_or_default()
}

fn read(file: &str, target: &str) -> Value {
    let (code, _, v) = run(&["read", file, target, "--limit", "200"], None);
    assert_eq!(code, 0, "{v}");
    v
}

/// The cells of a table, row by row, as the text each stored cell holds.
fn cells(file: &str, table: &str) -> Vec<Vec<String>> {
    read(file, table)["rows"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| {
            r["cells"]
                .as_array()
                .unwrap()
                .iter()
                .map(|c| c["text"].as_str().unwrap().to_string())
                .collect()
        })
        .collect()
}

fn by<'a>(list: &'a Value, key: &str, field: &str, value: &str) -> &'a Value {
    list[key]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c[field] == value)
        .unwrap_or_else(|| panic!("no {field} {value} in {key}"))
}

#[test]
fn staffing_tables_are_edited_on_their_visual_grid() {
    let dir = tempfile::tempdir().unwrap();
    let f = corpus(TABLES);
    // what a model sees first: the tables, then the grid of the ones it needs
    let tables = read(&f, "tables");
    assert_eq!(
        by(&tables, "tables", "id", "t3")["first_row"],
        json!(["Discovery", "10 hours", "$1,000"])
    );
    assert_eq!(by(&tables, "tables", "id", "t4")["merged"], true);
    let t4 = read(&f, "t4");
    assert_eq!(t4["rows"][0]["grid_before"], 1);
    assert_eq!(t4["rows"][0]["cells"][0]["col"], 2);

    let (out, report) = apply(
        dir.path(),
        TABLES,
        json!([
            {"op": "set_cell", "table": "t3", "row": 2, "col": 3, "text": "Approved"},
            {"op": "insert_table_row", "table": "t3", "like": 2, "cells": ["Support", "20 hours", "$2,000"]},
            {"op": "delete_table_row", "table": "t3", "row": 1},
            {"op": "set_cell", "table": "t4", "row": 1, "col": 2, "text": "Budget approved"},
            {"op": "set_cell", "table": {"text": "Monthly fee:"}, "row": 1, "col": 2, "text": "Monthly fee: $1,250 per month"},
        ]),
    );
    assert_eq!(changed(TABLES, &out), ["modified word/document.xml"]);
    assert_eq!(
        cells(&out, "t3"),
        [
            ["Implementation", "40 hours", "Approved"],
            ["Training", "8 hours", "$800"],
            ["Support", "20 hours", "$2,000"],
        ]
    );
    assert_eq!(cells(&out, "t4"), [["Budget approved", "Finance approval"]]);
    assert_eq!(read(&out, "t4")["rows"][0]["grid_before"], 1);
    // the bold label and the italic unit around the fee are still there
    assert_eq!(
        read(&out, "t11/r1/c2")["paragraphs"][0]["rich"],
        "**Monthly fee: **$1,250* per month*"
    );
    let requested = report["changed"]["requested"].to_string();
    assert!(
        requested.contains("t3/r2/c3 Pending approval -> Approved"),
        "{requested}"
    );
    // the other tables are byte for byte what they were
    for t in ["t5", "t6", "t7", "t8", "t9", "t10", "t12"] {
        assert_eq!(read(&out, t), read(&f, t), "{t}");
    }

    // places that are not cells, and cells that hold more than a text
    let r = refused(
        dir.path(),
        TABLES,
        json!([{"op": "set_cell", "table": "t4", "row": 1, "col": 1, "text": "x"}]),
    );
    assert_eq!(r["kind"], "target_not_found");
    assert_eq!(r["options"][0]["ops"][0]["col"], 2);
    let r = refused(
        dir.path(),
        TABLES,
        json!([{"op": "set_cell", "table": "t7", "row": 1, "col": 1, "text": "x"}]),
    );
    assert_eq!(r["kind"], "unsupported_structure");
    let r = refused(
        dir.path(),
        TABLES,
        json!([{"op": "set_cell", "table": "t10", "row": 1, "col": 1, "text": "x"}]),
    );
    assert_eq!(r["kind"], "ambiguous_target");
    assert_eq!(r["options"][1]["ops"][0]["paragraph"], 2);

    // merged tables keep their merges through row and column edits
    let (out, _) = apply(
        dir.path(),
        TABLES,
        json!([
            {"op": "insert_table_row", "table": "t6", "after": 1, "cells": [null, "between"]},
            {"op": "insert_table_column", "table": "t5", "after": 1, "cells": [null, "new"]},
            {"op": "merge_cells", "table": "t3", "row": 1, "col": 1, "to_row": 2, "to_col": 2},
            {"op": "split_cell", "table": "t5", "row": 1, "col": 2},
        ]),
    );
    assert_eq!(changed(TABLES, &out), ["modified word/document.xml"]);
    let t6 = read(&out, "t6");
    assert_eq!(t6["row_count"], 4);
    assert_eq!(t6["rows"][1]["cells"][0]["vmerge"], "continues");
    assert_eq!(t6["rows"][2]["cells"][0]["vmerge"], "continues");
    assert_eq!(read(&out, "t5")["grid_columns"], 4);
    assert_eq!(cells(&out, "t5")[0].len(), 4);
    assert_eq!(read(&out, "t3")["rows"][0]["cells"][0]["span"], 2);
}

#[test]
fn an_appendix_item_restarts_at_one_and_keeps_its_automatic_number() {
    let dir = tempfile::tempdir().unwrap();
    let f = corpus(CHECKLIST);
    let labels = |file: &str| -> Vec<String> {
        read(file, "body")["paragraphs"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|p| Some(format!("{} {}", p["label"].as_str()?, p["text"].as_str()?)))
            .collect()
    };
    assert_eq!(
        labels(&f),
        [
            "1. Record the request.",
            "2. Review the budget.",
            "3. Approve the supplier.",
            "4. Confirm supplier details."
        ]
    );
    let (out, report) = apply(
        dir.path(),
        CHECKLIST,
        json!([{"op": "restart_numbering", "target": {"text": "Confirm supplier details."}}]),
    );
    assert_eq!(
        changed(CHECKLIST, &out),
        ["modified word/document.xml", "modified word/numbering.xml"]
    );
    assert_eq!(
        labels(&out),
        [
            "1. Record the request.",
            "2. Review the budget.",
            "3. Approve the supplier.",
            "1. Confirm supplier details."
        ]
    );
    assert!(report["changed"]["requested"]
        .to_string()
        .contains("label=4. list=10 -> label=1. list=11"));
    // the new list has the look of the old one and says where it starts
    let lists = read(&out, "numbering");
    let new = by(&lists, "numbering", "numId", "11");
    assert_eq!(
        new["abstract"],
        by(&lists, "numbering", "numId", "10")["abstract"]
    );
    assert_eq!(new["used"][0]["restarts_at"], 1);
    assert_eq!(new["used"][0]["pattern"], "%1.");
    // the text was not touched: no number was typed into it
    assert_eq!(
        read(&out, "p7")["paragraphs"][0]["text"],
        "Confirm supplier details."
    );

    let r = refused(
        dir.path(),
        CHECKLIST,
        json!([{"op": "restart_numbering", "target": {"text": "Main checklist"}}]),
    );
    assert_eq!(r["kind"], "unsupported_structure");
    assert!(r["why"]
        .as_str()
        .unwrap()
        .contains("not an automatic list item"));
}

#[test]
fn a_form_is_filled_control_by_control_under_its_restriction() {
    let dir = tempfile::tempdir().unwrap();
    let f = corpus(FORM);
    let before = read(&f, "controls");
    assert_eq!(
        by(&before, "controls", "tag", "sign-date")["date_format"],
        "MMMM d, yyyy"
    );
    assert_eq!(
        by(&before, "controls", "tag", "locked-text")["lock"],
        "contentLocked"
    );
    let (out, _) = apply(
        dir.path(),
        FORM,
        json!([
            {"op": "fill_control", "tag": "client-text", "value": "Northwind Renewals"},
            {"op": "fill_control", "tag": "client-placeholder", "value": "Ready for signature"},
            {"op": "fill_control", "tag": "accept-terms", "value": true},
            {"op": "fill_control", "tag": "state-choice", "value": "California"},
            {"op": "fill_control", "tag": "city-combo", "value": "Portland"},
            {"op": "fill_control", "tag": "sign-date", "value": "2027-02-03"},
        ]),
    );
    assert_eq!(changed(FORM, &out), ["modified word/document.xml"]);
    let after = read(&out, "controls");
    let shown = |tag: &str| by(&after, "controls", "tag", tag)["text"].clone();
    assert_eq!(shown("client-text"), "Northwind Renewals");
    assert_eq!(shown("client-placeholder"), "Ready for signature");
    assert!(by(&after, "controls", "tag", "client-placeholder")
        .get("filled")
        .is_none());
    assert_eq!(shown("accept-terms"), "\u{2611}");
    assert_eq!(by(&after, "controls", "tag", "accept-terms")["value"], true);
    assert_eq!(shown("state-choice"), "California");
    assert_eq!(by(&after, "controls", "tag", "state-choice")["value"], "CA");
    assert_eq!(shown("city-combo"), "Portland");
    assert_eq!(shown("sign-date"), "February 3, 2027");
    assert_eq!(
        by(&after, "controls", "tag", "sign-date")["value"],
        "2027-02-03T00:00:00Z"
    );
    // what was not asked for is what it was, the restriction included
    for tag in [
        "locked-text",
        "bound-text",
        "outer-control",
        "inner-control",
        "table-control",
    ] {
        assert_eq!(
            by(&after, "controls", "tag", tag),
            by(&before, "controls", "tag", tag)
        );
    }
    assert_eq!(read(&out, "protection"), read(&f, "protection"));
    assert_eq!(read(&out, "protection")["protection"][0]["mode"], "forms");

    for (tag, kind, why) in [
        ("locked-text", "protected_content", "locked against editing"),
        ("bound-text", "unsupported_structure", "cannot be found"),
        (
            "outer-control",
            "unsupported_structure",
            "holds another control",
        ),
        ("table-control", "unsupported_structure", "holds a table"),
    ] {
        let r = refused(
            dir.path(),
            FORM,
            json!([{"op": "fill_control", "tag": tag, "value": "x"}]),
        );
        assert_eq!(r["kind"], kind, "{tag}");
        assert!(r["why"].as_str().unwrap().contains(why), "{r}");
    }
    // one refused op refuses the whole list
    let r = refused(
        dir.path(),
        FORM,
        json!([
            {"op": "fill_control", "tag": "client-text", "value": "Northwind Renewals"},
            {"op": "fill_control", "tag": "state-choice", "value": "Texas"},
        ]),
    );
    assert_eq!(r["kind"], "invalid_op");
    assert_eq!(r["options"][0]["ops"][0]["value"], "California");
}

#[test]
fn a_bound_field_and_its_data_are_written_together() {
    let dir = tempfile::tempdir().unwrap();
    let f = corpus(BOUND);
    let before = read(&f, "controls");
    assert_eq!(
        by(&before, "controls", "tag", "company-name"),
        &json!({"at": "body/p2", "tag": "company-name", "type": "rich_text", "text": "Old Company",
                "bound_to": "/ns0:root/ns0:name", "store": "customXml/item2.xml"})
    );
    let (out, report) = apply(
        dir.path(),
        BOUND,
        json!([
            {"op": "fill_control", "tag": "company-name", "value": "Northstar Holdings"},
            {"op": "set_custom_xml", "xpath": "/ns0:root/ns0:client/@name", "value": "Northstar Holdings"},
        ]),
    );
    assert_eq!(
        changed(BOUND, &out),
        ["modified customXml/item2.xml", "modified word/document.xml"]
    );
    let after = read(&out, "controls");
    for (tag, text) in [
        ("company-name", "Northstar Holdings"),
        ("company-legal-name", "Northstar Holdings"),
        ("account-code", "NW-204"),
    ] {
        let c = by(&after, "controls", "tag", tag);
        assert_eq!(c["text"], text);
        // the binding is the one it had, and nothing is out of step
        assert_eq!(
            c["bound_to"],
            by(&before, "controls", "tag", tag)["bound_to"]
        );
        assert!(c.get("in_sync").is_none(), "{c}");
    }
    let store = read(&out, "part:customXml/item2.xml")["text"]
        .as_str()
        .unwrap()
        .to_string();
    assert!(store.contains(r#"<ns0:name>Northstar Holdings</ns0:name><ns0:client name="Northstar Holdings" code="NW-204"/>"#), "{store}");
    let effects = report["changed"]["side_effects"].to_string();
    assert!(
        effects.contains("bound_control body/p3 Old Company"),
        "{effects}"
    );
}

#[test]
fn one_of_two_pictures_on_a_shared_image_is_replaced() {
    let dir = tempfile::tempdir().unwrap();
    let f = corpus(BADGES);
    let before = read(&f, "images");
    assert_eq!(
        by(&before, "images", "id", "img1")["shared_with"],
        json!(["img2"])
    );
    // a PNG of other bytes than the fixture's
    let new = dir.path().join("new.png");
    let mut png = vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0, 0, 0, 13];
    png.extend(b"IHDR");
    png.extend([0, 0, 0, 180, 0, 0, 0, 48, 8, 2, 0, 0, 0, 1, 2, 3, 4]);
    std::fs::write(&new, &png).unwrap();
    let (out, report) = apply(
        dir.path(),
        BADGES,
        json!([{"op": "replace_image", "image": {"text": "Current supplier badge:"}, "path": new.display().to_string()}]),
    );
    assert_eq!(
        changed(BADGES, &out),
        [
            "modified word/_rels/document.xml.rels",
            "modified word/document.xml",
            "added word/media/image2.png"
        ]
    );
    let after = read(&out, "images");
    let (current, archived) = (
        by(&after, "images", "id", "img1"),
        by(&after, "images", "id", "img2"),
    );
    assert_eq!(current["part"], "word/media/image2.png");
    assert_eq!(current["bytes"], png.len());
    assert_eq!(current["size"], by(&before, "images", "id", "img1")["size"]);
    assert!(current.get("shared_with").is_none());
    assert_eq!(archived["part"], "word/media/image1.png");
    assert_eq!(archived["rid"], by(&before, "images", "id", "img2")["rid"]);
    assert_eq!(
        archived["bytes"],
        by(&before, "images", "id", "img2")["bytes"]
    );
    let effects = report["changed"]["side_effects"].to_string();
    assert!(
        effects.contains("new media part and relationship for img1 only"),
        "{effects}"
    );

    // the same name on both pictures: the refusal offers each by its id
    let r = refused(
        dir.path(),
        BADGES,
        json!([{"op": "replace_image", "image": "Picture 1", "path": new.display().to_string()}]),
    );
    assert_eq!(r["kind"], "ambiguous_target");
    assert_eq!(r["options"][1]["ops"][0]["image"], "img2");
}

#[test]
fn every_structure_op_is_in_the_schema_with_an_example_that_runs_its_field_check() {
    let (code, _, v) = run(&["schema", "docx"], None);
    assert_eq!(code, 0);
    let lines = v["ops"].to_string();
    for op in [
        "set_cell {table, row, col, text?, runs?, paragraph?, track?}",
        "insert_table_row {table, before?, after?, like?, cells?, track?}",
        "delete_table_row {table, row, track?}",
        "insert_table_column {table, before?, after?, like?, cells?, width?}",
        "delete_table_column {table, col}",
        "merge_cells {table, row, col, to_row, to_col}",
        "split_cell {table, row, col, cols?}",
        "restart_numbering {target, start?, track?}",
        "continue_numbering {target, from?, track?}",
        "set_list_level {target, level, track?}",
        "fill_control {value, tag?, title?, control_id?, display?}",
        "set_custom_xml {xpath, value, store?, prefix_mappings?}",
        "replace_image {image, path?, data?, width?, height?}",
    ] {
        assert!(lines.contains(op), "{op} in {lines}");
    }
    let (code, _, one) = run(&["schema", "docx", "fill_control"], None);
    assert_eq!(code, 0);
    assert_eq!(one["example"]["tag"], "visit-date");
    // a misspelt op is corrected, an unknown field named
    let dir = tempfile::tempdir().unwrap();
    let r = refused(
        dir.path(),
        FORM,
        json!([{"op": "fill_controls", "tag": "client-text", "value": "x"}]),
    );
    assert_eq!(r["options"][0]["ops"][0]["op"], "fill_control");
    let r = refused(
        dir.path(),
        TABLES,
        json!([{"op": "merge_cells", "table": "t3", "row": 1, "col": 1, "to_row": 1, "to_col": 2, "track": {"author": "A"}}]),
    );
    assert!(r["why"].as_str().unwrap().contains("unknown field 'track'"));
}
