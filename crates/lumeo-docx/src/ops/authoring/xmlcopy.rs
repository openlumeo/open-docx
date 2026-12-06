//! Copying XML between trees, and building new XML from text.
//!
//! [`copy_tree`] copies a subtree from one part's tree into another part's
//! tree and keeps every name meaning what it meant: a prefix the two parts
//! bind to the same namespace is kept, one the target binds under another
//! prefix is renamed, and one the target does not bind at all is declared
//! on the copied element. [`fragment`] parses WordprocessingML written with
//! the usual prefixes and copies it in the same way, so new content takes
//! whatever prefixes the target part uses.

use crate::blank::{NS_R, NS_W};
use crate::names::{classify, MC, NS_NONE, NS_XML};
use crate::unsupported;
use lumeo_core::xmltree::{NodeId, XmlDoc, NS_OTHER};
use lumeo_core::Result;
use std::collections::{BTreeMap, BTreeSet};

const XML_URI: &str = "http://www.w3.org/XML/1998/namespace";
pub(super) const NS_MC: &str = "http://schemas.openxmlformats.org/markup-compatibility/2006";

/// Namespace declarations in scope at `node` (its own included): prefix to
/// URI, `""` for the default namespace.
pub(super) fn scope_at(doc: &XmlDoc, node: NodeId) -> BTreeMap<String, String> {
    let mut out: BTreeMap<String, String> = BTreeMap::new();
    let mut cur = Some(node);
    while let Some(c) = cur {
        if let Some(e) = doc.try_el(c) {
            for a in &e.attrs {
                let prefix = if a.name == "xmlns" {
                    Some("")
                } else {
                    a.name.strip_prefix("xmlns:")
                };
                if let Some(p) = prefix {
                    out.entry(p.to_string()).or_insert_with(|| a.value());
                }
            }
        }
        cur = doc.parent(c);
    }
    out
}

fn class_of(uri: &str) -> u8 {
    if uri.is_empty() {
        NS_NONE
    } else if uri == XML_URI {
        NS_XML
    } else {
        classify(uri)
    }
}

/// Declare a namespace on the root of a part when no prefix is bound to it
/// there yet; returns the prefix to use.
pub(super) fn ensure_ns(doc: &mut XmlDoc, uri: &str, prefix: &str) -> String {
    let root = doc.root();
    let scope = scope_at(doc, root);
    let class = class_of(uri);
    if let Some((p, _)) = scope.iter().find(|(p, u)| {
        !p.is_empty() && (u.as_str() == uri || (class != NS_OTHER && class_of(u) == class))
    }) {
        return p.clone();
    }
    let mut name = prefix.to_string();
    let mut n = 1;
    while scope.contains_key(&name) {
        name = format!("{prefix}{n}");
        n += 1;
    }
    doc.set_attr_q(root, &format!("xmlns:{name}"), NS_NONE, uri);
    name
}

struct Copier<'a> {
    src: &'a XmlDoc,
    /// Bindings the copied subtree inherits from outside itself.
    outer: BTreeMap<String, String>,
    /// Bindings in scope where the copy goes.
    target: BTreeMap<String, String>,
    /// Source prefix to target prefix, for inherited prefixes.
    map: BTreeMap<String, String>,
    /// Declarations the copy needs on its root: `(prefix, uri)`.
    declare: Vec<(String, String)>,
    /// Attributes (namespace class, local name) that are not copied.
    skip: fn(u8, &str) -> bool,
}

