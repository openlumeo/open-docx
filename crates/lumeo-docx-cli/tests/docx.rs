//! The CLI on Word documents: outline, read, find, plan, apply, verify,
//! schema. The edits here are the kinds of edit the eval tasks ask for, run
//! on the MIT fixtures in tests/corpus/paper-evals and checked without any
//! grader: what changed, where, and that nothing else did.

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

const GAUNTLET: &str = "fragmented-target-replacement--eval_fixture_01_perception_gauntlet.docx";
const SUPPLIERS: &str = "normalized-context-targeting--eval_fixture_01_perception_gauntlet.docx";
const AGREEMENT: &str = "multi-edit-contract-amendment--services-agreement.docx";
const PORTAL: &str = "tracked-terminology-update--portal-agreement.docx";
const HANDBOOK: &str = "hyperlink-lifecycle--eval_fixture_02_edit_surgery.docx";
const SURGERY: &str = "atomic-block-track-delete--eval_fixture_02_edit_surgery.docx";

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

/// Parts that differ between a fixture and an output, by name.
fn changed(fixture: &str, out: &str) -> Vec<String> {
    let (code, _, v) = run(&["diff", &corpus(fixture), out], None);
    assert_eq!(code, 0);
    v["changes"]
        .as_array()
        .map(|a| {
            a.iter()
                .map(|l| l.as_str().unwrap().split(' ').nth(1).unwrap().to_string())
                .collect()
        })
        .unwrap_or_default()
}

/// The text of every paragraph of a target, following `next_offset`.
fn texts(file: &str, target: &str) -> Vec<String> {
    let mut out = vec![];
    let mut offset = 0u64;
    loop {
        let (code, _, v) = run(
            &[
                "read",
                file,
                target,
                "--limit",
                "500",
                "--offset",
                &offset.to_string(),
            ],
            None,
        );
        assert_eq!(code, 0, "{v}");
        for p in v["paragraphs"].as_array().unwrap() {
            out.push(p["text"].as_str().unwrap().to_string());
        }
        match v["next_offset"].as_u64() {
            Some(n) => offset = n,
            None => return out,
        }
    }
}

