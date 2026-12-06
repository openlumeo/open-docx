//! Data binding: the custom XML parts a document carries and the XPath
//! subset `w:dataBinding` uses to point into them.
//!
//! Word writes absolute location paths: `/ns0:root[1]/ns0:client[1]/@name`.
//! Each step is an element name with an optional position, the last step
//! may be an attribute. Prefixes come from `w:prefixMappings`
//! (`xmlns:ns0='urn:example:trip'`). Anything else (`//`, functions,
//! value predicates, wildcards) is reported as not supported, never guessed.

use crate::DocxEngine;
use lumeo_core::xmltree::{NodeId, XmlDoc, NS_NONE};
use std::collections::HashMap;

/// `w:storeItemID` of the document properties Word binds cover pages to.
const CORE_PROPERTIES: &str = "{6C3C8BC8-F283-45AE-878A-BAB7291924A1}";
const EXTENDED_PROPERTIES: &str = "{6668398D-A668-4E3E-A5EB-62B293D839F1}";

/// A `w:dataBinding`.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) struct Binding {
    pub xpath: String,
    pub prefixes: String,
    pub store_id: Option<String>,
}

/// A part controls can be bound to.
#[derive(Debug, Clone)]
pub(crate) struct Store {
    pub part: String,
    /// `ds:itemID` of the part's properties.
    pub item_id: Option<String>,
    /// Document properties, not a custom XML item.
    pub builtin: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Step {
    Element {
        ns: String,
        local: String,
        position: Option<usize>,
    },
    Attribute {
        ns: String,
        local: String,
    },
}

/// A node an XPath selects.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) enum XNode {
    Element(NodeId),
    /// Element and the attribute's name as written.
    Attribute(NodeId, String),
}

/// A binding resolved to its part and node.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) struct Bound {
    pub part: String,
    pub node: XNode,
}

/// Parse `xmlns:a='uri' xmlns:b="uri"`.
pub(crate) fn parse_prefixes(mappings: &str) -> HashMap<String, String> {
    let mut out = HashMap::new();
    let mut rest = mappings;
    while let Some(i) = rest.find("xmlns") {
        rest = &rest[i + 5..];
        let Some(eq) = rest.find('=') else { break };
        let prefix = rest[..eq].trim().trim_start_matches(':').to_string();
        let after = rest[eq + 1..].trim_start();
        let Some(quote) = after.chars().next().filter(|c| *c == '\'' || *c == '"') else {
            break;
        };
        let Some(end) = after[1..].find(quote) else {
            break;
        };
        out.insert(prefix, after[1..1 + end].to_string());
        rest = &after[end + 2..];
    }
    out
}

fn name_ok(s: &str) -> bool {
    let mut chars = s.chars();
    chars.next().is_some_and(|c| c.is_alphabetic() || c == '_')
        && chars.all(|c| c.is_alphanumeric() || matches!(c, '_' | '-' | '.'))
}

fn qname(
    step: &str,
    prefixes: &HashMap<String, String>,
) -> std::result::Result<(String, String), String> {
    let (prefix, local) = match step.split_once(':') {
        Some((p, l)) => (Some(p), l),
        None => (None, step),
    };
    if !name_ok(local) || prefix.is_some_and(|p| !name_ok(p)) {
        return Err(format!(
            "the step '{step}' is not a plain element or attribute name; only absolute paths of names with an optional [n] position are supported, e.g. /ns0:root[1]/ns0:name[1] or /ns0:root/ns0:client/@code"
        ));
    }
    match prefix {
        None => Ok((String::new(), local.to_string())),
        Some(p) => match prefixes.get(p) {
            Some(uri) => Ok((uri.clone(), local.to_string())),
            None => Err(format!(
                "the prefix '{p}' in step '{step}' is not declared (prefix mappings look like xmlns:{p}='http://...')"
            )),
        },
    }
}

