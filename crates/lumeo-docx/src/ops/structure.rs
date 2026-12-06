//! Structure: tables (cells, rows, columns, merges), numbering and lists,
//! content controls (fill, data binding), pictures.
//!
//! | file          | ops                                                         |
//! |---------------|-------------------------------------------------------------|
//! | `tables.rs`   | naming a table and a place on its grid; building cells      |
//! | `cells.rs`    | `set_cell`                                                  |
//! | `rows.rs`     | `insert_table_row`, `delete_table_row`                      |
//! | `columns.rs`  | `insert_table_column`, `delete_table_column`                |
//! | `merge.rs`    | `merge_cells`, `split_cell`                                 |
//! | `lists.rs`    | `restart_numbering`, `continue_numbering`, `set_list_level` |
//! | `controls.rs` | `fill_control`, `set_custom_xml`                            |
//! | `images.rs`   | `replace_image`                                             |
//!
//! The models these ops share with the reads live in `read/structure/`.

mod cells;
mod columns;
mod controls;
mod images;
mod lists;
mod merge;
mod rows;
mod tables;

use super::{EditKind, OpSpec};
use crate::invalid;
use crate::names::W;
use lumeo_core::xmltree::{NodeId, XmlDoc};
use lumeo_core::Result;
use serde_json::Value;

