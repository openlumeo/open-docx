//! Hyperlinks: listing them and `set_hyperlink_target`.

use super::{EditKind, OpCtx, OpSpec};
use crate::anchor::{clip, Anchor, Loaded};
use crate::model::{ItemKind, Mark, View};
use crate::names::{NS_NONE, R, REL, REL_HYPERLINK, W};
use crate::normalize::{find_all, same_folded, MatchMode};
use crate::story::in_fallback;
use crate::{invalid, refuse, unsupported, DocxEngine};
use lumeo_core::xmltree::NodeId;
use lumeo_core::{FixOption, RefusalKind, Result};
use serde_json::{json, Value};

pub(super) const OPS: &[OpSpec] = &[OpSpec {
    name: "set_hyperlink_target",
    required: &["target", "url"],
    optional: &[],
    kind: EditKind::Content,
    run: set_hyperlink_target,
    example: r#"{"op":"set_hyperlink_target","target":{"text":"opening hours"},"url":"https://example.org/library/hours"}"#,
    note: "target names one link by its visible text (an anchor; \"in\", \"story\", \"paragraph\" and \"occurrence\" narrow it) or by the address of a paragraph that holds exactly one link. Only that link changes: when other links share its relationship it gets a relationship of its own. The label and its formatting are untouched. url must be http, https or mailto.",
}];

/// One hyperlink as the document shows it.
#[derive(Debug, Clone)]
pub(crate) struct Link {
    /// Index of the story in the list that was searched.
    pub story: usize,
    pub para: usize,
    /// `w:hyperlink` element; `None` for a HYPERLINK field.
    pub node: Option<NodeId>,
    /// Field index (HYPERLINK fields).
    pub field: Option<u32>,
    /// Visible text (current view).
    pub text: String,
    pub rid: Option<String>,
    /// Bookmark the link jumps to (`w:anchor` or the field's `\l`).
    pub bookmark: Option<String>,
    pub url: Option<String>,
}

fn quoted(instr: &str) -> Vec<String> {
    instr
        .split('"')
        .skip(1)
        .step_by(2)
        .map(str::to_string)
        .collect()
}

/// Every link of the given stories, in document order.
pub(crate) fn collect_links(engine: &DocxEngine, stories: &[Loaded]) -> Result<Vec<Link>> {
    let mut out: Vec<Link> = vec![];
    for (si, l) in stories.iter().enumerate() {
        let rels = lumeo_core::rels::relationships(&engine.pkg, &l.story.part).unwrap_or_default();
        for (pi, pm) in l.model.paras.iter().enumerate() {
            for it in &pm.items {
                if let Some(node) = it.ctx.link {
                    let visible = it.visible(View::Current);
                    match out
                        .last_mut()
                        .filter(|k| k.story == si && k.node == Some(node))
                    {
                        Some(k) => {
                            if visible {
                                k.text.push_str(&it.text);
                            }
                        }
                        None => {
                            let rid = l.doc.attr(node, R, "id");
                            let url = rid.as_ref().and_then(|id| {
                                rels.iter().find(|r| &r.id == id).map(|r| r.target.clone())
                            });
                            out.push(Link {
                                story: si,
                                para: pi,
                                node: Some(node),
                                field: None,
                                text: if visible {
                                    it.text.clone()
                                } else {
                                    String::new()
                                },
                                rid,
                                bookmark: l.doc.attr(node, W, "anchor"),
                                url,
                            });
                        }
                    }
                } else if let Some(f) = it.ctx.field {
                    let field = &l.model.fields[f as usize];
                    if field.kind() != "HYPERLINK" || !it.visible(View::Current) {
                        continue;
                    }
                    match out
                        .last_mut()
                        .filter(|k| k.story == si && k.field == Some(f))
                    {
                        Some(k) => k.text.push_str(&it.text),
                        None => {
                            let q = quoted(&field.instr);
                            let local = field.instr.contains("\\l");
                            out.push(Link {
                                story: si,
                                para: pi,
                                node: None,
                                field: Some(f),
                                text: it.text.clone(),
                                rid: None,
                                bookmark: local.then(|| q.last().cloned()).flatten(),
                                url: (!local || q.len() > 1)
                                    .then(|| q.first().cloned())
                                    .flatten(),
                            });
                        }
                    }
                }
            }
        }
    }
    Ok(out)
}

