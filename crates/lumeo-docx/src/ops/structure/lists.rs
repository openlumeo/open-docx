//! `restart_numbering`, `continue_numbering`, `set_list_level`.
//!
//! Word numbers a list by counting the paragraphs that name one `w:num`
//! (and, across several `w:num` on one `w:abstractNum`, by counting on). A
//! restart is therefore a new `w:num` on the same `w:abstractNum`, with a
//! `w:startOverride` for the level, given to the paragraph and the items
//! that follow it in its list. Nothing is typed into the text: the labels
//! stay automatic.

use super::{insert_ordered, set_prop, track_ppr, uint, PPR_ORDER};
use crate::anchor::{clip, Anchor, Loaded};
use crate::edit::IdAlloc;
use crate::model::View;
use crate::names::W;
use crate::ops::paragraphs::ensure_ppr;
use crate::ops::OpCtx;
use crate::read::structure::lists::{ListItem, ListRef, Numbering};
use crate::track::Track;
use crate::{invalid, refuse, unsupported, DocxEngine};
use lumeo_core::xmltree::{NodeId, XmlDoc};
use lumeo_core::{FixOption, RefusalKind, Result};
use serde_json::{json, Value};
use std::collections::HashMap;

/// A list paragraph an op names.
struct Item {
    l: Loaded,
    para: usize,
    numbering: Numbering,
    list: ListRef,
    /// Labels of the story's list paragraphs as they are before the op.
    labels: HashMap<NodeId, ListItem>,
}

impl Item {
    fn label_of(&self, para: usize) -> Option<String> {
        self.labels
            .get(&self.l.model.paras[para].node)
            .and_then(|i| i.label.clone())
    }
}

fn labels_of(numbering: &Numbering, l: &Loaded) -> HashMap<NodeId, ListItem> {
    let nodes: Vec<NodeId> = l.model.paras.iter().map(|p| p.node).collect();
    numbering.number(&l.doc, &nodes)
}

/// Resolve `field` to one paragraph that is an automatic list item.
fn list_item(engine: &DocxEngine, op: &Value, field: &str) -> Result<Item> {
    let anchor = Anchor::parse(&op[field], field)?;
    let (l, para) = engine.resolve_paragraph(&anchor, op, field)?;
    let numbering = Numbering::load(engine)?;
    let node = l.model.paras[para].node;
    let text = l.model.paras[para].text(View::Current);
    let Some(list) = numbering.of_para(&l.doc, node) else {
        let typed = text.trim_start().chars().next().is_some_and(|c| {
            c.is_ascii_digit() || "\u{2022}\u{b7}-*(\u{25aa}\u{25cf}o".contains(c)
        });
        return Err(unsupported(format!(
            "{} (\"{}\") is not an automatic list item: it has no list numbering (w:numPr){}. Numbering ops change automatic lists only",
            l.address(para),
            clip(&text, 50),
            if typed {
                "; a number or bullet at its start is typed text, which replace_text changes"
            } else {
                ""
            }
        ))
        .at(field.to_string())
        .with_option(FixOption::call(
            "See the lists in use",
            json!({"tool": "read", "target": "numbering"}),
        )));
    };
    if numbering.abstract_of(&list.num_id).is_none() {
        return Err(unsupported(format!(
            "{} names list {} (w:numId), which the numbering part does not define; there is no list to change",
            l.address(para),
            list.num_id
        ))
        .at(field.to_string()));
    }
    let labels = labels_of(&numbering, &l);
    Ok(Item {
        l,
        para,
        numbering,
        list,
        labels,
    })
}

/// Give a paragraph a list and level of its own (`w:numPr`).
fn set_numpr(doc: &mut XmlDoc, p: NodeId, num_id: &str, level: u32) {
    let ppr = ensure_ppr(doc, p);
    let numpr = match doc.child(ppr, W, "numPr") {
        Some(n) => n,
        None => {
            let n = doc.new_element(ppr, W, "numPr", "w");
            insert_ordered(doc, ppr, n, PPR_ORDER);
            n
        }
    };
    const ORDER: &[&str] = &["ilvl", "numId", "numberingChange", "ins"];
    set_prop(doc, numpr, "ilvl", Some(&level.to_string()), ORDER);
    set_prop(doc, numpr, "numId", Some(num_id), ORDER);
}

