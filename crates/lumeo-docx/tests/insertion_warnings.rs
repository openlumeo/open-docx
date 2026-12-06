//! An untracked edit inside another author's pending insertion is made in
//! place, as Word does with Track Changes off, so the new text becomes part
//! of that author's revision. The receipt says so, naming the revision and
//! its author, for every op that edits text in place.

mod common;

use common::*;
use serde_json::json;

const ANA: &str = r#"<w:p><w:r><w:t xml:space="preserve">The fee is </w:t></w:r><w:ins w:id="1" w:author="Ana Ferreira"><w:r><w:t xml:space="preserve">fifty </w:t></w:r></w:ins><w:r><w:t>dollars.</w:t></w:r></w:p>"#;

/// The one warning about pending insertion `id` by Ana Ferreira.
fn insertion_warning(warnings: &[String], id: &str) -> String {
    let mine: Vec<&String> = warnings
        .iter()
        .filter(|w| w.contains(&format!("insertion {id} by Ana Ferreira")))
        .collect();
    assert_eq!(mine.len(), 1, "{warnings:#?}");
    mine[0].clone()
}

#[test]
fn replacing_text_inside_a_pending_insertion_warns() {
    let mut s = doc(ANA).session();
    let r = commit(
        &mut s,
        json!({"op": "replace_text", "target": {"text": "fifty"}, "with": "sixty"}),
    );
    let w = insertion_warning(&r.warnings, "1");
    assert!(w.starts_with("body/p1: 'fifty' -> 'sixty'"), "{w}");
    assert!(w.contains("accepted or rejected with that revision"), "{w}");
    // the tracked form of the op is offered in the text
    assert!(w.contains(r#""track": {"author": "#), "{w}");
    // the behaviour is Word's: the new text is inside Ana's insertion
    assert!(main(&s).contains(r#"<w:ins w:id="1" w:author="Ana Ferreira"><w:r><w:t xml:space="preserve">sixty </w:t></w:r></w:ins>"#), "{}", main(&s));
    verify_passes(&s);
}

#[test]
fn removing_text_inside_a_pending_insertion_warns() {
    let mut s = doc(ANA).session();
    let r = commit(
        &mut s,
        json!({"op": "replace_text", "target": {"text": "fifty dollars"}, "with": "dollars"}),
    );
    let w = insertion_warning(&r.warnings, "1");
    assert!(
        w.contains("removes 'fifty ' from pending insertion 1"),
        "{w}"
    );
    assert!(w.contains("untracked"), "{w}");
    assert!(w.contains(r#""track""#), "{w}");
}

#[test]
fn edits_outside_insertions_and_tracked_edits_do_not_warn() {
    let mut s = doc(ANA).session();
    let r = commit(
        &mut s,
        json!({"op": "replace_text", "target": {"text": "dollars"}, "with": "euros"}),
    );
    assert!(
        r.warnings.iter().all(|w| !w.contains("insertion")),
        "{:?}",
        r.warnings
    );
    let r = commit(
        &mut s,
        json!({"op": "replace_text", "target": {"text": "fifty"}, "with": "sixty", "track": {"author": "Rowan Hale"}}),
    );
    assert!(
        r.warnings.iter().all(|w| !w.contains("insertion 1")),
        "{:?}",
        r.warnings
    );
}

#[test]
fn a_table_cell_inside_a_pending_insertion_warns() {
    let body = r#"<w:tbl><w:tblGrid><w:gridCol w:w="4000"/></w:tblGrid><w:tr><w:tc><w:p><w:r><w:t xml:space="preserve">Fee: </w:t></w:r><w:ins w:id="3" w:author="Ana Ferreira"><w:r><w:t>fifty</w:t></w:r></w:ins></w:p></w:tc></w:tr></w:tbl><w:p/>"#;
    let mut s = doc(body).session();
    let r = commit(
        &mut s,
        json!({"op": "set_cell", "table": "t1", "row": 1, "col": 1, "text": "Fee: sixty"}),
    );
    let w = insertion_warning(&r.warnings, "3");
    assert!(w.contains(r#""track""#), "{w}");
}

#[test]
fn a_note_inside_a_pending_insertion_warns() {
    let body = r#"<w:p><w:r><w:t>Text.</w:t></w:r><w:r><w:rPr><w:vertAlign w:val="superscript"/></w:rPr><w:footnoteReference w:id="1"/></w:r></w:p>"#;
    let mut s = doc(body)
        .footnotes(r#"<w:footnote w:id="1"><w:p><w:r><w:footnoteRef/></w:r><w:ins w:id="4" w:author="Ana Ferreira"><w:r><w:t xml:space="preserve"> Kept on file.</w:t></w:r></w:ins></w:p></w:footnote>"#)
        .session();
    let r = commit(
        &mut s,
        json!({"op": "edit_note", "note": "footnote:1", "text": "Kept in the archive."}),
    );
    let w = insertion_warning(&r.warnings, "4");
    assert!(w.starts_with("footnote:1: "), "{w}");
    assert!(w.contains(r#""track""#), "{w}");
}

#[test]
fn a_comment_inside_a_pending_insertion_warns_without_offering_track() {
    let body = r#"<w:p><w:commentRangeStart w:id="0"/><w:r><w:t>Text.</w:t></w:r><w:commentRangeEnd w:id="0"/><w:r><w:commentReference w:id="0"/></w:r></w:p>"#;
    let mut s = doc(body)
        .comments(r#"<w:comment w:id="0" w:author="Cy" w:initials="C"><w:p><w:r><w:t xml:space="preserve">Please </w:t></w:r><w:ins w:id="5" w:author="Ana Ferreira"><w:r><w:t>check</w:t></w:r></w:ins></w:p></w:comment>"#)
        .session();
    let r = commit(
        &mut s,
        json!({"op": "edit_comment", "comment": 0, "text": "Please confirm"}),
    );
    let w = insertion_warning(&r.warnings, "5");
    assert!(w.starts_with("comment 0: "), "{w}");
    // edit_comment takes no "track": the warning does not offer it
    assert!(!w.contains(r#""track""#), "{w}");
}

#[test]
fn a_field_result_inside_a_pending_insertion_warns() {
    let body = r#"<w:p><w:r><w:t xml:space="preserve">See </w:t></w:r><w:fldSimple w:instr=" PAGE "><w:ins w:id="6" w:author="Ana Ferreira"><w:r><w:t>3</w:t></w:r></w:ins></w:fldSimple></w:p>"#;
    let mut s = doc(body).session();
    let r = commit(
        &mut s,
        json!({"op": "set_field_result", "field": "f1", "result": "4"}),
    );
    let w = insertion_warning(&r.warnings, "6");
    assert!(!w.contains(r#""track""#), "{w}");
}
