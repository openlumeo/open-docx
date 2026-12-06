//! The CLI on new Word documents and on content brought in from another
//! document: `new FILE.docx`, `insert_blocks`, `insert_from`, `set_header` /
//! `set_footer`, `copy_headers_footers`. The eval-shaped runs use the MIT
//! fixtures in tests/corpus/paper-evals and no grader: they check what
//! changed, where, and that nothing else did.

#![cfg(feature = "docx")]

use serde_json::{json, Value};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

fn corpus(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/corpus/paper-evals")
        .join(name)
}

const REPORT: &str = "rich-block-insertion--eval_fixture_03_structured_surfaces.docx";
const SUPPLIER: &str = "atomic-block-track-delete--eval_fixture_02_edit_surgery.docx";
const DESTINATION: &str = "cross-document-composition--eval_fixture_04_review_and_hygiene.docx";
const LETTERHEAD: &str = "append-source-letterhead--letterhead-source.docx";
const PACKET: &str = "append-source-letterhead--letterhead-destination.docx";

/// Run the binary in `dir`; returns (exit code, parsed stdout JSON or Null).
fn run_in(dir: &Path, args: &[&str], stdin: Option<&str>) -> (i32, Value) {
    let mut child = Command::new(env!("CARGO_BIN_EXE_lumeo-docx"))
        .args(args)
        .current_dir(dir)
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
    (out.status.code().unwrap(), v)
}

/// The text of every paragraph of a target.
fn texts(dir: &Path, file: &str, target: &str) -> Vec<String> {
    let (code, v) = run_in(dir, &["read", file, target, "--limit", "500"], None);
    assert_eq!(code, 0, "{v}");
    v["paragraphs"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p["text"].as_str().unwrap().to_string())
        .collect()
}

/// A folder with copies of the fixtures under short names.
fn workdir(files: &[(&str, &str)]) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    for (fixture, name) in files {
        std::fs::copy(corpus(fixture), dir.path().join(name)).unwrap();
    }
    dir
}

/// Names of the parts that differ between two files.
fn changed(dir: &Path, a: &str, b: &str) -> Vec<String> {
    let (code, v) = run_in(dir, &["diff", a, b], None);
    assert_eq!(code, 0, "{v}");
    let mut out: Vec<String> = v["changes"]
        .as_array()
        .map(|a| {
            a.iter()
                .map(|l| {
                    // "modified word/document.xml (11725 -> 17361 bytes)"
                    let words: Vec<&str> = l.as_str().unwrap().split(' ').take(2).collect();
                    words.join(" ")
                })
                .collect()
        })
        .unwrap_or_default();
    out.sort();
    out
}

#[test]
fn new_makes_a_word_document_that_verifies_and_is_the_same_every_time() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let (code, v) = run_in(d, &["new", "memo.docx"], None);
    assert_eq!(code, 0, "{v}");
    assert_eq!(v["verify"], "passed", "{v}");
    assert_eq!(v["saved"], "memo.docx");
    let (code, v) = run_in(d, &["verify", "memo.docx"], None);
    assert_eq!((code, &v["passed"]), (0, &json!(true)), "{v}");
    let (code, v) = run_in(d, &["outline", "memo.docx"], None);
    assert_eq!(code, 0, "{v}");
    assert_eq!(v["format"], "docx", "{v}");
    assert_eq!(texts(d, "memo.docx", "body"), [""]);
    // an existing file is not replaced unless asked
    let (code, v) = run_in(d, &["new", "memo.docx"], None);
    assert_eq!(code, 2);
    assert_eq!(v["refusal"]["kind"], "invalid_op");
    assert!(
        v["refusal"]["options"].to_string().contains(&format!(
            "{} new memo.docx --overwrite",
            lumeo_core::program()
        )),
        "{v}"
    );
    let (code, _) = run_in(d, &["new", "memo.docx", "--overwrite"], None);
    assert_eq!(code, 0);
    // no clock, no machine: two new documents are the same bytes
    run_in(d, &["new", "again.docx"], None);
    assert_eq!(
        std::fs::read(d.join("memo.docx")).unwrap(),
        std::fs::read(d.join("again.docx")).unwrap()
    );
    // a date only when it is given
    let (code, _) = run_in(
        d,
        &["new", "dated.docx", "--created", "2026-11-20T09:30:00Z"],
        None,
    );
    assert_eq!(code, 0);
    let (_, core) = run_in(d, &["read", "dated.docx", "part:docProps/core.xml"], None);
    assert!(core.to_string().contains("2026-11-20T09:30:00Z"), "{core}");
    let (_, core) = run_in(d, &["read", "memo.docx", "part:docProps/core.xml"], None);
    assert!(!core.to_string().contains("dcterms:created"), "{core}");
    // sheets are for workbooks; macro-enabled documents cannot be made from nothing
    let (code, v) = run_in(d, &["new", "x.docx", "--sheet", "Data"], None);
    assert_eq!(code, 2);
    assert_eq!(v["refusal"]["kind"], "invalid_op");
    assert!(!d.join("x.docx").exists());
    let (code, v) = run_in(d, &["new", "x.docm"], None);
    assert_eq!(code, 2);
    assert_eq!(v["refusal"]["kind"], "unsupported_structure");
}