/// The paragraphs from `from` on that belong to list `num_id`: the item and
/// the rest of its list.
fn rest_of_list(item: &Item, num_id: &str) -> Vec<(usize, ListRef)> {
    (item.para..item.l.model.paras.len())
        .filter_map(|i| {
            let r = item
                .numbering
                .of_para(&item.l.doc, item.l.model.paras[i].node)?;
            (r.num_id == num_id).then_some((i, r))
        })
        .collect()
}

/// Move paragraphs to another list, recording each change when tracked.
fn move_to_list(
    engine: &mut DocxEngine,
    item: &Item,
    members: &[(usize, ListRef)],
    num_id: &str,
    track: &Option<Track>,
) -> Result<Vec<u64>> {
    let mut revisions = vec![];
    let mut ids = match track {
        Some(_) => Some(IdAlloc::start(engine)?),
        None => None,
    };
    let doc = engine.doc_mut(&item.l.story.part)?;
    for (i, r) in members {
        let p = item.l.model.paras[*i].node;
        if let (Some(t), Some(ids)) = (track, ids.as_mut()) {
            let id = ids.take();
            if track_ppr(doc, p, id, t) {
                revisions.push(id);
            }
        }
        set_numpr(doc, p, num_id, r.level);
    }
    if let Some(i) = ids {
        i.finish(engine);
    }
    Ok(revisions)
}

fn span_text(item: &Item, members: &[(usize, ListRef)]) -> String {
    match (members.first(), members.last()) {
        (Some(a), Some(b)) if a.0 != b.0 => format!(
            "{} to {} ({} list paragraphs)",
            item.l.address(a.0),
            item.l.address(b.0),
            members.len()
        ),
        _ => item.l.address(item.para),
    }
}

