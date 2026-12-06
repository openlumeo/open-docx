//! Structure: the `tables`, `controls`, `images` and `numbering` listings,
//! the checks on them, and the models the structure ops share with the reads.
//!
//! | file            | what it knows                                             |
//! |-----------------|-----------------------------------------------------------|
//! | `tables.rs`     | table ids, the visual grid, merge chains                  |
//! | `lists.rs`      | `numbering.xml`, list membership, computed list labels    |
//! | `controls.rs`   | content controls: kind, value, items, lock, date pictures |
//! | `binding.rs`    | custom XML stores and the XPath subset of `w:dataBinding` |
//! | `data.rs`       | `read data`: stored values and the controls that show them |
//! | `images.rs`     | pictures, the media parts behind them, image sniffing     |

pub(crate) mod binding;
pub(crate) mod controls;
pub(crate) mod data;
pub(crate) mod images;
pub(crate) mod lists;
pub(crate) mod tables;

use super::{CheckSpec, ReadTarget};
use serde_json::json;

pub(super) const TARGETS: &[ReadTarget] = &[
    ReadTarget {
        name: "tables",
        about: "tables with their size, merges and first row",
        list: tables::list,
        summary: Some(
            |items| json!({"count": items.len(), "items": items.iter().map(|i| json!({"id": i["id"], "rows": i["rows"], "cols": i["cols"], "at": i["at"]})).collect::<Vec<_>>()}),
        ),
    },
    ReadTarget {
        name: "controls",
        about:
            "content controls with tag, title (alias), type, value, choices, lock and data binding",
        list: controls::list,
        summary: Some(|items| {
            json!({"count": items.len(), "items": items.iter().map(|i| {
                let mut v = json!({"at": i["at"], "type": i["type"]});
                for k in ["alias", "tag"] {
                    if let Some(x) = i.get(k) {
                        v[k] = x.clone();
                    }
                }
                v
            }).collect::<Vec<_>>()})
        }),
    },
    ReadTarget {
        name: "data",
        about: "values stored in custom XML (the data controls are bound to): path, value, the controls that show it, and where the same value is stored again",
        list: data::list,
        summary: Some(data::summary),
    },
    ReadTarget {
        name: "images",
        about: "pictures with their place, size, media part and whether that part is shared",
        list: images::list,
        summary: Some(|items| json!({"count": items.len()})),
    },
    ReadTarget {
        name: "numbering",
        about: "numbered and bulleted lists in use: levels, formats, starts, first and last label",
        list: lists::list,
        summary: Some(|items| json!({"lists": items.len()})),
    },
];

pub(super) const CHECKS: &[CheckSpec] = &[
    CheckSpec {
        name: "docx.table_grid",
        ok: "every table row covers its table's grid",
        failed: "table rows do not cover the grid of their table",
        run: tables::check_grid,
    },
    CheckSpec {
        name: "docx.table_merges",
        ok: "every vertically merged cell continues a cell above it",
        failed: "vertical merges are broken",
        run: tables::check_merges,
    },
    CheckSpec {
        name: "docx.numbering",
        ok: "every list paragraph uses a list that is defined",
        failed: "list paragraphs use lists that are not defined",
        run: lists::check,
    },
    CheckSpec {
        name: "docx.controls",
        ok: "content controls agree with their own settings (choices, checkbox state, ids)",
        failed: "content controls disagree with their own settings",
        run: controls::check,
    },
    CheckSpec {
        name: "docx.bound_controls",
        ok: "controls bound to custom XML show the value stored there",
        failed: "controls bound to custom XML show something else than the stored value",
        run: controls::check_bound,
    },
    CheckSpec {
        name: "docx.images",
        ok: "every picture resolves to a media part with a content type",
        failed: "pictures do not resolve to a typed media part",
        run: images::check,
    },
];
