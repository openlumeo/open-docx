//! `read data`: the values stored in the document's custom XML parts (the data
//! that content controls are bound to), one entry per value, with the controls
//! that show it. A value stored at several places is listed with all of them,
//! so a reader sees at once that, for example, one name is kept twice.

use super::binding::{value, XNode};
use super::controls::{all, place};
use crate::read::ReadCtx;
use lumeo_core::xmltree::{NodeId, XmlDoc};
use lumeo_core::Result;
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashMap};

/// A value of a store: its path written with local names (`/root/client/@name`),
/// the node, and its text.
struct Entry {
    part: String,
    path: String,
    node: XNode,
    value: String,
}

fn walk(doc: &XmlDoc, n: NodeId, path: &str, part: &str, out: &mut Vec<Entry>) {
    for a in &doc.el(n).attrs {
        if a.name == "xmlns" || a.name.starts_with("xmlns:") {
            continue;
        }
        out.push(Entry {
            part: part.to_string(),
            path: format!("{path}/@{}", a.local()),
            node: XNode::Attribute(n, a.name.clone()),
            value: a.value(),
        });
    }
    let kids: Vec<NodeId> = doc.elements(n).collect();
    if kids.is_empty() {
        // an empty element whose attributes were listed holds no value of its own
        let own = value(doc, &XNode::Element(n));
        if own.trim().is_empty()
            && doc
                .el(n)
                .attrs
                .iter()
                .any(|a| a.name != "xmlns" && !a.name.starts_with("xmlns:"))
        {
            return;
        }
        out.push(Entry {
            part: part.to_string(),
            path: path.to_string(),
            node: XNode::Element(n),
            value: value(doc, &XNode::Element(n)),
        });
        return;
    }
    // a position only where siblings share a name, as an XPath would need it
    let mut count: HashMap<&str, usize> = HashMap::new();
    for &k in &kids {
        *count.entry(doc.local(k)).or_default() += 1;
    }
    let mut seen: HashMap<&str, usize> = HashMap::new();
    for &k in &kids {
        let local = doc.local(k);
        let i = seen.entry(local).or_default();
        *i += 1;
        let step = if count[local] > 1 {
            format!("{local}[{i}]")
        } else {
            local.to_string()
        };
        walk(doc, k, &format!("{path}/{step}"), part, out);
    }
}

pub(crate) fn list(ctx: &ReadCtx) -> Result<Vec<Value>> {
    let stores = ctx.engine.data_stores();
    // which controls show which stored node
    let mut shown: HashMap<(String, XNode), Vec<Value>> = HashMap::new();
    for (si, c) in all(ctx) {
        let Some(b) = &c.binding else { continue };
        let Ok(bound) = ctx.engine.resolve_binding_in(&stores, b) else {
            continue;
        };
        let mut who = serde_json::Map::new();
        if let Some(t) = &c.tag {
            who.insert("tag".into(), json!(t));
        } else if let Some(a) = &c.alias {
            who.insert("title".into(), json!(a));
        }
        who.insert("at".into(), json!(place(ctx, si, &c)));
        who.insert("bound_to".into(), json!(b.xpath));
        shown
            .entry((bound.part.clone(), bound.node.clone()))
            .or_default()
            .push(Value::Object(who));
    }
    let mut entries: Vec<Entry> = vec![];
    for s in &stores {
        // document properties only where a control shows one of them
        if s.builtin && !shown.keys().any(|(p, _)| p == &s.part) {
            continue;
        }
        let Ok(doc) = ctx.engine.doc(&s.part) else {
            continue;
        };
        let root = doc.root();
        let start = format!("/{}", doc.local(root));
        walk(&doc, root, &start, &s.part, &mut entries);
    }
    // a non-empty value stored at more than one place
    let mut places: BTreeMap<&str, Vec<String>> = BTreeMap::new();
    for e in &entries {
        if !e.value.trim().is_empty() {
            places
                .entry(e.value.trim())
                .or_default()
                .push(e.path.clone());
        }
    }
    Ok(entries
        .iter()
        .map(|e| {
            let mut m = serde_json::Map::new();
            m.insert("store".into(), json!(e.part));
            m.insert("path".into(), json!(e.path));
            m.insert("value".into(), json!(e.value));
            if let Some(w) = shown.get(&(e.part.clone(), e.node.clone())) {
                m.insert("shown_by".into(), json!(w));
            }
            if let Some(others) = places.get(e.value.trim()).filter(|p| p.len() > 1) {
                let also: Vec<&String> = others.iter().filter(|p| **p != e.path).collect();
                m.insert("same_value_at".into(), json!(also));
            }
            Value::Object(m)
        })
        .collect())
}

pub(crate) fn summary(items: &[Value]) -> Value {
    let stores: std::collections::BTreeSet<&str> =
        items.iter().filter_map(|i| i["store"].as_str()).collect();
    let shown = items.iter().filter(|i| i.get("shown_by").is_some()).count();
    json!({"values": items.len(), "stores": stores.len(), "shown_by_controls": shown})
}

/// The nodes a path written as `read data` writes it (local names, positions
/// where siblings share a name: `/root/client/@name`) selects in the given
/// parts: `(part, node)` for each part where it selects one.
pub(crate) fn nodes_at_local_path(
    engine: &crate::DocxEngine,
    parts: &[String],
    path: &str,
) -> Vec<(String, XNode)> {
    let mut out = vec![];
    for part in parts {
        let Ok(doc) = engine.doc(part) else { continue };
        let root = doc.root();
        let mut entries = vec![];
        walk(
            &doc,
            root,
            &format!("/{}", doc.local(root)),
            part,
            &mut entries,
        );
        // elements that hold other elements are not listed by walk: they are not values
        if let Some(e) = entries.into_iter().find(|e| e.path == path.trim()) {
            out.push((e.part, e.node));
        }
    }
    out
}