/// Parse an XPath of the supported subset.
pub(crate) fn parse_xpath(
    xpath: &str,
    prefixes: &HashMap<String, String>,
) -> std::result::Result<Vec<Step>, String> {
    let x = xpath.trim();
    let Some(body) = x.strip_prefix('/').filter(|b| !b.starts_with('/')) else {
        return Err(format!(
            "'{xpath}' is not an absolute path starting with one '/' (relative paths and // are not supported)"
        ));
    };
    let parts: Vec<&str> = body.split('/').collect();
    let mut steps = vec![];
    for (i, part) in parts.iter().enumerate() {
        let part = part.trim();
        if part.is_empty() {
            return Err(format!("'{xpath}' has an empty step"));
        }
        if let Some(attr) = part.strip_prefix('@') {
            if i + 1 != parts.len() {
                return Err(format!(
                    "'{xpath}': an attribute step (@{attr}) must be the last step"
                ));
            }
            let (ns, local) = qname(attr, prefixes)?;
            steps.push(Step::Attribute { ns, local });
            continue;
        }
        let (name, position) = match part.split_once('[') {
            None => (part, None),
            Some((name, pred)) => {
                let n = pred
                    .strip_suffix(']')
                    .and_then(|d| d.trim().parse::<usize>().ok())
                    .filter(|n| *n >= 1)
                    .ok_or_else(|| {
                        format!(
                            "the predicate in step '{part}' is not a position like [1]; value predicates and functions are not supported"
                        )
                    })?;
                (name, Some(n))
            }
        };
        let (ns, local) = qname(name, prefixes)?;
        steps.push(Step::Element {
            ns,
            local,
            position,
        });
    }
    if steps.is_empty() || matches!(steps[0], Step::Attribute { .. }) {
        return Err(format!("'{xpath}' does not start at the root element"));
    }
    Ok(steps)
}

/// The namespace a prefix is bound to at `node` ("" when it is not bound).
fn uri_at(doc: &XmlDoc, node: NodeId, prefix: &str) -> String {
    let want = if prefix.is_empty() {
        "xmlns".to_string()
    } else {
        format!("xmlns:{prefix}")
    };
    let mut cur = Some(node);
    while let Some(n) = cur {
        if let Some(a) = doc
            .try_el(n)
            .and_then(|e| e.attrs.iter().find(|a| a.name == want))
        {
            return a.value();
        }
        cur = doc.parent(n);
    }
    String::new()
}

fn element_is(doc: &XmlDoc, node: NodeId, ns: &str, local: &str) -> bool {
    doc.try_el(node)
        .is_some_and(|e| e.local() == local && uri_at(doc, node, e.prefix()) == ns)
}

/// The node the steps select: the first match of each step, as Word takes it.
pub(crate) fn select(doc: &XmlDoc, steps: &[Step]) -> Option<XNode> {
    let mut cur: Option<NodeId> = None;
    for step in steps {
        match step {
            Step::Element {
                ns,
                local,
                position,
            } => {
                let candidates: Vec<NodeId> = match cur {
                    None => vec![doc.root()],
                    Some(c) => doc.elements(c).collect(),
                };
                let mut matches = candidates
                    .into_iter()
                    .filter(|&n| element_is(doc, n, ns, local));
                cur = Some(matches.nth(position.unwrap_or(1) - 1)?);
            }
            Step::Attribute { ns, local } => {
                let el = cur?;
                let e = doc.try_el(el)?;
                let a = e.attrs.iter().find(|a| {
                    if a.name == "xmlns" || a.name.starts_with("xmlns:") || a.local() != local {
                        return false;
                    }
                    match a.name.split_once(':') {
                        // an attribute without a prefix is in no namespace
                        None => ns.is_empty(),
                        Some((p, _)) => uri_at(doc, el, p) == *ns,
                    }
                })?;
                return Some(XNode::Attribute(el, a.name.clone()));
            }
        }
    }
    cur.map(XNode::Element)
}

fn text_of(doc: &XmlDoc, node: NodeId, out: &mut String) {
    out.push_str(&doc.own_text(node));
    for c in doc.elements(node) {
        text_of(doc, c, out);
    }
}

/// The string value of a selected node.
pub(crate) fn value(doc: &XmlDoc, node: &XNode) -> String {
    match node {
        XNode::Element(n) => {
            if doc.elements(*n).next().is_none() {
                doc.own_text(*n)
            } else {
                let mut s = String::new();
                text_of(doc, *n, &mut s);
                s
            }
        }
        XNode::Attribute(n, name) => doc.attr_q(*n, name).unwrap_or_default(),
    }
}

