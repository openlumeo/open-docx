//! The engine on the MIT eval fixtures in tests/corpus/paper-evals.

mod common;

use common::*;
use lumeo_core::xmltree::XmlDoc;
use lumeo_core::{FormatEngine, Package};
use lumeo_docx::DocxEngine;
use serde_json::{json, Value};
use std::path::PathBuf;

fn corpus(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/corpus/paper-evals")
        .join(name)
}

fn open(name: &str) -> lumeo_core::Session {
    session(std::fs::read(corpus(name)).unwrap())
}

fn docx_files() -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = std::fs::read_dir(corpus(""))
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().is_some_and(|e| e == "docx"))
        .collect();
    v.sort();
    assert!(v.len() >= 13, "docx fixtures: {}", v.len());
    v
}

fn changed_parts(s: &lumeo_core::Session) -> Vec<String> {
    s.engine()
        .package()
        .parts_info()
        .into_iter()
        .filter(|p| p.state != "original")
        .map(|p| p.name)
        .collect()
}

const GAUNTLET: &str = "fragmented-target-replacement--eval_fixture_01_perception_gauntlet.docx";

#[test]
fn every_xml_part_of_every_fixture_survives_the_tree_byte_for_byte() {
    let mut parts = 0;
    for path in docx_files() {
        let pkg = Package::open_path(&path).unwrap();
        for name in pkg.part_names() {
            if !(name.ends_with(".xml") || name.ends_with(".rels")) {
                continue;
            }
            let text = pkg.part_str(&name).unwrap();
            let doc = XmlDoc::parse(&text, lumeo_docx::names::classify)
                .unwrap_or_else(|e| panic!("{}: {name}: {e}", path.display()));
            assert!(doc.serialize() == text, "{}: {name}", path.display());
            parts += 1;
        }
    }
    assert!(parts > 150, "{parts} parts checked");
}

#[test]
fn every_fixture_outlines_reads_verifies_and_saves_unchanged() {
    for path in docx_files() {
        let bytes = std::fs::read(&path).unwrap();
        let mut s = session(bytes.clone());
        let name = path.file_name().unwrap().to_string_lossy().to_string();
        for budget in [150usize, 600, 4000] {
            let o = s.engine().outline(budget).unwrap();
            assert!(
                serde_json::to_string(&o).unwrap().len().div_ceil(4) <= budget,
                "{name}: outline over {budget}"
            );
        }
        let stories = s.engine().read("stories", 0, 0).unwrap();
        for st in stories["stories"].as_array().unwrap() {
            let story = st["name"].as_str().unwrap();
            let page = s.engine().read(story, 0, 0).unwrap();
            assert!(page["paragraphs"].is_array(), "{name}: {story}");
            let orig = s.engine().read(&format!("original:{story}"), 0, 0).unwrap();
            assert_eq!(orig["total"], page["total"], "{name}: {story}");
        }
        for list in [
            "comments",
            "revisions",
            "fields",
            "controls",
            "notes",
            "links",
            "images",
            "tables",
            "styles",
            "numbering",
            "protection",
            "parts",
        ] {
            let v = s.engine().read(list, 0, 0).unwrap();
            assert!(v[list].is_array(), "{name}: {list}");
        }
        s.engine().find("the", &Value::Null).unwrap();
        // an empty commit is a no-op down to the byte, and verify passes on it
        s.commit(&[], None).unwrap();
        let report = s.verify().unwrap();
        assert!(
            report.passed,
            "{name}: {}",
            serde_json::to_string(&report).unwrap()
        );
        assert_eq!(s.engine().to_bytes().unwrap(), bytes, "{name}");
    }
}