#[test]
fn new_with_ops_authors_a_review_memo_or_writes_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let ops = json!([
        {"op": "insert_blocks", "at": "end", "blocks": [
            {"type": "title", "text": "Quarterly Review Memo"},
            {"type": "heading", "level": 1, "text": "Decision"},
            {"type": "paragraph", "runs": [
                {"text": "Approve", "bold": true},
                {"text": " the "},
                {"text": "renewal", "footnote": "Renewal subject to final approval."},
                {"text": " on "},
                {"text": "revised terms", "comment": {"text": "Confirm pricing before signature.", "author": "Review Lead", "initials": "RL", "date": "2026-07-13T09:00:00Z"}},
                {"text": "."}
            ]},
            {"type": "paragraph", "runs": [{"text": "Policy portal", "link": "https://example.org/policies"}]},
            {"type": "table", "rows": [["Owner", "Status"], ["Legal", "Pending"]]}
        ]},
        {"op": "set_footer", "runs": [{"text": "Page "}, {"field": "PAGE"}], "align": "center"},
        {"op": "set_protection", "mode": "comments"}
    ]);
    let (code, v) = run_in(d, &["new", "memo.docx", "-"], Some(&ops.to_string()));
    assert_eq!(code, 0, "{v}");
    assert_eq!(v["verify"], "passed", "{v}");
    assert_eq!(
        texts(d, "memo.docx", "body")[..4],
        [
            "Quarterly Review Memo",
            "Decision",
            "Approve the renewal on revised terms.",
            "Policy portal",
        ]
    );
    let (_, outline) = run_in(d, &["outline", "memo.docx"], None);
    assert_eq!(outline["protection"]["mode"], "comments", "{outline}");
    let (_, t) = run_in(d, &["read", "memo.docx", "t1"], None);
    assert!(
        t.to_string().contains("Owner") && t.to_string().contains("Pending"),
        "{t}"
    );
    let (_, c) = run_in(d, &["read", "memo.docx", "comments"], None);
    assert_eq!(c["comments"][0]["author"], "Review Lead", "{c}");
    assert_eq!(c["comments"][0]["anchor"], "revised terms", "{c}");
    let (_, n) = run_in(d, &["read", "memo.docx", "notes"], None);
    assert_eq!(
        n["notes"][0]["text"], "Renewal subject to final approval.",
        "{n}"
    );
    let (_, f) = run_in(d, &["read", "memo.docx", "fields"], None);
    assert!(
        f.to_string().contains("PAGE") && f.to_string().contains("footer1"),
        "{f}"
    );
    let (_, l) = run_in(d, &["read", "memo.docx", "links"], None);
    assert_eq!(l["links"][0]["url"], "https://example.org/policies", "{l}");
    // the restriction is real: content edits are refused from now on
    let (code, v) = run_in(
        d,
        &["plan", "memo.docx", r#"[{"op":"set_header","text":"x"}]"#],
        None,
    );
    assert_eq!(code, 2);
    assert_eq!(v["refusal"]["kind"], "protected_content", "{v}");
    // a refused op leaves no file behind
    let (code, v) = run_in(
        d,
        &[
            "new",
            "other.docx",
            r#"[{"op":"insert_blocks","at":"end","blocks":["fine"]},{"op":"insert_blocks","at":"end","blocks":[{"type":"chart"}]}]"#,
        ],
        None,
    );
    assert_eq!(code, 2, "{v}");
    assert!(
        v["refusal"]["where"]
            .as_str()
            .unwrap()
            .starts_with("ops[1]"),
        "{v}"
    );
    assert!(!d.join("other.docx").exists());
}