impl Copier<'_> {
    fn prefix(&mut self, p: &str, local: &[BTreeSet<String>]) -> Result<String> {
        if p == "xml" || local.iter().any(|s| s.contains(p)) {
            return Ok(p.to_string());
        }
        if let Some(m) = self.map.get(p) {
            return Ok(m.clone());
        }
        let Some(uri) = self.outer.get(p).cloned() else {
            // an undeclared prefix: nothing to keep in step
            return Ok(p.to_string());
        };
        let class = class_of(&uri);
        let same =
            |u: &str| u == uri || (class != NS_OTHER && class != NS_NONE && class_of(u) == class);
        let mapped = if self.target.get(p).is_some_and(|u| same(u)) {
            p.to_string()
        } else if let Some((q, _)) = self
            .target
            .iter()
            .find(|(q, u)| same(u) && (p.is_empty() || !q.is_empty()))
        {
            q.clone()
        } else {
            let mut name = if p.is_empty() {
                "ns".to_string()
            } else {
                p.to_string()
            };
            let mut n = 1;
            while self.target.contains_key(&name) || self.declare.iter().any(|(d, _)| *d == name) {
                name = format!("{}{n}", if p.is_empty() { "ns" } else { p });
                n += 1;
            }
            self.declare.push((name.clone(), uri));
            name
        };
        if local.iter().any(|s| s.contains(&mapped)) {
            return Err(unsupported(format!(
                "the copied content redefines the namespace prefix '{mapped}' that the target part needs for it"
            )));
        }
        self.map.insert(p.to_string(), mapped.clone());
        Ok(mapped)
    }

    fn qname(&mut self, name: &str, local: &[BTreeSet<String>], is_attr: bool) -> Result<String> {
        match name.split_once(':') {
            Some((p, l)) => {
                let p = self.prefix(p, local)?;
                Ok(if p.is_empty() {
                    l.to_string()
                } else {
                    format!("{p}:{l}")
                })
            }
            // an attribute without a prefix is in no namespace
            None if is_attr => Ok(name.to_string()),
            None => {
                let p = self.prefix("", local)?;
                Ok(if p.is_empty() {
                    name.to_string()
                } else {
                    format!("{p}:{name}")
                })
            }
        }
    }

    fn copy(
        &mut self,
        dst: &mut XmlDoc,
        node: NodeId,
        local: &mut Vec<BTreeSet<String>>,
    ) -> Result<NodeId> {
        let e = self.src.el(node).clone();
        let mut own = BTreeSet::new();
        for a in &e.attrs {
            if a.name == "xmlns" {
                own.insert(String::new());
            } else if let Some(p) = a.name.strip_prefix("xmlns:") {
                own.insert(p.to_string());
            }
        }
        local.push(own);
        let name = self.qname(&e.name, local, false)?;
        let copy = dst.new_element_q(&name, e.ns);
        for a in &e.attrs {
            if a.name == "xmlns" || a.name.starts_with("xmlns:") {
                dst.set_attr_q(copy, &a.name, NS_NONE, &a.value());
                continue;
            }
            if (self.skip)(a.ns, a.local()) {
                continue;
            }
            let name = self.qname(&a.name, local, true)?;
            let mut value = a.value();
            // markup-compatibility attributes list prefixes
            if a.ns == MC
                && matches!(
                    a.local(),
                    "Ignorable"
                        | "Requires"
                        | "MustUnderstand"
                        | "ProcessContent"
                        | "PreserveElements"
                        | "PreserveAttributes"
                )
            {
                let mut words = vec![];
                for w in value.split_whitespace() {
                    words.push(match w.split_once(':') {
                        Some((p, rest)) => format!("{}:{rest}", self.prefix(p, local)?),
                        None => self.prefix(w, local)?,
                    });
                }
                value = words.join(" ");
            }
            dst.set_attr_q(copy, &name, a.ns, &value);
        }
        let kids: Vec<NodeId> = self.src.children(node).to_vec();
        if kids.iter().any(|&k| self.src.is_element(k)) {
            for k in kids {
                if self.src.is_element(k) {
                    let c = self.copy(dst, k, local)?;
                    dst.append(copy, c);
                }
            }
        } else {
            let text = self.src.own_text(node);
            if !text.is_empty() {
                dst.set_text(copy, &text);
            }
        }
        local.pop();
        Ok(copy)
    }
}

/// Copy the element `node` of `src` into `dst`, detached, ready to be
/// inserted under `context` (or next to it).
pub(super) fn copy_tree(
    dst: &mut XmlDoc,
    context: NodeId,
    src: &XmlDoc,
    node: NodeId,
) -> Result<NodeId> {
    copy_tree_without(dst, context, src, node, |_, _| false)
}

/// [`copy_tree`] that leaves out the attributes `skip` names (by namespace
/// class and local name).
pub(super) fn copy_tree_without(
    dst: &mut XmlDoc,
    context: NodeId,
    src: &XmlDoc,
    node: NodeId,
    skip: fn(u8, &str) -> bool,
) -> Result<NodeId> {
    let outer = match src.parent(node) {
        Some(p) => scope_at(src, p),
        None => BTreeMap::new(),
    };
    // a context that is not in the tree yet will be: it sees what the root declares
    let mut target = scope_at(dst, context);
    for (p, u) in scope_at(dst, dst.root()) {
        target.entry(p).or_insert(u);
    }
    let mut c = Copier {
        src,
        outer,
        target,
        map: BTreeMap::new(),
        declare: vec![],
        skip,
    };
    let copy = c.copy(dst, node, &mut vec![])?;
    if c.declare.is_empty() {
        return Ok(copy);
    }
    // what the source part let readers skip, the copy lets them skip too
    let src_root = src.root();
    let ignorable: BTreeSet<String> = src
        .attr(src_root, MC, "Ignorable")
        .unwrap_or_default()
        .split_whitespace()
        .map(str::to_string)
        .collect();
    let skipped: Vec<String> = c
        .map
        .iter()
        .filter(|(from, to)| ignorable.contains(*from) && c.declare.iter().any(|(d, _)| d == *to))
        .map(|(_, to)| to.clone())
        .collect();
    if !skipped.is_empty() {
        let mc = match c
            .target
            .iter()
            .chain(c.declare.iter().map(|(p, u)| (p, u)))
            .find(|(p, u)| u.as_str() == NS_MC && !p.is_empty())
        {
            Some((p, _)) => p.clone(),
            None => {
                let mut name = "mc".to_string();
                let mut n = 1;
                while c.target.contains_key(&name) || c.declare.iter().any(|(d, _)| *d == name) {
                    name = format!("mc{n}");
                    n += 1;
                }
                c.declare.push((name.clone(), NS_MC.to_string()));
                name
            }
        };
        let mut all: Vec<String> = dst
            .attr(copy, MC, "Ignorable")
            .unwrap_or_default()
            .split_whitespace()
            .map(str::to_string)
            .collect();
        for s in skipped {
            if !all.contains(&s) {
                all.push(s);
            }
        }
        dst.set_attr_q(copy, &format!("{mc}:Ignorable"), MC, &all.join(" "));
    }
    for (prefix, uri) in &c.declare {
        let name = if prefix.is_empty() {
            "xmlns".to_string()
        } else {
            format!("xmlns:{prefix}")
        };
        dst.set_attr_q(copy, &name, NS_NONE, uri);
    }
    Ok(copy)
}