#[test]
fn the_gauntlet_is_perceived_story_by_story() {
    let s = open(GAUNTLET);
    let o = s.engine().outline(4000).unwrap();
    let stories: Vec<&str> = o["stories"]
        .as_array()
        .unwrap()
        .iter()
        .map(|x| x["name"].as_str().unwrap())
        .collect();
    assert_eq!(
        stories,
        [
            "body",
            "header1",
            "header2",
            "footer1",
            "footer2",
            "footnote:1",
            "endnote:1",
            "comment:ID", // comment stories are one entry with a count
            "textbox:1"
        ]
    );
    assert_eq!(
        o["headings"][0],
        json!({"id": "p4", "level": 1, "text": "Payment clauses"})
    );
    assert_eq!(o["revisions"]["by_author"]["Bob Reviewer"]["del"], 1);
    assert_eq!(
        o["revisions"]["by_author"]["Alice Editor"],
        json!({"ins": 1, "moveFrom": 1, "moveTo": 1})
    );
    assert_eq!(o["comments"]["items"][0]["at"], "body/p11");
    assert_eq!(o["notes"], json!({"footnotes": 1, "endnotes": 1}));
    assert_eq!(o["controls"]["items"][0]["alias"], "PerceptionControl");
    assert_eq!(o["fields"]["kinds"]["PAGE"], 2);

    let p6 = &read(&s, "p6")["paragraphs"][0];
    assert_eq!(
        p6["text"],
        "Primary agreement:advance payment terms \u{2014} payable on receipt."
    );
    assert_eq!(
        p6["rich"],
        "Primary agreement:**advance*** payment*__ terms__ \u{2014} payable on receipt."
    );
    // barriers read as characters
    assert_eq!(
        texts(&s, "p24-p26"),
        [
            "barrier tab left\tbarrier tab right",
            "barrier break left\nbarrier break right",
            "barrier nbhyphen left\u{2011}barrier nbhyphen right"
        ]
    );
    // a moved paragraph: gone from its source in the current view, there in the original
    assert_eq!(texts(&s, "p18"), [""]);
    assert_eq!(
        texts(&s, "original:p18"),
        ["The indemnity clause relocated by tracked move."]
    );
    assert_eq!(texts(&s, "original:p20"), [""]);
    // comment anchor and note reference markers
    assert_eq!(
        read(&s, "p11")["paragraphs"][0]["rich"],
        "[c0:Main-story anchor for the perception comment.:c0]"
    );
    assert_eq!(
        read(&s, "p14")["paragraphs"][0]["rich"],
        "This sentence carries a footnote reference.[^fn1]"
    );
    assert_eq!(
        read(&s, "comments")["comments"][0]["anchor"],
        "Main-story anchor for the perception comment."
    );
    assert_eq!(read(&s, "notes")["notes"][0]["referenced_at"], "body/p14");

    // find: every live story, the folded variant flagged, deleted text only in the original view
    let hits = s
        .engine()
        .find("advance payment terms", &Value::Null)
        .unwrap();
    let at: Vec<&str> = hits["matches"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| m["at"].as_str().unwrap())
        .collect();
    assert_eq!(
        at,
        [
            "body/p6",
            "body/p7",
            "body/p12",
            "body/p17",
            "header1/p1",
            "header2/p1",
            "comment:0/p1",
            "textbox:1/p1"
        ]
    );
    assert_eq!(hits["matches"][0]["section"], "Payment clauses");
    assert_eq!(hits["matches"][7]["in"], "body");
    let folded = s
        .engine()
        .find("Advance  Payment Terms", &Value::Null)
        .unwrap();
    // other spellings are found but listed apart from the exact matches
    assert_eq!(folded["count"], 0);
    assert_eq!(folded["variants"].as_array().map(|a| a.len()), Some(8));
    assert_eq!(
        s.engine()
            .find("Advance  Payment Terms", &json!({"match": "exact"}))
            .unwrap()["count"],
        0
    );
    let orig = s
        .engine()
        .find(
            "advance payment terms",
            &json!({"view": "original", "story": "body"}),
        )
        .unwrap();
    assert_eq!(orig["count"], 4);
    assert!(orig["matches"][3]["context"]
        .as_str()
        .unwrap()
        .contains("historical"));
    let one = s
        .engine()
        .find("advance", &json!({"section": "Story census"}))
        .unwrap();
    assert_eq!(one["count"], 1);
    assert_eq!(
        kind(&s.engine().find("x", &json!({"colour": 1})).unwrap_err()),
        "invalid_op"
    );
}