pub(super) fn restart_numbering(
    engine: &mut DocxEngine,
    op: &Value,
    ctx: &mut OpCtx,
) -> Result<()> {
    let item = list_item(engine, op, "target")?;
    let track = Track::parse(op)?;
    let start = match op.get("start") {
        None | Some(Value::Null) => 1,
        Some(v) => v.as_i64().filter(|n| (0..=32_767).contains(n)).ok_or_else(|| {
            invalid(format!(
                "\"start\" is the number the item restarts at, a whole number from 0 to 32767; got {v}"
            ))
            .at("start")
        })?,
    };
    let here = item.l.address(item.para);
    let level = item.list.level;
    let shown = item
        .numbering
        .level(&item.list.num_id, level)
        .cloned()
        .unwrap_or_default();
    if shown.fmt == "bullet" {
        return Err(unsupported(format!(
            "{here} is a bulleted item; bullets have no number to restart"
        ))
        .at("target"));
    }
    let Some(part) = item.numbering.part.clone() else {
        return Err(unsupported("the document has no numbering part").at("target"));
    };
    let old_def = &item.numbering.nums[&item.list.num_id];
    let members = rest_of_list(&item, &item.list.num_id);
    // the first item of a list that already starts at this number: nothing to do
    let first_of_list = !(0..item.para).any(|i| {
        item.numbering
            .of_para(&item.l.doc, item.l.model.paras[i].node)
            .is_some_and(|r| r.num_id == item.list.num_id && r.level == level)
    });
    let before_label = item.label_of(item.para);
    let new_id = item
        .numbering
        .nums
        .keys()
        .filter_map(|k| k.trim().parse::<u64>().ok())
        .max()
        .unwrap_or(0)
        + 1;
    let new_id = new_id.to_string();
    let abstract_id = old_def.abstract_id.clone();
    let old_node = old_def.node;

    let numbering_doc = engine.doc_mut(&part)?;
    let root = numbering_doc.root();
    let num = numbering_doc.new_element(root, W, "num", "w");
    numbering_doc.set_attr(num, W, "numId", "w", &new_id);
    let abs = numbering_doc.new_element(num, W, "abstractNumId", "w");
    numbering_doc.set_attr(abs, W, "val", "w", &abstract_id);
    numbering_doc.append(num, abs);
    // the list keeps the look its w:num gave it: level overrides are copied
    let mut placed = false;
    for o in numbering_doc.elements(old_node).collect::<Vec<_>>() {
        if !numbering_doc.is(o, W, "lvlOverride") {
            continue;
        }
        let copy = numbering_doc.deep_clone(o);
        let ilvl = numbering_doc
            .attr(copy, W, "ilvl")
            .and_then(|v| v.trim().parse::<u32>().ok());
        if ilvl == Some(level) {
            placed = true;
            match numbering_doc.child(copy, W, "startOverride") {
                Some(s) => numbering_doc.set_attr(s, W, "val", "w", &start.to_string()),
                None => {
                    let s = numbering_doc.new_element(copy, W, "startOverride", "w");
                    numbering_doc.set_attr(s, W, "val", "w", &start.to_string());
                    numbering_doc.insert(copy, 0, s);
                }
            }
        } else if ilvl.is_some_and(|l| l > level) {
            // deeper levels start over under a restarted item anyway
        }
        numbering_doc.append(num, copy);
    }
    if !placed {
        let o = numbering_doc.new_element(num, W, "lvlOverride", "w");
        numbering_doc.set_attr(o, W, "ilvl", "w", &level.to_string());
        let s = numbering_doc.new_element(o, W, "startOverride", "w");
        numbering_doc.set_attr(s, W, "val", "w", &start.to_string());
        numbering_doc.append(o, s);
        // w:lvlOverride elements are kept in level order
        let later = numbering_doc.elements(num).find(|&k| {
            numbering_doc.is(k, W, "lvlOverride")
                && numbering_doc
                    .attr(k, W, "ilvl")
                    .and_then(|v| v.trim().parse::<u32>().ok())
                    .is_some_and(|l| l > level)
        });
        match later {
            Some(l) => numbering_doc.insert_before(l, o),
            None => numbering_doc.append(num, o),
        }
    }
    // w:num elements follow the abstract lists; w:numIdMacAtCleanup ends the part
    let last_num = numbering_doc
        .elements(root)
        .rfind(|&n| numbering_doc.is(n, W, "num"));
    match last_num {
        Some(l) => numbering_doc.insert_after(l, num),
        None => match numbering_doc.child(root, W, "numIdMacAtCleanup") {
            Some(end) => numbering_doc.insert_before(end, num),
            None => numbering_doc.append(root, num),
        },
    }

    let revisions = move_to_list(engine, &item, &members, &new_id, &track)?;
    let after_label = {
        let l = engine.load(Some(&item.l.story.name))?;
        let numbering = Numbering::load(engine)?;
        l.first().and_then(|l| {
            labels_of(&numbering, l)
                .get(&l.model.paras.get(item.para)?.node)
                .and_then(|i| i.label.clone())
        })
    };
    if first_of_list && before_label.is_some() && before_label == after_label {
        ctx.warn(format!(
            "{here} was already the first item of its list and already showed {}; it now has a list of its own that starts at {start}",
            before_label.clone().unwrap_or_default()
        ));
    }
    let mut after = json!({
        "label": after_label,
        "list": new_id,
        "starts_at": start,
        "same_look_as_list": item.list.num_id,
    });
    if track.is_some() {
        after["revisions"] = json!(revisions);
    }
    ctx.requested(
        here,
        "numbering_restart",
        Some(json!({"label": before_label, "list": item.list.num_id})),
        Some(after),
    );
    if members.len() > 1 {
        ctx.side_effect(
            span_text(&item, &members),
            "list_membership",
            Some(json!(format!("list {}", item.list.num_id))),
            Some(json!(format!(
                "list {new_id}: the items after the restarted one follow it, so their numbers count on from {start}"
            ))),
        );
    }
    ctx.side_effect(
        part,
        "list_definition",
        None,
        Some(json!(format!(
            "w:num {new_id} on w:abstractNum {abstract_id}, level {level} starting at {start}"
        ))),
    );
    Ok(())
}