#[test]
fn rich_blocks_go_into_the_report_and_the_rest_stays_byte_for_byte() {
    let dir = workdir(&[(REPORT, "report.docx")]);
    let d = dir.path();
    let ops = json!([{"op": "insert_blocks", "after": {"text": "Implementation plan"}, "blocks": [
        {"type": "heading", "level": 3, "runs": [{"text": "Implementation", "bold": true}, {"text": " overview", "italic": true}]},
        {"type": "list", "kind": "number", "items": [
            "Confirm the scope",
            {"text": "Assign the owners", "sublist": {"kind": "bullet", "items": ["Legal review", "Finance review"]}}
        ]},
        {"type": "table", "rows": [["Metric", "Value"], ["Coverage", "Complete"]]}
    ]}]);
    // a plan writes nothing and says what it would do
    let (code, v) = run_in(d, &["plan", "report.docx", "-"], Some(&ops.to_string()));
    assert_eq!(code, 0, "{v}");
    assert!(
        v["dry_run"]
            .as_str()
            .unwrap()
            .contains("NOTHING WAS WRITTEN"),
        "{v}"
    );
    let (code, v) = run_in(
        d,
        &["apply", "report.docx", "-", "--out", "out.docx"],
        Some(&ops.to_string()),
    );
    assert_eq!(code, 0, "{v}");
    assert_eq!(v["verify"], "passed", "{v}");
    let requested = &v["changed"]["requested"];
    assert_eq!(
        requested["heading"],
        json!(["body/p5 Implementation overview"]),
        "{v}"
    );
    assert_eq!(
        requested["bullet_item"],
        json!(["body/p8 Legal review", "body/p9 Finance review"]),
        "{v}"
    );
    assert_eq!(
        v["changed"]["shifted"],
        json!(["paragraph_ids body/p14 p5 -> p14"]),
        "{v}"
    );
    assert_eq!(
        texts(d, "out.docx", "body"),
        [
            "Quarterly delivery report",
            "Completed work",
            "Existing checklist item",
            "Implementation plan",
            "Implementation overview",
            "Confirm the scope",
            "Assign the owners",
            "Legal review",
            "Finance review",
            "Metric",
            "Value",
            "Coverage",
            "Complete",
            "The review meeting remains scheduled for Friday.",
        ]
    );
    let (_, n) = run_in(d, &["read", "out.docx", "numbering"], None);
    // the existing list, the new numbered list, the bulleted sublist on its second level
    let lists: Vec<(&str, &str, String)> = n["numbering"]
        .as_array()
        .unwrap()
        .iter()
        .map(|l| {
            (
                l["numId"].as_str().unwrap(),
                l["format"].as_str().unwrap(),
                l["levels"].to_string(),
            )
        })
        .collect();
    assert_eq!(
        lists,
        [
            ("10", "decimal", "[0]".to_string()),
            ("11", "decimal", "[0]".to_string()),
            ("12", "bullet", "[1]".to_string()),
        ],
        "{n}"
    );
    assert_eq!(
        changed(d, "report.docx", "out.docx"),
        ["modified word/document.xml", "modified word/numbering.xml"]
    );
}