#[test]
fn the_default_output_is_one_compact_line() {
    let f = corpus(GAUNTLET);
    for args in [
        vec!["outline", f.as_str()],
        vec!["read", &f, "p4-p8"],
        vec!["read", &f, "section:Payment clauses"],
        vec!["read", &f, "revisions"],
        vec!["read", &f, "comments"],
        vec!["find", &f, "advance payment terms"],
        vec!["verify", &f],
        vec!["schema", "docx"],
        vec!["schema", "replace_text"],
        vec!["schema", "docx", "delete_paragraph"],
        vec!["explain", &f, "p6"],
        vec!["explain", &f, "word/document.xml"],
    ] {
        let (code, stdout, v) = run(&args, None);
        assert_eq!(code, 0, "{args:?}: {stdout}");
        assert_eq!(stdout.trim_end().lines().count(), 1, "{args:?}: one line");
        assert!(v.is_object(), "{args:?}: JSON");
    }
    // sizes an agent pays on every later turn
    let size = |args: &[&str]| run(args, None).1.chars().count();
    assert!(
        size(&["outline", &f]) <= 2600,
        "outline: {}",
        size(&["outline", &f])
    );
    assert!(size(&["read", &f, "p4-p8"]) <= 700);
    assert!(size(&["find", &f, "advance payment terms"]) <= 1100);
    assert!(
        size(&["schema", "docx"]) <= 4000,
        "schema docx: {}",
        size(&["schema", "docx"])
    );
    assert_eq!(run(&["verify", &f], None).2, json!({"passed": true}));

    // the compact outline starts with what a reader needs first
    let (_, stdout, v) = run(&["outline", &f], None);
    assert!(
        stdout.starts_with(r#"{"format":"docx","stories":[{"chars":"#),
        "{stdout}"
    );
    assert_eq!(v["headings"][0]["text"], "Payment clauses");
    assert!(v.get("hint").is_none());
    // --full is the engine's report with the revision
    let (_, _, full) = run(&["outline", &f, "--full"], None);
    assert!(full["revision"].as_str().unwrap().ends_with("-r0"));
    assert_eq!(full["outline"]["stories"], v["stories"]);
    // a small budget is respected and says so
    let (_, stdout, v) = run(&["outline", &f, "--budget", "150"], None);
    assert!(stdout.chars().count() <= 150 * 4 + 150, "{stdout}");
    assert!(v["truncated"].as_str().unwrap().contains("--budget 150"));
}

#[test]
fn schema_lists_every_docx_op_with_its_fields() {
    let (_, _, v) = run(&["schema", "docx"], None);
    let lines: Vec<&str> = v["ops"]
        .as_array()
        .unwrap()
        .iter()
        .map(|l| l.as_str().unwrap())
        .collect();
    for (name, required, optional) in lumeo_docx::op_fields() {
        let line = lines
            .iter()
            .find(|l| l.starts_with(&format!("{name} {{")))
            .unwrap_or_else(|| panic!("schema lists {name}"));
        for f in required {
            assert!(line.contains(f), "{line}");
        }
        for f in optional {
            assert!(line.contains(&format!("{f}?")), "{line}");
        }
        let (code, _, one) = run(&["schema", name], None);
        assert_eq!(code, 0);
        assert_eq!(one["op"], name);
        assert_eq!(one["example"]["op"], name);
        assert!(one["note"].as_str().unwrap().len() > 40);
    }
    assert!(v["notes"]
        .as_str()
        .unwrap()
        .contains(&format!("{} schema docx OP", lumeo_core::program())));
    // the file's own engine answers too, and --full is the engine's schema
    let (_, _, by_file) = run(&["schema", &corpus(GAUNTLET)], None);
    assert_eq!(by_file, v);
    let (_, _, full) = run(&["schema", "docx", "--full"], None);
    assert_eq!(full["editable"], true);
    assert!(full["targets"]["read"]["lists"]["revisions"].is_string());
    let (code, _, bad) = run(&["schema", "docx", "set_value"], None);
    assert_eq!(code, 2);
    assert_eq!(bad["refusal"]["kind"], "invalid_op");
    // the help names every docx op
    let (_, help, _) = run(&["--help"], None);
    for (name, _, _) in lumeo_docx::op_fields() {
        assert!(
            help.split_whitespace().any(|w| w == name),
            "{name} in --help"
        );
    }
    if cfg!(all(feature = "xlsx", feature = "pptx")) {
        assert!(help.contains(".xlsx, .docx and .pptx"));
    } else if cfg!(not(any(feature = "xlsx", feature = "pptx"))) {
        assert!(help.contains("read and edit .docx."), "{help}");
    }
}

#[test]
fn find_takes_story_section_match_and_view() {
    let f = corpus(GAUNTLET);
    let count = |extra: &[&str]| {
        let mut args = vec!["find", f.as_str(), "advance payment terms"];
        args.extend_from_slice(extra);
        let (code, _, v) = run(&args, None);
        assert_eq!(code, 0, "{v}");
        v["count"].as_u64().unwrap()
    };
    assert_eq!(count(&[]), 8);
    assert_eq!(count(&["--story", "header1"]), 1);
    assert_eq!(count(&["--section", "Payment clauses"]), 2);
    assert_eq!(count(&["--view", "original", "--story", "body"]), 4);
    assert_eq!(count(&["--limit", "3"]), 8);
    let (_, _, v) = run(
        &["find", &f, "ADVANCE PAYMENT TERMS", "--match", "exact"],
        None,
    );
    assert_eq!(v["count"], 0);
    let (_, _, v) = run(
        &["find", &f, "ADVANCE PAYMENT TERMS", "--case-sensitive"],
        None,
    );
    assert_eq!(v["count"], 0);
    // the default search finds the other spellings too, but lists them apart:
    // an op with this text would change none of them
    let (_, _, v) = run(&["find", &f, "ADVANCE PAYMENT TERMS"], None);
    assert_eq!(v["count"], 0);
    assert_eq!(v["variants"].as_array().map(|a| a.len()), Some(8), "{v}");
    let (code, _, v) = run(&["find", &f, "x", "--view", "sideways"], None);
    assert_eq!(code, 2);
    assert_eq!(v["refusal"]["kind"], "invalid_op");
}

#[test]
fn plan_is_a_dry_run_and_apply_writes_only_where_told() {
    let dir = tempfile::tempdir().unwrap();
    let f = corpus(GAUNTLET);
    let ops = json!([{"op": "replace_text", "target": {"text": "advance payment terms", "in": ["Payment clauses", "Primary agreement:"]}, "with": "advance settlement terms"}]).to_string();
    let (code, _, v) = run(&["plan", &f, &ops], None);
    assert_eq!(code, 0, "{v}");
    assert!(v["dry_run"]
        .as_str()
        .unwrap()
        .starts_with("NOTHING WAS WRITTEN"));
    assert!(v["dry_run"]
        .as_str()
        .unwrap()
        .ends_with("--out OUTPUT.docx"));
    assert_eq!(
        v["would_change"]["requested"]["text"],
        json!(["body/p6 advance payment terms -> advance settlement terms"])
    );
    // apply without a destination writes nothing
    let (code, _, v) = run(&["apply", &f, &ops], None);
    assert_eq!(code, 2);
    assert!(v["refusal"]["options"][0]["call"]["command"]
        .as_str()
        .unwrap()
        .ends_with("--out OUTPUT.docx"));

    let (out, v) = apply(dir.path(), GAUNTLET, serde_json::from_str(&ops).unwrap());
    assert_eq!(
        v["changed"]["requested"]["text"][0],
        "body/p6 advance payment terms -> advance settlement terms"
    );
    assert_eq!(changed(GAUNTLET, &out), ["word/document.xml"]);
    assert_eq!(
        texts(&out, "p6-p7"),
        [
            "Primary agreement:advance settlement terms \u{2014} payable on receipt.",
            "Comparison agreement: advance payment terms in a plain body run.",
        ]
    );
    // the emphasis of the phrase is as it was
    let (_, _, v) = run(&["read", &out, "p6"], None);
    assert_eq!(
        v["paragraphs"][0]["rich"],
        "Primary agreement:**advance*** settlement*__ terms__ \u{2014} payable on receipt."
    );

    // --in-place edits a copy over itself
    let copy = dir.path().join("copy.docx");
    std::fs::copy(&f, &copy).unwrap();
    let c = copy.display().to_string();
    let (code, _, v) = run(&["apply", &c, &ops, "--in-place"], None);
    assert_eq!(code, 0, "{v}");
    assert_eq!(std::fs::read(&copy).unwrap(), std::fs::read(&out).unwrap());
    let (code, _, v) = run(&["verify", &c], None);
    assert_eq!((code, v), (0, json!({"passed": true})));
}

#[test]
fn a_refusal_lists_candidates_as_ops_and_calls_as_commands() {
    let f = corpus(GAUNTLET);
    let ops =
        json!([{"op": "replace_text", "target": {"text": "advance payment terms"}, "with": "x"}])
            .to_string();
    let (code, _, v) = run(&["plan", &f, &ops], None);
    assert_eq!(code, 2);
    let r = &v["refusal"];
    assert_eq!(r["kind"], "ambiguous_target");
    assert_eq!(r["where"], "ops[0]: target");
    assert_eq!(r["options"].as_array().unwrap().len(), 8);
    assert_eq!(
        r["options"][4]["ops"][0]["target"],
        json!({"paragraph": "p1", "story": "header1", "text": "advance payment terms"})
    );
    // an option runs as it is
    let pick = json!([r["options"][4]["ops"][0]]).to_string();
    let (code, _, v) = run(&["plan", &f, &pick], None);
    assert_eq!(code, 0, "{v}");
    assert_eq!(
        v["would_change"]["requested"]["text"][0],
        "header1/p1 advance payment terms -> x"
    );

    // deleted text: the reason says so, and the tool call is a command line
    let ops = json!([{"op": "replace_text", "target": {"text": "advance payment terms historical"}, "with": "x"}]).to_string();
    let (code, _, v) = run(&["plan", &f, &ops], None);
    assert_eq!(code, 2);
    assert_eq!(v["refusal"]["kind"], "target_not_found");
    assert!(v["refusal"]["why"]
        .as_str()
        .unwrap()
        .contains("pending deleted text (body/p17)"));
    let cmd = v["refusal"]["options"][0]["call"]["command"]
        .as_str()
        .unwrap();
    assert!(
        cmd.starts_with(&format!("{} find ", lumeo_core::program())),
        "{cmd}"
    );
    assert!(
        cmd.ends_with("'advance payment terms historical' --match normalized"),
        "{cmd}"
    );

    // unknown field: the schema call is a command too
    let ops = json!([{"op": "replace_text", "target": "x", "with": "y", "bold": true}]).to_string();
    let (code, _, v) = run(&["plan", &f, &ops], None);
    assert_eq!(code, 2);
    assert_eq!(v["refusal"]["kind"], "invalid_op");
    assert_eq!(
        v["refusal"]["options"][0]["call"]["command"],
        format!("{} schema replace_text", lumeo_core::program())
    );
    // a read target that does not exist says what does
    let (code, _, v) = run(&["read", &f, "Sheet1!A1"], None);
    assert_eq!(code, 2);
    assert_eq!(v["refusal"]["kind"], "target_not_found");
    assert!(v["refusal"]["why"]
        .as_str()
        .unwrap()
        .contains("section:HEADING TEXT"));
}

#[test]
fn a_name_is_updated_only_in_its_section_whatever_its_spelling() {
    let dir = tempfile::tempdir().unwrap();
    let ops = json!([{"op": "replace_text", "target": {"text": "Northstar Services-UK", "in": "Current supplier", "match": "normalized"}, "with": "Northstar Consulting UK"}]);
    let before = texts(&corpus(SUPPLIERS), "body");
    let (out, _) = apply(dir.path(), SUPPLIERS, ops);
    let after = texts(&out, "body");
    let differing: Vec<usize> = (0..before.len())
        .filter(|&i| before[i] != after[i])
        .collect();
    assert_eq!(differing.len(), 1);
    assert_eq!(
        before[differing[0]],
        "Supplier: NORTHSTAR\u{a0}SERVICES\u{2014}UK"
    );
    assert_eq!(after[differing[0]], "Supplier: Northstar Consulting UK");
    assert_eq!(before[differing[0] - 1], "Current supplier");
    assert_eq!(changed(SUPPLIERS, &out), ["word/document.xml"]);
    // without the section the name is ambiguous
    let all = json!([{"op": "replace_text", "target": {"text": "Northstar Services-UK", "match": "normalized"}, "with": "x"}]).to_string();
    let (code, _, v) = run(&["plan", &corpus(SUPPLIERS), &all], None);
    assert_eq!(code, 2);
    assert_eq!(v["refusal"]["kind"], "ambiguous_target");
}

#[test]
fn three_amendments_in_one_apply() {
    let dir = tempfile::tempdir().unwrap();
    let ops = json!([
        {"op": "delete_paragraph", "target": {"text": "The first 60 days are a pilot period", "in": "2. Pilot period"}},
        {"op": "insert_paragraph", "after": {"text": "Notice: Send renewal notices to the account manager.", "in": "6. Renewal"},
         "text": "The agreement renews for one year unless either party gives written notice."},
        {"op": "replace_text", "target": {"text": "30 days", "in": "9. Service changes"}, "with": "45 days"},
    ]);
    let mut expected = texts(&corpus(AGREEMENT), "body");
    let (out, v) = apply(dir.path(), AGREEMENT, ops);
    expected.retain(|t| !t.starts_with("The first 60 days are a pilot period"));
    let notice = expected
        .iter()
        .position(|t| t.starts_with("Notice: Send renewal"))
        .unwrap();
    expected.insert(
        notice + 1,
        "The agreement renews for one year unless either party gives written notice.".into(),
    );
    let s9 = expected
        .iter()
        .position(|t| t == "9. Service changes")
        .unwrap();
    assert_eq!(
        expected[s9 + 1],
        "Either party must give 30 days of written notice."
    );
    expected[s9 + 1] = "Either party must give 45 days of written notice.".into();
    assert_eq!(texts(&out, "body"), expected);
    assert_eq!(
        expected.iter().filter(|t| t.contains("30 days")).count(),
        5,
        "the other clauses keep 30 days"
    );
    assert_eq!(changed(AGREEMENT, &out), ["word/document.xml"]);
    // the report names each place and the shift of paragraph ids
    assert_eq!(
        v["changed"]["requested"]["paragraph"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    assert!(v["changed"]["shifted"].as_array().unwrap().len() >= 2);
    // the new paragraph is plain body text: no style, no bold
    let (_, _, new) = run(&["read", &out, &format!("p{}", notice + 2)], None);
    assert_eq!(new["paragraphs"][0].as_object().unwrap().len(), 2, "{new}");
}

#[test]
fn a_tracked_rename_and_a_tracked_block_deletion() {
    let dir = tempfile::tempdir().unwrap();
    let (out, v) = apply(
        dir.path(),
        PORTAL,
        json!([{"op": "replace_text", "target": {"text": "Customer Portal"}, "with": "Client Portal", "all": true,
                "track": {"author": "Casey Approver", "date": "2026-07-13T09:00:00Z"}}]),
    );
    assert_eq!(
        v["changed"]["requested"]["tracked_text"]
            .as_array()
            .unwrap()
            .len(),
        7
    );
    assert_eq!(
        changed(PORTAL, &out),
        ["word/document.xml", "word/header1.xml"]
    );
    let (_, _, o) = run(&["outline", &out], None);
    assert_eq!(
        o["revisions"]["by_author"]["Casey Approver"],
        json!({"del": 7, "ins": 7})
    );
    assert_eq!(
        o["revisions"]["by_author"]["Alice Editor"],
        json!({"del": 1, "ins": 1})
    );
    assert_eq!(
        texts(&out, "header1"),
        ["Client Portal | Service agreement"]
    );
    assert_eq!(
        texts(&out, "original:header1"),
        ["Customer Portal | Service agreement"]
    );
    // link targets are as they were
    let links = |f: &str| run(&["read", f, "links"], None).2["links"].clone();
    let (a, b) = (links(&corpus(PORTAL)), links(&out));
    assert_eq!(a[0]["url"], b[0]["url"]);
    assert_eq!(b[0]["text"], "Client Portal");

    let (out, v) = apply(
        dir.path(),
        SURGERY,
        json!([{"op": "delete_paragraph", "from": {"text": "Pilot provisions"}, "to": {"text": "Ongoing services"}, "inclusive": false,
                "track": {"author": "Alice Editor", "date": "2026-07-13T09:00:00Z"}}]),
    );
    assert_eq!(
        v["changed"]["requested"]["tracked_paragraph_deletion"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    assert_eq!(changed(SURGERY, &out), ["word/document.xml"]);
    let (_, _, sec) = run(&["read", &out, "p22-p25"], None);
    let ps = sec["paragraphs"].as_array().unwrap();
    assert_eq!(
        (ps[0]["text"].clone(), ps[3]["text"].clone()),
        (json!("Pilot provisions"), json!("Ongoing services"))
    );
    for p in &ps[1..3] {
        assert_eq!(p["text"], "");
        assert_eq!(p["mark"], "deleted by Alice Editor");
        assert!(p["rich"].as_str().unwrap().ends_with("-]{Alice Editor}"));
    }
    assert_eq!(
        texts(&out, "original:body"),
        texts(&corpus(SURGERY), "original:body")
    );
}

#[test]
fn a_link_target_and_restrict_editing() {
    let dir = tempfile::tempdir().unwrap();
    let (out, v) = apply(
        dir.path(),
        HANDBOOK,
        json!([{"op": "set_hyperlink_target", "target": {"text": "current travel policy"}, "url": "https://example.org/policies/travel-2026"}]),
    );
    assert_eq!(
        changed(HANDBOOK, &out),
        ["word/_rels/document.xml.rels", "word/document.xml"]
    );
    assert!(
        v["changed"]["side_effects"][0]
            .as_str()
            .unwrap()
            .contains("rId10 added"),
        "{v}"
    );
    let (_, _, links) = run(&["read", &out, "links"], None);
    assert_eq!(
        links["links"][0]["url"],
        "https://example.org/policies/travel-2026"
    );
    assert_eq!(
        links["links"][1]["url"],
        "https://example.org/policies/travel-2025"
    );
    assert_eq!(texts(&out, "body"), texts(&corpus(HANDBOOK), "body"));

    let (out, _) = apply(
        dir.path(),
        GAUNTLET,
        json!([{"op": "set_protection", "mode": "trackedChanges", "enforce": true}]),
    );
    assert_eq!(changed(GAUNTLET, &out), ["word/settings.xml"]);
    let (_, _, o) = run(&["outline", &out], None);
    assert_eq!(o["protection"]["mode"], "trackedChanges");
    // now an untracked edit is refused, with the way through
    let edit = json!([{"op": "replace_text", "target": {"text": "draft retention policy"}, "with": "final retention policy"}]);
    let (code, _, v) = run(&["plan", &out, &edit.to_string()], None);
    assert_eq!(code, 2);
    assert_eq!(v["refusal"]["kind"], "protected_content");
    assert_eq!(
        v["refusal"]["options"][0]["ops"][0]["acknowledge_protection"],
        true
    );
    let mut tracked = edit;
    tracked[0]["track"] = json!({"author": "Reviewer"});
    let (code, _, v) = run(&["plan", &out, &tracked.to_string()], None);
    assert_eq!(code, 0, "{v}");
}