pub(super) fn continue_numbering(
    engine: &mut DocxEngine,
    op: &Value,
    ctx: &mut OpCtx,
) -> Result<()> {
    let item = list_item(engine, op, "target")?;
    let track = Track::parse(op)?;
    let here = item.l.address(item.para);
    // the list to join
    let join: ListRef = match op.get("from") {
        None | Some(Value::Null) => {
            let before = (0..item.para).rev().find_map(|i| {
                let r = item
                    .numbering
                    .of_para(&item.l.doc, item.l.model.paras[i].node)?;
                let numbered = item
                    .numbering
                    .level(&r.num_id, r.level)
                    .is_some_and(|l| l.fmt != "bullet");
                (r.num_id != item.list.num_id && numbered).then_some(r)
            });
            before.ok_or_else(|| {
                refuse(
                    RefusalKind::TargetNotFound,
                    format!(
                        "no numbered item of another list comes before {here} in {}, so there is no list to continue. Name the list to join with \"from\": a paragraph of that list",
                        item.l.story.name
                    ),
                )
                .at("from")
                .with_option(FixOption::call(
                    "See the lists in use",
                    json!({"tool": "read", "target": "numbering"}),
                ))
            })?
        }
        Some(_) => {
            let from = list_item(engine, op, "from")?;
            if from.l.story.name != item.l.story.name {
                return Err(invalid(format!(
                    "\"from\" is in {} and \"target\" is in {}; a list is continued within one story",
                    from.l.story.name, item.l.story.name
                ))
                .at("from"));
            }
            if from.list.num_id == item.list.num_id {
                return Err(invalid(format!(
                    "{here} already belongs to the same list as {} (list {}); its number already counts on",
                    from.l.address(from.para),
                    item.list.num_id
                ))
                .at("from"));
            }
            from.list
        }
    };
    let members = rest_of_list(&item, &item.list.num_id);
    let before_label = item.label_of(item.para);
    let revisions = move_to_list(engine, &item, &members, &join.num_id, &track)?;
    let after_label = {
        let l = engine.load(Some(&item.l.story.name))?;
        let numbering = Numbering::load(engine)?;
        l.first().and_then(|l| {
            labels_of(&numbering, l)
                .get(&l.model.paras.get(item.para)?.node)
                .and_then(|i| i.label.clone())
        })
    };
    let mut after = json!({"label": after_label, "list": join.num_id});
    if track.is_some() {
        after["revisions"] = json!(revisions);
    }
    ctx.requested(
        here,
        "numbering_continue",
        Some(json!({"label": before_label, "list": item.list.num_id})),
        Some(after),
    );
    if members.len() > 1 {
        ctx.side_effect(
            span_text(&item, &members),
            "list_membership",
            Some(json!(format!("list {}", item.list.num_id))),
            Some(json!(format!("list {}", join.num_id))),
        );
    }
    let same_look = item
        .numbering
        .abstract_of(&join.num_id)
        .map(|a| a.0.to_string())
        == item
            .numbering
            .abstract_of(&item.list.num_id)
            .map(|a| a.0.to_string());
    if !same_look {
        ctx.warn(format!(
            "list {} looks different from list {}: the moved items now take its number format and indents",
            join.num_id, item.list.num_id
        ));
    }
    Ok(())
}

pub(super) fn set_list_level(engine: &mut DocxEngine, op: &Value, ctx: &mut OpCtx) -> Result<()> {
    let level = match op.get("level") {
        Some(v) if v.as_u64().is_some_and(|n| n <= 8) => v.as_u64().unwrap_or(0) as u32,
        other => {
            return Err(invalid(format!(
                "\"level\" is the list level, a whole number from 0 (top level) to 8; got {}",
                other.cloned().unwrap_or(Value::Null)
            ))
            .at("level"))
        }
    };
    let _ = uint; // levels count from 0, unlike rows and columns
    let item = list_item(engine, op, "target")?;
    let track = Track::parse(op)?;
    let here = item.l.address(item.para);
    if level == item.list.level {
        return Err(invalid(format!("{here} is already at level {level} of its list")).at("level"));
    }
    let defined = item.numbering.levels(&item.list.num_id);
    if !defined.contains(&level) {
        let mut refusal = refuse(
            RefusalKind::TargetNotFound,
            format!(
                "list {} defines the levels {} and no level {level}; an item at an undefined level would show no number",
                item.list.num_id,
                defined.iter().map(u32::to_string).collect::<Vec<_>>().join(", ")
            ),
        )
        .at("level");
        if let Some(&deepest) = defined.iter().rfind(|&&d| d != item.list.level) {
            let mut fixed = op.clone();
            fixed["level"] = json!(deepest);
            refusal =
                refusal.with_option(FixOption::ops(format!("Use level {deepest}"), vec![fixed]));
        }
        return Err(refusal);
    }
    let before_label = item.label_of(item.para);
    let member = [(
        item.para,
        ListRef {
            level,
            ..item.list.clone()
        },
    )];
    let revisions = move_to_list(engine, &item, &member, &item.list.num_id, &track)?;
    let after_label = {
        let l = engine.load(Some(&item.l.story.name))?;
        let numbering = Numbering::load(engine)?;
        l.first().and_then(|l| {
            labels_of(&numbering, l)
                .get(&l.model.paras.get(item.para)?.node)
                .and_then(|i| i.label.clone())
        })
    };
    let mut after = json!({"level": level, "label": after_label});
    if track.is_some() {
        after["revisions"] = json!(revisions);
    }
    ctx.requested(
        here,
        "list_level",
        Some(json!({"level": item.list.level, "label": before_label})),
        Some(after),
    );
    ctx.warn("the numbers of the list items after it follow the new level; read the paragraphs again to see their labels");
    Ok(())
}