/// Parse WordprocessingML written with the prefixes `w:` and `r:` and copy
/// its top-level elements into `dst`, detached, for insertion at `context`.
pub(super) fn fragment(dst: &mut XmlDoc, context: NodeId, xml: &str) -> Result<Vec<NodeId>> {
    let text = format!(r#"<w:x xmlns:w="{NS_W}" xmlns:r="{NS_R}">{xml}</w:x>"#);
    let tmp = XmlDoc::parse(&text, classify).map_err(|e| {
        crate::refuse(
            lumeo_core::RefusalKind::Internal,
            format!("generated XML does not parse: {e}"),
        )
    })?;
    let mut out = vec![];
    for k in tmp.elements(tmp.root()).collect::<Vec<_>>() {
        out.push(copy_tree(dst, context, &tmp, k)?);
    }
    Ok(out)
}

/// The one element of a [`fragment`].
pub(super) fn element(dst: &mut XmlDoc, context: NodeId, xml: &str) -> Result<NodeId> {
    fragment(dst, context, xml)?
        .into_iter()
        .next()
        .ok_or_else(|| {
            crate::refuse(
                lumeo_core::RefusalKind::Internal,
                "generated XML holds no element",
            )
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::names::W;

    fn parse(xml: &str) -> XmlDoc {
        XmlDoc::parse(xml, classify).unwrap()
    }

    #[test]
    fn a_fragment_takes_the_prefixes_of_the_part_it_goes_into() {
        let mut d = parse(&format!(
            r#"<x:document xmlns:x="{NS_W}"><x:body/></x:document>"#
        ));
        let body = d.child(d.root(), W, "body").unwrap();
        let p = element(
            &mut d,
            body,
            r#"<w:p><w:r><w:t xml:space="preserve"> a &amp; b</w:t></w:r></w:p>"#,
        )
        .unwrap();
        d.append(body, p);
        assert_eq!(
            d.inner_xml(body),
            r#"<x:p><x:r><x:t xml:space="preserve"> a &amp; b</x:t></x:r></x:p>"#
        );
        // a namespace the part does not know is declared where it is used
        let h = element(&mut d, body, r#"<w:hyperlink r:id="rId7"/>"#).unwrap();
        assert_eq!(
            d.outer_xml(h),
            format!(r#"<x:hyperlink r:id="rId7" xmlns:r="{NS_R}"/>"#)
        );
    }

    #[test]
    fn a_copy_keeps_local_declarations_and_renames_clashing_prefixes() {
        let src = parse(&format!(
            r#"<w:document xmlns:w="{NS_W}" xmlns:q="urn:one" xmlns:mc="{NS_MC}" mc:Ignorable="q"><w:body><w:p q:mark="1"><a:g xmlns:a="urn:art"><a:h/></a:g></w:p></w:body></w:document>"#
        ));
        let p = src
            .descendants(src.root())
            .into_iter()
            .find(|&n| src.is(n, W, "p"))
            .unwrap();
        let mut dst = parse(&format!(
            r#"<w:document xmlns:w="{NS_W}" xmlns:q="urn:two"><w:body/></w:document>"#
        ));
        let body = dst.child(dst.root(), W, "body").unwrap();
        let copy = copy_tree(&mut dst, body, &src, p).unwrap();
        dst.append(body, copy);
        let text = dst.serialize();
        assert!(
            text.contains(r#"<a:g xmlns:a="urn:art"><a:h/></a:g>"#),
            "{text}"
        );
        assert!(
            text.contains(r#"q1:mark="1""#) && text.contains(r#"xmlns:q1="urn:one""#),
            "{text}"
        );
        assert!(text.contains(r#"mc:Ignorable="q1""#), "{text}");
        // and it parses back to the same classes
        let again = parse(&text);
        assert!(again
            .descendants(again.root())
            .into_iter()
            .any(|n| again.is(n, W, "p")));
    }
}