pub(super) const OPS: &[OpSpec] = &[
    OpSpec {
        name: "set_cell",
        required: &["table", "row", "col"],
        optional: &["text", "runs", "paragraph", "track"],
        kind: EditKind::Content,
        run: cells::set_cell,
        example: r#"{"op":"set_cell","table":{"text":"Harbour crossing"},"row":4,"col":2,"text":"Closed for repairs"}"#,
        note: "Sets what a table cell reads, by its place on the visual grid. \"table\" is a table id from read tables (t2, header1/t1, t3/r1/c2/t1) or an anchor naming a paragraph inside the table ({\"text\": \"Harbour crossing\"}). \"row\" counts rows from 1 and \"col\" counts grid columns from 1, as read t2 shows them: a cell that spans columns 2-3 is reached by col 2 or 3, a vertically merged cell by any of its rows. Give text (only the characters that differ are rewritten, so labels and units keep their formatting) or runs ([{\"text\": \"Total: \", \"bold\": true}, {\"text\": \"40\"}]). A cell with several non-empty paragraphs needs \"paragraph\": n (the n-th paragraph of the cell); other paragraphs are left alone. Refused: a column the row leaves empty (w:gridBefore / w:gridAfter), and a cell that holds a nested table unless \"paragraph\" is given. \"track\" records the change as a deletion plus an insertion.",
    },
    OpSpec {
        name: "insert_table_row",
        required: &["table"],
        optional: &["before", "after", "like", "cells", "track"],
        kind: EditKind::Content,
        run: rows::insert_table_row,
        example: r#"{"op":"insert_table_row","table":"t2","after":3,"like":2,"cells":["Lighthouse","Tuesdays","Free"]}"#,
        note: "table as in set_cell. before / after: a row number (neither: after the last row). The new row copies the layout of row \"like\" (default: the row it is inserted next to): its cells and their widths, spans and borders, each cell's paragraph formatting and the run formatting of its text. cells: the text of each cell of the new row, left to right (fewer: the rest stay empty). A vertical merge that passes through the insertion point is extended through the new row. \"track\" records the row as a tracked insertion. Row numbers after the new row shift by one.",
    },
    OpSpec {
        name: "delete_table_row",
        required: &["table", "row"],
        optional: &["track"],
        kind: EditKind::Content,
        run: rows::delete_table_row,
        example: r#"{"op":"delete_table_row","table":"t2","row":1}"#,
        note: "Removes one row. A vertically merged cell that starts in the row keeps its content: it moves to the next row, where the merge now starts. Refused: the only row of a table; untracked, a row that anchors a comment or holds a note reference. \"track\" marks the row and its content as a tracked deletion instead. Delete several rows from the bottom up, or mind that later rows move up by one.",
    },
    OpSpec {
        name: "insert_table_column",
        required: &["table"],
        optional: &["before", "after", "like", "cells", "width"],
        kind: EditKind::Content,
        run: columns::insert_table_column,
        example: r#"{"op":"insert_table_column","table":"t2","after":2,"cells":["Height","12 m","30 m"]}"#,
        note: "before / after: a grid column number (neither: after the last column). Every row gets a cell in the new column shaped like its cell in column \"like\" (default: the column it is inserted next to); a cell that spans across the insertion point is widened instead, and so is a w:gridBefore / w:gridAfter gap. w:tblGrid gets the column, and a fixed table width grows by it. width: twentieths of a point (1440 = 1 inch; default: the width of the like column). cells: the text for each row, top to bottom; null for a row that gets no cell of its own.",
    },
    OpSpec {
        name: "delete_table_column",
        required: &["table", "col"],
        optional: &[],
        kind: EditKind::Content,
        run: columns::delete_table_column,
        example: r#"{"op":"delete_table_column","table":"t2","col":3}"#,
        note: "Removes one grid column: cells that cover only that column go, cells that span it get narrower, w:tblGrid and a fixed table width shrink. Refused: the only column, a row that would be left without cells, and cells that anchor a comment or hold a note reference.",
    },
    OpSpec {
        name: "merge_cells",
        required: &["table", "row", "col", "to_row", "to_col"],
        optional: &[],
        kind: EditKind::Content,
        run: merge::merge_cells,
        example: r#"{"op":"merge_cells","table":"t2","row":1,"col":1,"to_row":1,"to_col":3}"#,
        note: "Merges the rectangle from (row, col) to (to_row, to_col) on the visual grid into one cell (w:gridSpan across, w:vMerge down). The content of the merged cells is kept, in reading order, in the top-left cell. The rectangle must hold whole cells: when an existing merged cell reaches outside it, the refusal offers the widened rectangle.",
    },
    OpSpec {
        name: "split_cell",
        required: &["table", "row", "col"],
        optional: &["cols"],
        kind: EditKind::Content,
        run: merge::split_cell,
        example: r#"{"op":"split_cell","table":"t2","row":1,"col":1}"#,
        note: "Without cols: undoes a merge, so the cell at (row, col) becomes one cell per grid column and row it covered; its content stays in the top-left one. With cols: n, a cell that covers one column and one row is divided into n columns: the grid gets the new columns and the cells above and below span them, so only this cell looks divided.",
    },
    OpSpec {
        name: "restart_numbering",
        required: &["target"],
        optional: &["start", "track"],
        kind: EditKind::Content,
        run: lists::restart_numbering,
        example: r#"{"op":"restart_numbering","target":{"text":"Water the seedlings."},"start":1}"#,
        note: "target: one list paragraph (anchor or address). The paragraph starts counting again at start (default 1): it and the items after it that belong to the same list move to a new list with the same appearance (a new w:num on the same w:abstractNum with a w:startOverride for the paragraph's level). Items before it keep their numbers. Refused: a paragraph that is not an automatic list item (typed numbers or bullets are text: use replace_text) and bulleted items. read TARGET shows each item's computed label.",
    },
    OpSpec {
        name: "continue_numbering",
        required: &["target"],
        optional: &["from", "track"],
        kind: EditKind::Content,
        run: lists::continue_numbering,
        example: r#"{"op":"continue_numbering","target":{"text":"Water the seedlings."}}"#,
        note: "The opposite of restart_numbering: target and the items after it in its list join the list of \"from\" (a list paragraph; default: the nearest numbered item before target that belongs to another list), so the count runs on. They take that list's appearance.",
    },
    OpSpec {
        name: "set_list_level",
        required: &["target", "level"],
        optional: &["track"],
        kind: EditKind::Content,
        run: lists::set_list_level,
        example: r#"{"op":"set_list_level","target":"p14","level":1}"#,
        note: "Moves one list paragraph to a level of its list: 0 is the top level, 1 the first sub-level (w:ilvl). The level must be one the list defines. Numbers of the items around it follow, as in Word.",
    },
    OpSpec {
        name: "fill_control",
        required: &["value"],
        optional: &["tag", "title", "control_id", "display"],
        kind: EditKind::FormFill,
        run: controls::fill_control,
        example: r#"{"op":"fill_control","tag":"visit-date","value":"2031-05-17"}"#,
        note: "Fills one content control, named by tag, title (the alias Word shows) or control_id (its id), as read controls lists them. value by the control's type: text / rich_text a string; date \"YYYY-MM-DD\" (stored in w:fullDate, shown in the control's own date format; \"display\" gives the shown text when the format needs month or day names in a language other than English); drop_down one of its choices, by shown text or stored value; combo_box a choice or any text; checkbox true / false (state and box glyph); picture a path to a PNG, JPEG or GIF; repeating_section a list with one entry per item, each an object {tag or title of an inner control: value}. Placeholder text is replaced and its flag cleared; tag, title, id, choices, date format and binding stay. A control bound to custom XML also updates that XML and every other control bound to the same node. Refused: content-locked controls (protected_content), a control holding another control or a table, a binding whose data cannot be found.",
    },
    OpSpec {
        name: "set_custom_xml",
        required: &["xpath", "value"],
        optional: &["store", "prefix_mappings"],
        kind: EditKind::FormFill,
        run: controls::set_custom_xml,
        example: r#"{"op":"set_custom_xml","xpath":"/ns0:trip/ns0:guide","value":"Mara Quill"}"#,
        note: "Sets one value in a custom XML part and refreshes every content control bound to it, so the data and the controls agree. xpath as read controls shows it under bound_to: an absolute path of element names with optional [n] positions, ending in an element or an @attribute. value is the stored value (for a drop-down the choice's value, for a date an ISO date, for a checkbox true / false). store: the part (customXml/item2.xml) or its item id, when several parts fit. prefix_mappings (xmlns:ns0='http://...') only when no control is bound to the path yet.",
    },
    OpSpec {
        name: "replace_image",
        required: &["image"],
        optional: &["path", "data", "width", "height"],
        kind: EditKind::Content,
        run: images::replace_image,
        example: r#"{"op":"replace_image","image":{"text":"Map of the bay:"},"path":"bay-map.png"}"#,
        note: "image: a picture id from read images (img2), an anchor or address naming the paragraph that holds the picture, or the picture's name when only one has it. path (a file; relative paths resolve against the working directory) or data (base64). PNG, JPEG or GIF only. Only this picture changes: when other pictures use the same media part it gets a media part and relationship of its own. Size, position and crop are kept; width / height (\"2in\", \"5cm\", \"120pt\" or EMU as a number) resize it, one alone keeping the new image's proportions.",
    },
];