#[test]
fn an_appendix_is_copied_from_a_file_named_relative_to_the_working_directory() {
    let dir = workdir(&[(DESTINATION, "destination.docx"), (SUPPLIER, "source.docx")]);
    let d = dir.path();
    let op = |extra: Value| {
        let mut op = json!({"op": "insert_from", "source": "source.docx",
            "range": {"from": {"text": "Supplier appendix"}, "to": {"text": "End of supplier appendix"}, "inclusive": false},
            "after": {"text": "Supplier schedule follows"}, "styles": "source"});
        for (k, v) in extra.as_object().unwrap() {
            op[k.as_str()] = v.clone();
        }
        json!([op]).to_string()
    };
    // the destination enforces tracked changes: the refusal offers the way on, as an op to run
    let (code, v) = run_in(
        d,
        &["apply", "destination.docx", "-", "--out", "out.docx"],
        Some(&op(json!({}))),
    );
    assert_eq!(code, 2, "{v}");
    assert_eq!(v["refusal"]["kind"], "protected_content", "{v}");
    assert!(!d.join("out.docx").exists());
    let (code, v) = run_in(
        d,
        &["apply", "destination.docx", "-", "--out", "out.docx"],
        Some(&op(json!({"acknowledge_protection": true}))),
    );
    assert_eq!(code, 0, "{v}");
    let before = texts(d, "destination.docx", "body");
    let after = texts(d, "out.docx", "body");
    let at = before
        .iter()
        .position(|t| t == "Supplier schedule follows")
        .unwrap();
    assert_eq!(after[..=at], before[..=at]);
    assert_eq!(
        after[at + 1..at + 8],
        [
            "The supplier will maintain the agreed service levels.",
            "Provide monthly service reports.",
            "Current supplier badge: ",
            "Supplier portal: composition link",
            "Defined service: managed support",
            "managed support",
            "Service definition: managed support",
        ]
    );
    // 16 copied paragraphs and the empty one that keeps two tables apart
    assert_eq!(after[at + 18..], before[at + 1..]);
    assert_eq!(after.len(), before.len() + 17);
    let (_, images) = run_in(d, &["read", "out.docx", "images"], None);
    assert_eq!(images["images"].as_array().unwrap().len(), 1, "{images}");
    let (_, protection) = run_in(d, &["read", "out.docx", "protection"], None);
    assert_eq!(
        protection["protection"][0]["mode"], "trackedChanges",
        "{protection}"
    );
    assert_eq!(protection["protection"][0]["enforced"], true);
    assert_eq!(
        changed(d, "destination.docx", "out.docx"),
        [
            "added word/media/image1.png",
            "modified [Content_Types].xml",
            "modified word/_rels/document.xml.rels",
            "modified word/document.xml",
            "modified word/numbering.xml",
            "modified word/styles.xml",
        ]
    );
    // the source is read, never written
    assert_eq!(
        std::fs::read(d.join("source.docx")).unwrap(),
        std::fs::read(corpus(SUPPLIER)).unwrap()
    );
    // a source that is not there is an I/O error, not a refusal to act on
    let (code, _) = run_in(
        d,
        &["apply", "destination.docx", "-", "--out", "out2.docx"],
        Some(&op(
            json!({"source": "missing.docx", "acknowledge_protection": true}),
        )),
    );
    assert_eq!(code, 1);
    assert!(!d.join("out2.docx").exists());
}

