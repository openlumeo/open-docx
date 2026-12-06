//! Where new blocks go: `after` / `before` a paragraph or table, or `at`
//! the start or end of a story.

use crate::anchor::{parse_address, Anchor, Loaded, Place, Resolved};
use crate::model::{blocks, story_paragraphs, Block};
use crate::names::W;
use crate::story::Story;
use crate::{invalid, DocxEngine};
use lumeo_core::xmltree::{NodeId, XmlDoc};
use lumeo_core::{FixOption, Result};
use serde_json::{json, Value};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Insert {
    After(NodeId),
    Before(NodeId),
    /// As the last child of this element.
    Append(NodeId),
}

pub(super) struct Slot {
    pub story: Story,
    pub insert: Insert,
    /// The element the new blocks become children of.
    pub parent: NodeId,
    /// The paragraph the place was named by.
    pub anchor: Option<(Loaded, usize)>,
    /// True when the place was given with `after`.
    pub after: bool,
    /// The story's only paragraph when it is empty (a new document, an empty
    /// header): new content takes its place.
    pub blank: Option<NodeId>,
}

fn given(op: &Value, k: &str) -> bool {
    op.get(k).is_some_and(|v| !v.is_null())
}

fn is_block(doc: &XmlDoc, n: NodeId) -> bool {
    doc.is(n, W, "p") || doc.is(n, W, "tbl") || doc.is(n, W, "sdt")
}

/// Step out of wrappers the new blocks should not land in: a block-level
/// revision, and a content control when the anchor is at its edge.
fn outside_wrappers(doc: &XmlDoc, mut node: NodeId, after: bool) -> NodeId {
    loop {
        let Some(parent) = doc.parent(node) else {
            return node;
        };
        if doc.ns(parent) != W {
            return node;
        }
        match doc.local(parent) {
            "ins" | "del" | "moveFrom" | "moveTo" => node = parent,
            "sdtContent" | "customXml" | "smartTag" => {
                let kids: Vec<NodeId> =
                    doc.elements(parent).filter(|&k| is_block(doc, k)).collect();
                let edge = if after { kids.last() } else { kids.first() };
                if edge != Some(&node) {
                    return node;
                }
                node = if doc.local(parent) == "sdtContent" {
                    match doc.parent(parent) {
                        Some(sdt) => sdt,
                        None => return node,
                    }
                } else {
                    parent
                };
            }
            _ => return node,
        }
    }
}

/// True for a paragraph with nothing in it (no text, no section break).
fn is_empty_paragraph(doc: &XmlDoc, p: NodeId) -> bool {
    doc.elements(p).all(|c| doc.is(c, W, "pPr"))
        && doc.path(p, W, &["pPr", "sectPr"]).is_none()
        && doc.path(p, W, &["pPr", "numPr"]).is_none()
}