// ---------------------------------------------------------------- op fields

/// A whole number of at least 1 in field `k`.
pub(super) fn uint(op: &Value, k: &str) -> Result<Option<usize>> {
    match op.get(k) {
        None | Some(Value::Null) => Ok(None),
        Some(v) => v
            .as_u64()
            .filter(|n| *n >= 1 && *n <= 1_000_000)
            .map(|n| Some(n as usize))
            .ok_or_else(|| {
                invalid(format!("\"{k}\" must be a whole number from 1, got {v}")).at(k.to_string())
            }),
    }
}

pub(super) fn need_uint(op: &Value, k: &str) -> Result<usize> {
    uint(op, k)?.ok_or_else(|| invalid(format!("\"{k}\" is missing")).at(k.to_string()))
}

/// A non-empty string in field `k`.
pub(super) fn string(op: &Value, k: &str) -> Result<Option<String>> {
    match op.get(k) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) if !s.is_empty() => Ok(Some(s.clone())),
        Some(other) => Err(
            invalid(format!("\"{k}\" must be a non-empty string, got {other}")).at(k.to_string()),
        ),
    }
}

// ---------------------------------------------------------------- tree helpers

/// Put `child` into `parent` where the schema's child order wants it: before
/// the first child that `order` lists later. Names missing from `order` sort
/// last.
pub(super) fn insert_ordered(doc: &mut XmlDoc, parent: NodeId, child: NodeId, order: &[&str]) {
    let rank = |l: &str| order.iter().position(|x| *x == l).unwrap_or(usize::MAX);
    let mine = rank(doc.local(child));
    let later = doc
        .elements(parent)
        .find(|&c| doc.ns(c) == W && rank(doc.local(c)) > mine);
    match later {
        Some(l) => doc.insert_before(l, child),
        None => doc.append(parent, child),
    }
}

