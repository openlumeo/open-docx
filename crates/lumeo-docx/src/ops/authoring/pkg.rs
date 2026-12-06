//! Package plumbing for authoring: relationships, new parts, content types.
//!
//! Relationship parts are edited as trees through the engine (so their
//! other entries stay as written) and read back from those trees, which
//! makes an entry added earlier in the same op visible at once.

use crate::names::{NS_NONE, REL};
use crate::{refuse, DocxEngine};
use lumeo_core::content_types::{self, ContentTypes};
use lumeo_core::rels::{parse_rels, rels_part_for, Relationship};
use lumeo_core::{RefusalKind, Result};

pub(super) const REL_BASE: &str =
    "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
pub(super) const CT_W: &str = "application/vnd.openxmlformats-officedocument.wordprocessingml";

const EMPTY_RELS: &str = "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n<Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\"></Relationships>";

/// Relationships of a part as the engine holds them now.
pub(super) fn rels_of(engine: &DocxEngine, source: &str) -> Result<Vec<Relationship>> {
    let name = rels_part_for(source);
    if !engine.pkg.has_part(&name) {
        return Ok(vec![]);
    }
    let xml = engine.doc(&name)?.serialize();
    parse_rels(&xml, source).map_err(|r| r.at(name))
}

/// The part a relationship of `source` with this short type points at.
pub(super) fn related(engine: &DocxEngine, source: &str, short: &str) -> Result<Option<String>> {
    Ok(rels_of(engine, source)?
        .into_iter()
        .find(|r| r.short_type() == short && !r.external)
        .and_then(|r| r.target_part)
        .filter(|p| engine.pkg.has_part(p)))
}

/// `target` as written in the relationships of `source`: relative to the
/// folder of the source part.
pub(super) fn relative_target(source: &str, target: &str) -> String {
    let dir: Vec<&str> = match source.rfind('/') {
        Some(i) => source[..i].split('/').collect(),
        None => vec![],
    };
    let to: Vec<&str> = target.split('/').collect();
    let common = dir
        .iter()
        .zip(to.iter())
        .take_while(|(a, b)| a == b)
        .count()
        .min(to.len().saturating_sub(1));
    let mut out: Vec<&str> = vec![".."; dir.len() - common];
    out.extend(&to[common..]);
    out.join("/")
}

/// Add a relationship to `source` and return its id.
pub(super) fn add_rel(
    engine: &mut DocxEngine,
    source: &str,
    rel_type: &str,
    target: &str,
    external: bool,
) -> Result<String> {
    let name = rels_part_for(source);
    if !engine.pkg.has_part(&name) {
        engine.pkg.add_part(&name, EMPTY_RELS.as_bytes().to_vec())?;
    }
    let rels = engine.doc_mut(&name)?;
    let root = rels.root();
    let max = rels
        .elements(root)
        .filter_map(|r| rels.attr(r, NS_NONE, "Id"))
        .filter_map(|id| id.strip_prefix("rId").and_then(|n| n.parse::<u64>().ok()))
        .max()
        .unwrap_or(0);
    let id = format!("rId{}", max + 1);
    let rel = rels.new_element(root, REL, "Relationship", "");
    rels.set_attr(rel, NS_NONE, "Id", "", &id);
    rels.set_attr(rel, NS_NONE, "Type", "", rel_type);
    rels.set_attr(rel, NS_NONE, "Target", "", target);
    if external {
        rels.set_attr(rel, NS_NONE, "TargetMode", "", "External");
    }
    rels.append(root, rel);
    Ok(id)
}

/// The id of an external relationship of `source` with this type and
/// target, adding it when the part has none.
pub(super) fn external_rel(
    engine: &mut DocxEngine,
    source: &str,
    rel_type: &str,
    target: &str,
) -> Result<String> {
    if let Some(r) = rels_of(engine, source)?
        .into_iter()
        .find(|r| r.external && r.rel_type == rel_type && r.target == target)
    {
        return Ok(r.id);
    }
    add_rel(engine, source, rel_type, target, true)
}

/// The id of an internal relationship of `source` to `part`, adding it when
/// the source has none of this type to that part.
pub(super) fn internal_rel(
    engine: &mut DocxEngine,
    source: &str,
    rel_type: &str,
    part: &str,
) -> Result<String> {
    if let Some(r) = rels_of(engine, source)?.into_iter().find(|r| {
        !r.external
            && r.rel_type == rel_type
            && r.target_part
                .as_deref()
                .is_some_and(|p| p.eq_ignore_ascii_case(part))
    }) {
        return Ok(r.id);
    }
    add_rel(
        engine,
        source,
        rel_type,
        &relative_target(source, part),
        false,
    )
}