/// Write the value of a selected node. An element that holds other elements
/// is not a value and is refused (`Err` with the reason).
pub(crate) fn set_value(
    doc: &mut XmlDoc,
    node: &XNode,
    value: &str,
) -> std::result::Result<(), String> {
    match node {
        XNode::Element(n) => {
            if doc.elements(*n).next().is_some() {
                return Err(format!(
                    "<{}> holds other elements, not a value",
                    doc.el(*n).name
                ));
            }
            doc.set_text(*n, value);
        }
        XNode::Attribute(n, name) => doc.set_attr_q(*n, name, NS_NONE, value),
    }
    Ok(())
}

impl DocxEngine {
    /// The parts a control can be bound to: custom XML items (with the id
    /// their properties part gives them) and the document properties.
    pub(crate) fn data_stores(&self) -> Vec<Store> {
        let mut out: Vec<Store> = vec![];
        for part in self.pkg.part_names() {
            if part.ends_with(".rels") || !part.to_ascii_lowercase().ends_with(".xml") {
                continue;
            }
            let rels = lumeo_core::rels::relationships(&self.pkg, &part).unwrap_or_default();
            let props = rels
                .iter()
                .find(|r| r.short_type() == "customXmlProps" && !r.external)
                .and_then(|r| r.target_part.clone());
            let Some(props) = props else { continue };
            let item_id = self.doc(&props).ok().and_then(|d| {
                d.el(d.root())
                    .attrs
                    .iter()
                    .find(|a| a.local() == "itemID")
                    .map(|a| a.value())
            });
            out.push(Store {
                part,
                item_id,
                builtin: false,
            });
        }
        // custom XML items without a properties part
        if let Ok(rels) = lumeo_core::rels::relationships(&self.pkg, self.main_part()) {
            for r in rels {
                if r.short_type() != "customXml" || r.external {
                    continue;
                }
                let Some(part) = r.target_part.filter(|p| self.pkg.has_part(p)) else {
                    continue;
                };
                if !out.iter().any(|s| s.part.eq_ignore_ascii_case(&part)) {
                    out.push(Store {
                        part,
                        item_id: None,
                        builtin: false,
                    });
                }
            }
        }
        out.sort_by(|a, b| a.part.cmp(&b.part));
        for (short, id) in [
            ("core-properties", CORE_PROPERTIES),
            ("extended-properties", EXTENDED_PROPERTIES),
        ] {
            if let Some(part) = self.related_part("", short) {
                out.push(Store {
                    part,
                    item_id: Some(id.to_string()),
                    builtin: true,
                });
            }
        }
        out
    }

    /// Find the part and node a binding points at. `Err` says why not.
    pub(crate) fn resolve_binding(&self, b: &Binding) -> std::result::Result<Bound, String> {
        self.resolve_binding_in(&self.data_stores(), b)
    }