/// Set (or with `None` remove) the `w:val`-carrying child `local` of a
/// property element, keeping the schema's child order.
pub(super) fn set_prop(
    doc: &mut XmlDoc,
    props: NodeId,
    local: &str,
    val: Option<&str>,
    order: &[&str],
) -> NodeId {
    let existing = doc.child(props, W, local);
    match (existing, val) {
        (Some(n), Some(v)) => {
            doc.set_attr(n, W, "val", "w", v);
            n
        }
        (Some(n), None) => n,
        (None, v) => {
            let n = doc.new_element(props, W, local, "w");
            if let Some(v) = v {
                doc.set_attr(n, W, "val", "w", v);
            }
            insert_ordered(doc, props, n, order);
            n
        }
    }
}

pub(super) const PPR_ORDER: &[&str] = &[
    "pStyle",
    "keepNext",
    "keepLines",
    "pageBreakBefore",
    "framePr",
    "widowControl",
    "numPr",
    "suppressLineNumbers",
    "pBdr",
    "shd",
    "tabs",
    "suppressAutoHyphens",
    "kinsoku",
    "wordWrap",
    "overflowPunct",
    "topLinePunct",
    "autoSpaceDE",
    "autoSpaceDN",
    "bidi",
    "adjustRightInd",
    "snapToGrid",
    "spacing",
    "ind",
    "contextualSpacing",
    "mirrorIndents",
    "suppressOverlap",
    "jc",
    "textDirection",
    "textAlignment",
    "textboxTightWrap",
    "outlineLvl",
    "divId",
    "cnfStyle",
    "rPr",
    "sectPr",
    "pPrChange",
];

/// A copy of a paragraph's `w:pPr` for a new paragraph: without the section
/// break, the revision marks and the change record of the original.
pub(super) fn clone_ppr(doc: &mut XmlDoc, p: NodeId) -> Option<NodeId> {
    let ppr = doc.child(p, W, "pPr")?;
    let copy = doc.deep_clone(ppr);
    for c in doc.elements(copy).collect::<Vec<_>>() {
        if doc.is(c, W, "sectPr") || doc.is(c, W, "pPrChange") {
            doc.detach(c);
        } else if doc.is(c, W, "rPr") {
            for m in doc.elements(c).collect::<Vec<_>>() {
                if doc.ns(m) == W
                    && matches!(
                        doc.local(m),
                        "ins" | "del" | "moveFrom" | "moveTo" | "rPrChange"
                    )
                {
                    doc.detach(m);
                }
            }
            if doc.elements(c).next().is_none() {
                doc.detach(c);
            }
        }
    }
    doc.elements(copy).next().is_some().then_some(copy)
}

/// Run properties for text typed into an empty paragraph: a copy of the
/// paragraph mark's (`w:pPr/w:rPr`), as Word takes them.
pub(super) fn mark_rpr(doc: &mut XmlDoc, p: NodeId) -> Option<NodeId> {
    let rpr = doc.path(p, W, &["pPr", "rPr"])?;
    let copy = doc.deep_clone(rpr);
    for m in doc.elements(copy).collect::<Vec<_>>() {
        if doc.ns(m) == W
            && matches!(
                doc.local(m),
                "ins" | "del" | "moveFrom" | "moveTo" | "rPrChange"
            )
        {
            doc.detach(m);
        }
    }
    doc.elements(copy).next().is_some().then_some(copy)
}

/// Record the paragraph's current properties as its "before" state
/// (`w:pPrChange`), so a properties edit that follows is a tracked change.
/// A change record that is already pending is left as it is: it holds the
/// original.
pub(super) fn track_ppr(doc: &mut XmlDoc, p: NodeId, id: u64, track: &crate::track::Track) -> bool {
    let ppr = super::paragraphs::ensure_ppr(doc, p);
    if doc.child(ppr, W, "pPrChange").is_some() {
        return false;
    }
    let change = crate::track::new_revision(doc, ppr, "pPrChange", id, track);
    let old = doc.new_element(ppr, W, "pPr", "w");
    for c in doc.elements(ppr).collect::<Vec<_>>() {
        if doc.is(c, W, "rPr") || doc.is(c, W, "sectPr") {
            continue;
        }
        let copy = doc.deep_clone(c);
        doc.append(old, copy);
    }
    doc.append(change, old);
    doc.append(ppr, change);
    true
}