/// Resolve the place an op names with exactly one of `after`, `before`, `at`.
pub(super) fn resolve(engine: &DocxEngine, op: &Value, op_name: &str) -> Result<Slot> {
    let fields: Vec<&str> = ["after", "before", "at"]
        .into_iter()
        .filter(|k| given(op, k))
        .collect();
    if fields.is_empty() {
        // no place in a document whose body is one empty paragraph (a new
        // document): there is only one place, so the blocks go there
        let body = engine.story("body")?;
        let doc = engine.doc(&body.part)?;
        let empty_body = matches!(
            blocks(&doc, body.root).as_slice(),
            [Block::Para(p)] if is_empty_paragraph(&doc, *p)
        );
        drop(doc);
        if empty_body {
            let mut at_end = op.clone();
            at_end["at"] = json!("end");
            return resolve(engine, &at_end, op_name);
        }
        let with_at = |edge: &str| {
            let mut o = op.clone();
            o["at"] = json!(edge);
            o
        };
        return Err(invalid(format!(
            "{op_name} needs a place: \"after\" / \"before\" (a paragraph as an anchor {{\"text\": \"...\"}} or an address \"p12\", or a table \"t2\") or \"at\" (\"start\" or \"end\" of the body; \"header1/end\" for another story)"
        ))
        .at("after")
        .with_option(FixOption::ops("At the end of the body", vec![with_at("end")]))
        .with_option(FixOption::ops("At the start of the body", vec![with_at("start")])));
    }
    let [field] = fields.as_slice() else {
        return Err(invalid(format!(
            "{op_name} needs exactly one of \"after\" / \"before\" (a paragraph as an anchor {{\"text\": \"...\"}} or an address \"p12\", or a table \"t2\") or \"at\" (\"start\" or \"end\" of the body; \"header1/end\" for another story)"
        ))
        .at("after"));
    };
    let field = *field;
    if field == "at" {
        let spec = op["at"].as_str().unwrap_or_default().trim();
        let (story_name, edge) = match spec.rsplit_once('/') {
            Some((s, e)) => (s, e),
            None => ("body", spec),
        };
        if !matches!(edge, "start" | "end") {
            return Err(invalid(format!(
                "\"at\" must be \"start\" or \"end\" (of the body), or a story and an edge such as \"header1/end\"; got {}",
                op["at"]
            ))
            .at("at"));
        }
        let story = engine.story(story_name)?;
        let doc = engine.doc(&story.part)?;
        let root = story.root;
        let insert = if edge == "start" {
            match doc.elements(root).next() {
                Some(first) => Insert::Before(first),
                None => Insert::Append(root),
            }
        } else {
            match doc.elements(root).rfind(|&c| doc.is(c, W, "sectPr")) {
                Some(sect) => Insert::Before(sect),
                None => Insert::Append(root),
            }
        };
        let blank = match blocks(&doc, root).as_slice() {
            [Block::Para(p)] if is_empty_paragraph(&doc, *p) && doc.parent(*p) == Some(root) => {
                Some(*p)
            }
            _ => None,
        };
        return Ok(Slot {
            story,
            insert,
            parent: root,
            anchor: None,
            after: edge == "end",
            blank,
        });
    }
    let after = field == "after";
    // a table address names the table itself
    if let Some(addr) = op[field].as_str().and_then(parse_address) {
        if let Some(place @ Place::Table(steps)) = &addr.place {
            let story = engine.story(addr.story.as_deref().unwrap_or("body"))?;
            let styles = engine.styles()?;
            let loaded = engine.load_story(&story, &styles)?;
            match loaded.resolve(place, field)? {
                Resolved::Table(tbl) => {
                    let node = outside_wrappers(&loaded.doc, tbl, after);
                    let parent = loaded.doc.parent(node).expect("a table has a parent");
                    return Ok(Slot {
                        story,
                        insert: if after {
                            Insert::After(node)
                        } else {
                            Insert::Before(node)
                        },
                        parent,
                        anchor: None,
                        after,
                        blank: None,
                    });
                }
                Resolved::Paras(_) => {}
                Resolved::Row(..) | Resolved::Cell(_) => {
                    let table: String = steps
                        .iter()
                        .take(1)
                        .map(|(c, n)| format!("{c}{n}"))
                        .collect();
                    return Err(invalid(format!(
                        "\"{field}\" names a table row or cell; blocks go {field} a whole table (\"{table}\") or {field} a paragraph (a paragraph inside the cell puts them in the cell)"
                    ))
                    .at(field.to_string()));
                }
            }
        }
    }
    let anchor = Anchor::parse(&op[field], field)?;
    let (loaded, pi) = engine.resolve_paragraph(&anchor, op, field)?;
    let p = loaded.model.paras[pi].node;
    let node = outside_wrappers(&loaded.doc, p, after);
    let parent = loaded.doc.parent(node).expect("a paragraph has a parent");
    // next to the one empty paragraph of an empty story is the same as "at"
    let root = loaded.story.root;
    let blank = match blocks(&loaded.doc, root).as_slice() {
        [Block::Para(only)]
            if *only == p && node == p && parent == root && is_empty_paragraph(&loaded.doc, p) =>
        {
            Some(p)
        }
        _ => None,
    };
    Ok(Slot {
        story: loaded.story.clone(),
        insert: if after {
            Insert::After(node)
        } else {
            Insert::Before(node)
        },
        parent,
        anchor: Some((loaded, pi)),
        after,
        blank,
    })
}