    /// [`DocxEngine::resolve_binding`] against stores listed once, for
    /// callers that resolve many bindings.
    pub(crate) fn resolve_binding_in(
        &self,
        stores: &[Store],
        b: &Binding,
    ) -> std::result::Result<Bound, String> {
        let steps = parse_xpath(&b.xpath, &parse_prefixes(&b.prefixes))?;
        let try_in = |s: &Store| -> Option<Bound> {
            let doc = self.doc(&s.part).ok()?;
            select(&doc, &steps).map(|node| Bound {
                part: s.part.clone(),
                node,
            })
        };
        if let Some(id) = b.store_id.as_deref().filter(|i| !i.is_empty()) {
            if let Some(s) = stores.iter().find(|s| {
                s.item_id
                    .as_deref()
                    .is_some_and(|i| i.eq_ignore_ascii_case(id))
            }) {
                return try_in(s).ok_or_else(|| {
                    format!(
                        "the XPath {} selects nothing in {} (the custom XML part with id {id})",
                        b.xpath, s.part
                    )
                });
            }
        }
        // no store id, or an id no part carries: Word looks for the one
        // custom XML part the path fits
        let hits: Vec<Bound> = stores
            .iter()
            .filter(|s| !s.builtin)
            .filter_map(try_in)
            .collect();
        match hits.len() {
            1 => Ok(hits.into_iter().next().expect("one hit")),
            0 => Err(match &b.store_id {
                Some(id) => format!(
                    "no custom XML part has the id {id}, and the XPath {} selects nothing in any custom XML part of the package",
                    b.xpath
                ),
                None => format!(
                    "the binding names no custom XML part (no w:storeItemID) and the XPath {} selects nothing in any custom XML part of the package",
                    b.xpath
                ),
            }),
            n => Err(format!(
                "the XPath {} selects a node in {n} custom XML parts ({}) and the binding does not say which",
                b.xpath,
                hits.iter().map(|h| h.part.clone()).collect::<Vec<_>>().join(", ")
            )),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn classify(_: &str) -> u8 {
        lumeo_core::xmltree::NS_OTHER
    }

    #[test]
    fn the_word_subset_of_xpath_is_parsed_and_the_rest_refused() {
        let p = parse_prefixes("xmlns:ns0='urn:example:trip' xmlns:b=\"urn:b\"");
        assert_eq!(p["ns0"], "urn:example:trip");
        assert_eq!(p["b"], "urn:b");
        let steps = parse_xpath("/ns0:root[1]/ns0:client[2]/@b:code", &p).unwrap();
        assert_eq!(steps.len(), 3);
        assert_eq!(
            steps[1],
            Step::Element {
                ns: "urn:example:trip".into(),
                local: "client".into(),
                position: Some(2)
            }
        );
        assert_eq!(
            steps[2],
            Step::Attribute {
                ns: "urn:b".into(),
                local: "code".into()
            }
        );
        for bad in [
            "ns0:root/ns0:name",
            "//ns0:name",
            "/ns0:root/ns0:item[@id='4']",
            "/ns0:root/*",
            "/ns0:root/text()",
            "/x:root",
            "/ns0:root/@a/ns0:b",
            "/ns0:root[0]",
            "/",
        ] {
            assert!(parse_xpath(bad, &p).is_err(), "{bad}");
        }
    }

    #[test]
    fn a_path_selects_elements_by_namespace_and_position_and_attributes_by_name() {
        let xml = r#"<f:root xmlns:f="urn:f" xmlns="urn:d"><f:name>A</f:name><item/><f:client name="N" code="C1"/><f:client f:code="C2"><f:x>1</f:x><f:x>2</f:x></f:client></f:root>"#;
        let mut doc = XmlDoc::parse(xml, classify).unwrap();
        let p = parse_prefixes("xmlns:a='urn:f' xmlns:d='urn:d'");
        let get = |doc: &XmlDoc, x: &str| {
            select(doc, &parse_xpath(x, &p).unwrap()).map(|n| value(doc, &n))
        };
        assert_eq!(get(&doc, "/a:root/a:name").as_deref(), Some("A"));
        assert_eq!(
            get(&doc, "/a:root[1]/a:client[1]/@code").as_deref(),
            Some("C1")
        );
        assert_eq!(
            get(&doc, "/a:root/a:client[2]/@a:code").as_deref(),
            Some("C2")
        );
        assert_eq!(
            get(&doc, "/a:root/a:client[2]/a:x[2]").as_deref(),
            Some("2")
        );
        assert_eq!(get(&doc, "/a:root/a:client[2]").as_deref(), Some("12"));
        // the default namespace applies to elements, not to the path's bare names
        assert_eq!(get(&doc, "/a:root/item"), None);
        assert!(get(&doc, "/a:root/d:item").is_some());
        assert_eq!(get(&doc, "/a:root/a:client[3]"), None);
        assert_eq!(get(&doc, "/a:root/a:client[2]/@code"), None);

        let n = select(&doc, &parse_xpath("/a:root/a:client/@name", &p).unwrap()).unwrap();
        set_value(&mut doc, &n, "New & Co").unwrap();
        let n = select(&doc, &parse_xpath("/a:root/a:name", &p).unwrap()).unwrap();
        set_value(&mut doc, &n, "B").unwrap();
        assert!(doc
            .serialize()
            .contains(r#"<f:name>B</f:name><item/><f:client name="New &amp; Co" code="C1"/>"#));
        let n = select(&doc, &parse_xpath("/a:root/a:client[2]", &p).unwrap()).unwrap();
        assert!(set_value(&mut doc, &n, "x").is_err());
    }
}