fn check_url(url: &str) -> Result<()> {
    let ok_scheme = ["http://", "https://", "mailto:"].iter().any(|s| {
        url.len() > s.len()
            && url
                .get(..s.len())
                .is_some_and(|h| h.eq_ignore_ascii_case(s))
    });
    if !ok_scheme || url.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err(invalid(format!(
            "\"url\" must be an absolute http, https or mailto address without spaces, got '{}'",
            clip(url, 80)
        ))
        .at("url"));
    }
    Ok(())
}

fn set_hyperlink_target(engine: &mut DocxEngine, op: &Value, ctx: &mut OpCtx) -> Result<()> {
    let url = op["url"]
        .as_str()
        .ok_or_else(|| invalid("\"url\" must be a string").at("url"))?;
    check_url(url)?;
    let anchor = Anchor::parse(&op["target"], "target")?;
    let search = engine.search(&anchor, View::Current, "target")?;
    let all = collect_links(engine, &search.stories)?;
    let in_scope: Vec<&Link> = all
        .iter()
        .filter(|k| search.scope[k.story].contains(&k.para))
        .collect();
    let mut picked: Vec<&Link> = match &anchor.text {
        None => in_scope.clone(),
        Some(needle) => {
            let equal: Vec<&Link> = in_scope
                .iter()
                .copied()
                .filter(|k| match anchor.mode {
                    MatchMode::Exact => &k.text == needle,
                    MatchMode::Normalized => same_folded(&k.text, needle),
                })
                .collect();
            if equal.is_empty() {
                in_scope
                    .iter()
                    .copied()
                    .filter(|k| !find_all(&k.text, needle, anchor.mode).is_empty())
                    .collect()
            } else {
                equal
            }
        }
    };
    if let Some(n) = anchor.occurrence {
        picked = picked.get(n - 1).copied().into_iter().collect();
    }
    let describe = |k: &Link| {
        let l = &search.stories[k.story];
        format!(
            "{}: '{}' -> {}",
            l.address(k.para),
            clip(&k.text, 50),
            k.url
                .clone()
                .or(k.bookmark.clone().map(|b| format!("#{b}")))
                .unwrap_or_default()
        )
    };
    let as_option = |k: &Link, same: usize, nth: usize| {
        let l = &search.stories[k.story];
        let mut fixed = op.clone();
        let mut t =
            json!({"text": k.text, "story": l.story.name, "paragraph": format!("p{}", k.para + 1)});
        if same > 1 {
            t["occurrence"] = json!(nth);
        }
        fixed["target"] = t;
        FixOption::ops(describe(k), vec![fixed])
    };
    let options = |list: &[&Link]| -> Vec<FixOption> {
        list.iter()
            .take(10)
            .map(|k| {
                let same: Vec<&&Link> = list
                    .iter()
                    .filter(|x| x.story == k.story && x.para == k.para && x.text == k.text)
                    .collect();
                let nth = same.iter().position(|x| std::ptr::eq(**x, *k)).unwrap_or(0) + 1;
                as_option(k, same.len(), nth)
            })
            .collect()
    };
    let link: &Link = match picked.as_slice() {
        [one] => one,
        [] => {
            let mut r = refuse(
                RefusalKind::TargetNotFound,
                match &anchor.text {
                    Some(t) => format!(
                        "no hyperlink whose visible text is (or contains) '{}' in that scope; the document has {} link(s)",
                        clip(t, 60),
                        all.len()
                    ),
                    None => "there is no hyperlink at that address".to_string(),
                },
            )
            .at("target");
            let near: Vec<&Link> = if in_scope.is_empty() {
                all.iter().collect()
            } else {
                in_scope
            };
            r.options = options(&near);
            return Err(r);
        }
        many => {
            let mut r = refuse(
                RefusalKind::AmbiguousTarget,
                format!("{} hyperlinks match; say which one", many.len()),
            )
            .at("target");
            r.options = options(many);
            return Err(r);
        }
    };
    let loaded = &search.stories[link.story];
    let part = loaded.story.part.clone();
    let at = loaded.address(link.para);
    let before = link
        .url
        .clone()
        .or(link.bookmark.clone().map(|b| format!("#{b}")));
    if before.as_deref() == Some(url) {
        return Err(invalid(format!("the link at {at} already points to {url}")).at("url"));
    }

    let Some(node) = link.node else {
        // HYPERLINK field: the address is the first quoted string of the instruction
        let field = link.field.expect("a link is an element or a field");
        if url.contains('"') {
            return Err(invalid(format!(
                "the link at {at} is a HYPERLINK field, whose address is a quoted string in the instruction: a url holding a quote (\") would break it. Write the quote as %22"
            ))
            .at("url"));
        }
        let old = link.url.clone().ok_or_else(|| {
            unsupported(format!(
                "the HYPERLINK field at {at} has no quoted address to replace"
            ))
        })?;
        let code = loaded.model.paras[link.para]
            .items
            .iter()
            .find(|it| it.kind == ItemKind::Mark(Mark::FieldCode) && it.text.contains(&format!("\"{old}\"")))
            .map(|it| it.node)
            .ok_or_else(|| {
                unsupported(format!(
                    "the instruction of the HYPERLINK field at {at} is split over several runs or paragraphs; its address cannot be replaced safely"
                ))
            })?;
        let _ = field;
        let doc = engine.doc_mut(&part)?;
        let text = doc
            .own_text(code)
            .replacen(&format!("\"{old}\""), &format!("\"{url}\""), 1);
        doc.set_text(code, &text);
        ctx.requested(at, "hyperlink", before.map(Value::from), Some(json!(url)));
        return Ok(());
    };

    let rels_part = lumeo_core::rels::rels_part_for(&part);
    // does anything else in the part use this relationship?
    let shared = link.rid.as_ref().is_some_and(|rid| {
        let doc = &loaded.doc;
        doc.descendants(doc.document()).into_iter().any(|n| {
            n != node
                && !in_fallback(doc, n)
                && doc
                    .el(n)
                    .attrs
                    .iter()
                    .any(|a| a.ns == R && &a.value() == rid)
        })
    });
    if !engine.pkg.has_part(&rels_part) {
        let xml = format!(
            "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n<Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\"><Relationship Id=\"rId1\" Type=\"{REL_HYPERLINK}\" Target=\"{}\" TargetMode=\"External\"/></Relationships>",
            lumeo_core::xml::escape_attr(url)
        );
        engine.pkg.add_part(&rels_part, xml.into_bytes())?;
        let doc = engine.doc_mut(&part)?;
        doc.set_attr(node, R, "id", "r", "rId1");
        doc.remove_attr(node, W, "anchor");
        ctx.requested(
            at.clone(),
            "hyperlink",
            before.map(Value::from),
            Some(json!(url)),
        );
        ctx.side_effect(rels_part, "relationship", None, Some(json!("rId1")));
        return Ok(());
    }
    let rels = engine.doc_mut(&rels_part)?;
    let root = rels.root();
    let existing = link.rid.as_ref().and_then(|rid| {
        rels.elements(root)
            .find(|&r| rels.attr(r, NS_NONE, "Id").as_ref() == Some(rid))
    });
    match existing.filter(|_| !shared) {
        Some(rel) => {
            rels.set_attr(rel, NS_NONE, "Target", "", url);
            rels.set_attr(rel, NS_NONE, "TargetMode", "", "External");
            engine.doc(&part)?; // the document part itself is unchanged
            ctx.requested(at, "hyperlink", before.map(Value::from), Some(json!(url)));
        }
        None => {
            let max = rels
                .elements(root)
                .filter_map(|r| rels.attr(r, NS_NONE, "Id"))
                .filter_map(|id| id.strip_prefix("rId").and_then(|n| n.parse::<u64>().ok()))
                .max()
                .unwrap_or(0);
            let id = format!("rId{}", max + 1);
            let rel = rels.new_element(root, REL, "Relationship", "");
            rels.set_attr(rel, NS_NONE, "Id", "", &id);
            rels.set_attr(rel, NS_NONE, "Type", "", REL_HYPERLINK);
            rels.set_attr(rel, NS_NONE, "Target", "", url);
            rels.set_attr(rel, NS_NONE, "TargetMode", "", "External");
            rels.append(root, rel);
            let doc = engine.doc_mut(&part)?;
            doc.set_attr(node, R, "id", "r", &id);
            doc.remove_attr(node, W, "anchor");
            ctx.requested(at, "hyperlink", before.map(Value::from), Some(json!(url)));
            ctx.side_effect(
                rels_part,
                "relationship",
                None,
                Some(json!(format!(
                    "{id} added{}",
                    if shared {
                        " (other links keep the shared one)"
                    } else {
                        ""
                    }
                ))),
            );
        }
    }
    Ok(())
}