#[test]
fn replace_everywhere_in_the_gauntlet_touches_only_the_live_stories() {
    let mut s = open(GAUNTLET);
    commit(
        &mut s,
        json!({"op": "replace_text", "target": {"text": "advance payment terms"}, "with": "advance settlement terms", "all": true}),
    );
    let mut changed = changed_parts(&s);
    changed.sort();
    assert_eq!(
        changed,
        [
            "word/comments.xml",
            "word/document.xml",
            "word/header1.xml",
            "word/header2.xml"
        ]
    );
    let xml = main(&s);
    assert!(xml.contains("<w:delText>advance payment terms historical</w:delText>"));
    assert!(xml.contains("\u{201c}ADVANCE\u{a0}PAYMENT\u{2014}TERMS\u{201d}"));
    assert!(xml.contains(r#"<w:ins w:id="411" w:author="Alice Editor" w:date="2026-07-13T09:00:00Z"><w:r><w:t>advance settlement terms current</w:t></w:r></w:ins>"#));
    assert_eq!(
        s.engine()
            .find("advance payment terms", &json!({"match": "exact"}))
            .unwrap()["count"],
        0
    );
    verify_passes(&s);
}

#[test]
fn a_tracked_edit_gets_ids_above_every_id_in_the_document() {
    let mut s = open("tracked-terminology-update--portal-agreement.docx");
    commit(
        &mut s,
        json!({"op": "replace_text", "target": {"text": "Customer Portal"}, "with": "Client Portal", "all": true,
               "track": {"author": "Casey Approver", "date": "2026-07-13T09:00:00Z"}}),
    );
    let revs = read(&s, "revisions");
    let ids: Vec<u64> = revs["revisions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["id"].as_str().unwrap().parse().unwrap())
        .collect();
    assert_eq!(ids.len(), 16);
    let mut sorted = ids.clone();
    sorted.sort_unstable();
    sorted.dedup();
    assert_eq!(sorted.len(), 16, "unique: {ids:?}");
    assert_eq!(sorted[..2], [41, 42]);
    assert_eq!(changed_parts(&s), ["word/document.xml", "word/header1.xml"]);
    // the header's ids continue the document's
    assert!(part(&s, "word/header1.xml").contains(r#"<w:del w:id="55" w:author="Casey Approver""#));
    verify_passes(&s);
    // only the differently capitalized "Customer portal" is left
    let left = s.engine().find("Customer Portal", &Value::Null).unwrap();
    assert_eq!(
        (
            left["count"].clone(),
            left["variants"].as_array().map(|a| a.len())
        ),
        (json!(0), Some(1))
    );
    assert_eq!(
        s.engine()
            .find("Customer Portal", &json!({"match": "exact"}))
            .unwrap()["count"],
        0
    );
    assert_eq!(
        read(&s, "p4")["paragraphs"][0]["rich"],
        "Open the [[-Customer-]{Casey Approver}[+Client+]{Casey Approver} Portal](https://example.org/customer-portal) for account details."
    );
    assert_eq!(
        s.engine()
            .find(
                "Customer Portal",
                &json!({"view": "original", "match": "exact"})
            )
            .unwrap()["count"],
        7
    );
}

#[test]
fn engine_is_what_the_package_says() {
    let pkg = Package::open_path(corpus(GAUNTLET)).unwrap();
    let e = DocxEngine::from_package(pkg).unwrap();
    assert_eq!(e.format(), "docx");
    assert_eq!(e.main_part(), "word/document.xml");
    let schema = e.op_schema();
    assert_eq!(schema["format"], "docx");
    let ops: Vec<&str> = schema["ops"]
        .as_array()
        .unwrap()
        .iter()
        .map(|o| o["op"].as_str().unwrap())
        .collect();
    // the foundation ops come first; later feature areas add theirs after
    assert_eq!(
        ops[..5],
        [
            "replace_text",
            "insert_paragraph",
            "delete_paragraph",
            "set_hyperlink_target",
            "set_protection"
        ]
    );
    assert_eq!(lumeo_docx::op_fields().len(), ops.len());
    // an xlsx is not a Word document
    let xlsx = Package::open_path(corpus("revenue-plan-row-insertion--revenue-plan.xlsx")).unwrap();
    assert!(DocxEngine::from_package(xlsx).is_err());
}
