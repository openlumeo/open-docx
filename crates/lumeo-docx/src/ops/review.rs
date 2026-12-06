//! Review surfaces: comments (add, reply, resolve, edit, delete), footnotes
//! and endnotes, fields (insert, stored result, update on open), captions,
//! cross-references and bookmarks.
//!
//! | file                 | ops                                                   |
//! |----------------------|-------------------------------------------------------|
//! | `review/comments.rs` | `add_comment`, `reply_comment`, `resolve_comment`, `edit_comment`, `delete_comment` |
//! | `review/notes.rs`    | `add_note`, `edit_note`, `delete_note`                |
//! | `review/fields.rs`   | `insert_field`, `set_field_result`, `update_fields_on_open` |
//! | `review/captions.rs` | `add_caption`, `insert_cross_reference`, `add_bookmark` |
//! | `review/place.rs`    | where an inline insertion goes (never inside a field's stored result) |
//! | `review/parts.rs`    | new parts, styles, ids, namespace declarations        |
//!
//! The listings these ops are read back through (`comments`, `notes`,
//! `fields`, `bookmarks`) and their verify checks are in `read/review.rs`.

mod captions;
mod comments;
pub(crate) use comments::{comment_paragraph_ids, sync_thread_keys};
mod fields;
mod notes;
mod parts;
mod place;

use super::{EditKind, OpSpec};
use crate::anchor::Loaded;
use crate::model::{ItemKind, Mark};
use crate::names::W;
use crate::DocxEngine;
use lumeo_core::FixOption;
use serde_json::{json, Value};

/// For an op that cannot remove paragraphs because comments or notes are
/// anchored in them (`delete_paragraph`): the ops that delete those comment
/// threads and notes, followed by the op itself.
pub(super) fn removal_fix(
    engine: &DocxEngine,
    loaded: &Loaded,
    paras: &[usize],
    op: &Value,
) -> Option<FixOption> {
    let set = crate::read::review::comment_set(engine).ok()?;
    let mut ops: Vec<Value> = vec![];
    let mut push = |v: Value| {
        if !ops.contains(&v) {
            ops.push(v);
        }
    };
    for &i in paras {
        for it in loaded.model.paras[i]
            .items
            .iter()
            .filter(|it| !it.is_deleted())
        {
            let id = loaded.doc.attr(it.node, W, "id").unwrap_or_default();
            match it.kind {
                ItemKind::Mark(Mark::CommentRef | Mark::CommentStart | Mark::CommentEnd) => {
                    let root = &set.root_of(&id)?.id;
                    let root = root
                        .parse::<i64>()
                        .map_or_else(|_| json!(root), |n| json!(n));
                    push(json!({"op": "delete_comment", "comment": root}));
                }
                ItemKind::Mark(Mark::FootnoteRef) => {
                    push(json!({"op": "delete_note", "note": format!("footnote:{id}")}));
                }
                ItemKind::Mark(Mark::EndnoteRef) => {
                    push(json!({"op": "delete_note", "note": format!("endnote:{id}")}));
                }
                _ => {}
            }
        }
    }
    if ops.is_empty() {
        return None;
    }
    let n = ops.len();
    ops.push(op.clone());
    Some(FixOption::ops(
        format!(
            "Delete the {n} comment thread(s) and note(s) anchored there, then the paragraph(s)"
        ),
        ops,
    ))
}