/// A part name `dir/stemN.ext` no part of the package uses yet.
pub(super) fn free_name(engine: &DocxEngine, dir: &str, stem: &str, ext: &str) -> String {
    let mut n = 1usize;
    loop {
        let name = format!("{dir}/{stem}{n}.{ext}");
        if !engine.pkg.has_part(&name) {
            return name;
        }
        n += 1;
    }
}

fn edit_types(engine: &mut DocxEngine, edit: impl FnOnce(&mut String) -> Result<()>) -> Result<()> {
    let mut xml = engine.pkg.part_str(content_types::PART)?;
    edit(&mut xml)?;
    engine.pkg.set_part(content_types::PART, xml.into_bytes())?;
    engine.invalidate(content_types::PART);
    Ok(())
}

/// Make sure the package gives `part` this content type: nothing when it
/// already does, a `Default` for an extension that has none yet (pictures),
/// else an `Override` for the part.
pub(super) fn ensure_type(engine: &mut DocxEngine, part: &str, content_type: &str) -> Result<()> {
    let types = ContentTypes::load(&engine.pkg)?;
    if types.type_of(part) == Some(content_type) {
        return Ok(());
    }
    let ext = part.rsplit('.').next().unwrap_or("").to_ascii_lowercase();
    let no_default = types.type_of(&format!("x.{ext}")).is_none();
    if no_default && !ext.is_empty() && !content_type.ends_with("+xml") && ext != "xml" {
        let entry = format!(
            r#"<Default Extension="{}" ContentType="{}"/>"#,
            lumeo_core::xml::escape_attr(&ext),
            lumeo_core::xml::escape_attr(content_type)
        );
        return edit_types(engine, |xml| {
            let at = xml
                .find("<Override")
                .or_else(|| xml.rfind("</Types>"))
                .ok_or_else(|| {
                    refuse(RefusalKind::InvalidXml, "missing </Types>").at(content_types::PART)
                })?;
            xml.insert_str(at, &entry);
            Ok(())
        });
    }
    content_types::set_override(&mut engine.pkg, part, content_type)?;
    engine.invalidate(content_types::PART);
    Ok(())
}

/// Add a part with its content type.
pub(super) fn add_part(
    engine: &mut DocxEngine,
    name: &str,
    bytes: Vec<u8>,
    content_type: &str,
) -> Result<()> {
    engine.pkg.add_part(name, bytes)?;
    engine.invalidate(name);
    ensure_type(engine, name, content_type)
}

/// Remove a part, its relationships part and its content-type override.
pub(super) fn remove_part(engine: &mut DocxEngine, part: &str) -> Result<()> {
    let rels = rels_part_for(part);
    for name in [part.to_string(), rels] {
        if engine.pkg.has_part(&name) {
            engine.invalidate(&name);
            engine.pkg.remove_part(&name)?;
        }
    }
    let needle = format!("partname=\"/{}\"", part.to_ascii_lowercase());
    edit_types(engine, |xml| {
        let mut out = String::with_capacity(xml.len());
        let mut rest = xml.as_str();
        while let Some(start) = rest.find("<Override") {
            let end = rest[start..]
                .find("/>")
                .map_or(rest.len(), |e| start + e + 2);
            out.push_str(&rest[..start]);
            if !rest[start..end].to_ascii_lowercase().contains(&needle) {
                out.push_str(&rest[start..end]);
            }
            rest = &rest[end..];
        }
        out.push_str(rest);
        *xml = out;
        Ok(())
    })
}

#[cfg(test)]
mod tests {
    use super::relative_target;

    #[test]
    fn targets_are_written_relative_to_the_source_folder() {
        assert_eq!(
            relative_target("word/document.xml", "word/media/image1.png"),
            "media/image1.png"
        );
        assert_eq!(
            relative_target("word/document.xml", "word/header1.xml"),
            "header1.xml"
        );
        assert_eq!(
            relative_target("word/charts/chart1.xml", "word/embeddings/book1.xlsx"),
            "../embeddings/book1.xlsx"
        );
        assert_eq!(
            relative_target("word/document.xml", "customXml/item1.xml"),
            "../customXml/item1.xml"
        );
        assert_eq!(
            relative_target("document.xml", "media/a.png"),
            "media/a.png"
        );
    }
}