#[test]
fn a_packet_is_assembled_under_the_letterhead_of_the_appended_document() {
    let dir = workdir(&[(PACKET, "packet.docx"), (LETTERHEAD, "letter.docx")]);
    let d = dir.path();
    let ops = r#"[{"op":"insert_from","source":"letter.docx","at":"end","break":"page"},{"op":"copy_headers_footers","source":"letter.docx"}]"#;
    let (code, v) = run_in(d, &["apply", "packet.docx", ops, "--out", "out.docx"], None);
    assert_eq!(code, 0, "{v}");
    assert_eq!(v["verify"], "passed", "{v}");
    let body = texts(d, "out.docx", "body");
    assert_eq!(
        body[..4],
        [
            "Renewal packet",
            "DESTINATION OPENING",
            "\n",
            "SOURCE APPEND BODY"
        ]
    );
    assert_eq!(body.len(), 10);
    let (_, sections) = run_in(d, &["read", "out.docx", "sections"], None);
    let section = &sections["sections"][0];
    assert_eq!(
        sections["sections"].as_array().unwrap().len(),
        1,
        "{sections}"
    );
    for kind in ["headers", "footers"] {
        let shown = section[kind].as_object().unwrap();
        assert_eq!(
            shown.keys().collect::<Vec<_>>(),
            ["default", "even", "first"],
            "{sections}"
        );
    }
    let name = |kind: &str, ty: &str| section[kind][ty].as_str().unwrap().to_string();
    assert_eq!(
        texts(d, "out.docx", &name("headers", "default")),
        ["NORTHSTAR LEGAL | CONFIDENTIAL Legal office"]
    );
    assert_eq!(
        texts(d, "out.docx", &name("headers", "first")),
        ["NORTHSTAR LEGAL | RENEWAL PACKET"]
    );
    assert_eq!(
        texts(d, "out.docx", &name("headers", "even")),
        ["NORTHSTAR LEGAL | CLIENT COPY"]
    );
    assert_eq!(
        texts(d, "out.docx", &name("footers", "default")),
        ["Northstar Legal | Page 1"]
    );
    let (_, stories) = run_in(d, &["read", "out.docx", "stories"], None);
    assert!(
        !stories.to_string().contains("OLD DESTINATION HEADER"),
        "{stories}"
    );
    let (_, links) = run_in(d, &["read", "out.docx", "links"], None);
    assert!(
        links.to_string().contains("https://example.org/legal"),
        "{links}"
    );
    let (_, images) = run_in(d, &["read", "out.docx", "images"], None);
    assert_eq!(images["images"].as_array().unwrap().len(), 2, "{images}");
    // both inputs are as they were
    for (fixture, name) in [(PACKET, "packet.docx"), (LETTERHEAD, "letter.docx")] {
        assert_eq!(
            std::fs::read(d.join(name)).unwrap(),
            std::fs::read(corpus(fixture)).unwrap()
        );
    }
}

#[test]
fn the_authoring_ops_are_in_the_schema_and_the_help() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let (_, v) = run_in(d, &["schema", "docx"], None);
    let ops: Vec<String> = v["ops"]
        .as_array()
        .unwrap()
        .iter()
        .map(|o| o.as_str().unwrap().to_string())
        .collect();
    for line in [
        "insert_blocks {blocks, after?, before?, at?, track?}",
        "insert_from {source, range?, after?, before?, at?, styles?, break?, track?}",
        "set_header {text?, runs?, blocks?, align?, type?, section?}",
        "set_footer {text?, runs?, blocks?, align?, type?, section?}",
        "copy_headers_footers {source, section?, to?}",
    ] {
        assert!(ops.iter().any(|o| o == line), "{line}: {ops:?}");
    }
    for name in [
        "insert_blocks",
        "insert_from",
        "set_header",
        "set_footer",
        "copy_headers_footers",
    ] {
        let (code, one) = run_in(d, &["schema", "docx", name], None);
        assert_eq!(code, 0, "{name}");
        assert_eq!(one["example"]["op"], name, "{one}");
        assert!(one["note"].as_str().unwrap().len() > 80, "{one}");
        // an op name alone finds its format
        let (code, same) = run_in(d, &["schema", name], None);
        assert_eq!((code, &same["op"]), (0, &json!(name)));
    }
    let out = Command::new(env!("CARGO_BIN_EXE_lumeo-docx"))
        .arg("--help")
        .output()
        .unwrap();
    let help = String::from_utf8(out.stdout).unwrap();
    let new = if cfg!(feature = "xlsx") {
        "new FILE.xlsx|FILE.docx"
    } else {
        "new FILE.docx [OPS]"
    };
    assert!(help.contains(new), "{help}");
    assert!(
        help.contains("insert_blocks") && help.contains("copy_headers_footers"),
        "{help}"
    );
}