pub(super) const OPS: &[OpSpec] = &[
    OpSpec {
        name: "add_comment",
        required: &["target", "text", "author"],
        optional: &["initials", "date"],
        kind: EditKind::Comment,
        run: comments::add_comment,
        example: r#"{"op":"add_comment","target":{"text":"late returns","in":"Borrowing"},"text":"Should the fine be waived for children?","author":"Ivo Brandt","initials":"IB","date":"2031-03-02T09:00:00Z"}"#,
        note: "target is an anchor naming the words to comment on (one occurrence, inside one paragraph), or an address of whole paragraphs (\"p12\", \"p3-p5\"). The comment covers exactly that text. text may hold line breaks: each line is a paragraph of the comment. Without \"initials\" the first letters of the author's names are used; without \"date\" none is written. The comments part, its content type and relationship are created when the document has none; a new comment is formatted like the comments already there. Comments cannot be anchored in headers, footers or other comments. Read them back with: read FILE comments.",
    },
    OpSpec {
        name: "reply_comment",
        required: &["comment", "text", "author"],
        optional: &["initials", "date"],
        kind: EditKind::Comment,
        run: comments::reply_comment,
        example: r#"{"op":"reply_comment","comment":4,"text":"Yes, up to age twelve.","author":"Ivo Brandt","date":"2031-03-02T09:00:00Z"}"#,
        note: "comment names the comment to answer: its id from read comments (4), or {\"text\": words in the comment, \"author\"?: name} when that names exactly one. The reply joins that comment's thread (an answer to a reply joins the same thread, as in Word) and covers the same text of the document.",
    },
    OpSpec {
        name: "resolve_comment",
        required: &["comment"],
        optional: &["resolved"],
        kind: EditKind::Comment,
        run: comments::resolve_comment,
        example: r#"{"op":"resolve_comment","comment":4}"#,
        note: "Marks the thread of this comment resolved; \"resolved\": false reopens it. A thread is resolved as a whole: naming a reply sets the state of its thread.",
    },
    OpSpec {
        name: "edit_comment",
        required: &["comment"],
        optional: &["text", "append"],
        kind: EditKind::Comment,
        run: comments::edit_comment,
        example: r#"{"op":"edit_comment","comment":{"text":"Should the fine be waived"},"append":"The board meets on Thursday."}"#,
        note: "Give exactly one of text (the comment's new text; it replaces all of it) or append (a new paragraph after its last one; the existing text stays). Line breaks separate paragraphs. Author, date, replies and the commented text are untouched. To change a few words inside a comment, replace_text with \"story\": \"comment:ID\" works too.",
    },
    OpSpec {
        name: "delete_comment",
        required: &["comment"],
        optional: &["thread"],
        kind: EditKind::Comment,
        run: comments::delete_comment,
        example: r#"{"op":"delete_comment","comment":4}"#,
        note: "Naming the first comment of a thread deletes the thread: that comment and every reply. Naming a reply deletes only that reply; with \"thread\": true the whole thread it belongs to. The comments' marks in the text, their thread records and ids go with them; the commented text and every other comment stay as they are.",
    },
    OpSpec {
        name: "add_note",
        required: &["kind", "text"],
        optional: &["after", "before", "track"],
        kind: EditKind::Content,
        run: notes::add_note,
        example: r#"{"op":"add_note","kind":"footnote","after":{"text":"reading room"},"text":"Closed on public holidays."}"#,
        note: "kind is footnote or endnote. Give one of after / before: an anchor whose words the reference mark follows (or precedes), or the address of a paragraph (its end or start). The body text only. The note is formatted like the document's existing notes; in a document without notes the notes part, its separators and the note styles are created. Word numbers notes by their position, so no number is given. \"track\" records the reference and the note text as a tracked insertion. Read notes back with: read FILE notes.",
    },
    OpSpec {
        name: "edit_note",
        required: &["note", "text"],
        optional: &["track"],
        kind: EditKind::Content,
        run: notes::edit_note,
        example: r#"{"op":"edit_note","note":"footnote:2","text":"Open until 8 pm on Fridays."}"#,
        note: "note is the note's story name from read notes (footnote:2, endnote:1). Replaces the note's text; its number and reference stay. Only the characters that differ are rewritten; \"track\" records them as a revision. Notes of several paragraphs are edited with replace_text / insert_paragraph / delete_paragraph in the note's story.",
    },
    OpSpec {
        name: "delete_note",
        required: &["note"],
        optional: &["track"],
        kind: EditKind::Content,
        run: notes::delete_note,
        example: r#"{"op":"delete_note","note":"endnote:1"}"#,
        note: "Removes the note and its reference mark from the text; the surrounding text is untouched. With \"track\" the reference mark is recorded as a tracked deletion and the note stays until that deletion is accepted.",
    },
    OpSpec {
        name: "insert_field",
        required: &["field"],
        optional: &[
            "after",
            "before",
            "bookmark",
            "format",
            "levels",
            "result",
            "text_before",
            "track",
        ],
        kind: EditKind::Content,
        run: fields::insert_field,
        example: r#"{"op":"insert_field","after":{"text":"Printed on:"},"field":"DATE","format":"d MMMM yyyy","text_before":" "}"#,
        note: "field is a Word field name (PAGE, NUMPAGES, DATE, TIME, REF, PAGEREF, TOC, SEQ, STYLEREF, AUTHOR, TITLE, FILENAME, ...) or a whole instruction (\"STYLEREF \\\"Heading 1\\\"\"). With a bare name: \"format\" is the date picture of DATE / TIME fields; \"bookmark\" the target of REF / PAGEREF / NOTEREF (it must exist; the field is written plain, with no switch: give a whole instruction such as \"REF Name \\\\h\" for one); \"levels\" the heading levels of a TOC (default \"1-3\"). Give one of after / before: an anchor (the field goes right after or before those words; after words that end a paragraph it goes at the paragraph's end) or the address of a paragraph (its end or start). \"text_before\" is written between the anchor and the field, e.g. a space. A TOC is written as a paragraph of its own after / before the anchor's paragraph. The stored result is what can be known without Word (a REF shows its bookmark's text; PAGE, NUMPAGES and PAGEREF a stand-in number; DATE and others nothing) unless \"result\" gives it; the field is marked dirty so Word recomputes it on open. A place inside another field's stored result is refused.",
    },
    OpSpec {
        name: "set_field_result",
        required: &["field", "result"],
        optional: &[],
        kind: EditKind::Content,
        run: fields::set_field_result,
        example: r#"{"op":"set_field_result","field":{"paragraph":"p14","kind":"REF"},"result":"Borrowing rules"}"#,
        note: "Rewrites the stored (cached) result of one field; its instruction is untouched. field is the field's id from read fields (\"f3\", \"footer1/f1\": the n-th field of its story, so ids shift when a field is added before) or {\"paragraph\"?: \"p14\", \"kind\"?: \"REF\", \"instruction\"?: words in it, \"result\"?: words in the current result, \"story\"?, \"occurrence\"?} naming exactly one. Use it only when the stored text itself must change: Word overwrites it with the computed value the next time the field updates. Text next to a field is edited with replace_text, which never touches the field.",
    },
    OpSpec {
        name: "update_fields_on_open",
        required: &[],
        optional: &["enabled"],
        kind: EditKind::Settings,
        run: fields::update_fields_on_open,
        example: r#"{"op":"update_fields_on_open"}"#,
        note: "Sets the document setting that makes Word recompute every field (page numbers, dates, cross-references, tables of contents) when the file is opened; Word asks the reader to confirm. A warning lists the references whose bookmark is missing, because the update turns their stored text into an error. \"enabled\": false removes it.",
    },
    OpSpec {
        name: "add_caption",
        required: &["target", "label"],
        optional: &["text", "position", "separator", "track"],
        kind: EditKind::Content,
        run: captions::add_caption,
        example: r#"{"op":"add_caption","target":{"text":"Floor plan:"},"label":"Figure","text":"Ground floor"}"#,
        note: "target is the paragraph that holds the figure (an anchor or address) or a table (\"t2\"). The caption is a new paragraph in the Caption style reading LABEL N: text, where N is a SEQ field numbered after the captions of that label before it; later captions of the label are renumbered. position is \"below\" (default for a paragraph) or \"above\" (default for a table); separator defaults to \": \". The Caption style is added when the document lacks it. Paragraph ids after the caption shift by one. Refer to it with insert_cross_reference.",
    },
    OpSpec {
        name: "insert_cross_reference",
        required: &["to"],
        optional: &["after", "before", "show", "text_before", "track"],
        kind: EditKind::Content,
        run: captions::insert_cross_reference,
        example: r#"{"op":"insert_cross_reference","after":{"text":"as shown in"},"to":"FloorPlan","text_before":" "}"#,
        note: "Inserts a live reference (a REF field) at after / before (as in insert_field). to is the name of an existing bookmark, or {\"caption\": words of a caption} to refer to a caption's label and number (\"Figure 2\"): a hidden _Ref bookmark is put around them when there is none. show is \"text\" (default: the target's text) or \"page\" (its page number, a PAGEREF field). It is written with \\\\h (a link to the target), as Word's Cross-reference dialog does. The stored result is the target's current text; the field is marked dirty so Word refreshes it. To refer to other text, add_bookmark first.",
    },
    OpSpec {
        name: "add_bookmark",
        required: &["target", "name"],
        optional: &[],
        kind: EditKind::Content,
        run: captions::add_bookmark,
        example: r#"{"op":"add_bookmark","target":{"text":"reading room","in":"Rooms"},"name":"ReadingRoom"}"#,
        note: "Puts a bookmark around the words an anchor names (one occurrence, inside one paragraph) or around a whole paragraph (an address). name starts with a letter and holds letters, digits and underscores (at most 40); it must not exist yet. The text itself is unchanged. Read them back with: read FILE bookmarks.",
    },
];