/// What [`place`] did besides inserting the blocks.
#[derive(Debug, Default)]
pub(super) struct Placed {
    /// Empty paragraphs added so that two tables do not join, or so that a
    /// table is not the last thing in its container.
    pub separators: usize,
    /// One of them stands right after the new blocks.
    pub separator_after: bool,
    /// The empty paragraph the new content replaced.
    pub replaced_blank: bool,
}

/// Insert detached blocks at the slot, in order.
pub(super) fn place(doc: &mut XmlDoc, slot: &Slot, nodes: &[NodeId]) -> Placed {
    let mut placed = Placed::default();
    let (Some(&first), Some(&last)) = (nodes.first(), nodes.last()) else {
        return placed;
    };
    match slot.insert {
        Insert::After(a) => {
            let mut at = a;
            for &n in nodes {
                doc.insert_after(at, n);
                at = n;
            }
        }
        Insert::Before(b) => {
            for &n in nodes {
                doc.insert_before(b, n);
            }
        }
        Insert::Append(parent) => {
            for &n in nodes {
                doc.append(parent, n);
            }
        }
    }
    let parent = doc.parent(first).expect("just inserted");
    let siblings: Vec<NodeId> = doc.elements(parent).collect();
    let pos = |n: NodeId| siblings.iter().position(|&s| s == n).unwrap_or(0);
    let prev = siblings[..pos(first)]
        .iter()
        .rev()
        .copied()
        .find(|&s| is_block(doc, s));
    let next = siblings[pos(last) + 1..]
        .iter()
        .copied()
        .find(|&s| is_block(doc, s));
    let blank = slot.blank.filter(|b| doc.parent(*b).is_some());
    if doc.is(first, W, "tbl") && prev.is_some_and(|p| doc.is(p, W, "tbl")) {
        let sep = doc.new_element(parent, W, "p", "w");
        doc.insert_before(first, sep);
        placed.separators += 1;
    }
    if doc.is(last, W, "tbl") {
        match next {
            Some(n) if !doc.is(n, W, "tbl") => {}
            // between two tables, and after a table that would end its container
            _ => {
                let sep = doc.new_element(parent, W, "p", "w");
                doc.insert_after(last, sep);
                placed.separators += 1;
                placed.separator_after = true;
            }
        }
    }
    if let Some(b) = blank {
        // the empty paragraph stays when a table needs a paragraph after it
        let needed = doc.is(last, W, "tbl") && next == Some(b);
        if !needed {
            doc.detach(b);
            placed.replaced_blank = true;
        }
    }
    placed
}

/// `story/pA-pB` of the paragraphs inside a block now in the tree.
pub(super) fn span(doc: &XmlDoc, story: &Story, block: NodeId) -> Option<(usize, usize)> {
    let paras = story_paragraphs(doc, story.root);
    let mut first = None;
    let mut last = None;
    for (i, &p) in paras.iter().enumerate() {
        if doc.is_ancestor_or_self(block, p) {
            first.get_or_insert(i);
            last = Some(i);
        }
    }
    Some((first?, last?))
}

pub(super) fn address(story: &Story, span: (usize, usize)) -> String {
    if span.0 == span.1 {
        format!("{}/p{}", story.name, span.0 + 1)
    } else {
        format!("{}/p{}-p{}", story.name, span.0 + 1, span.1 + 1)
    }
}
