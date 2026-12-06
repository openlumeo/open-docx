//! `replace_image`: give one picture a new image and leave every other
//! picture as it is, also when they share a media part.

use crate::anchor::{clip, parse_address, Anchor};
use crate::names::{A, MC, NS_NONE, PIC, R, V, WP};
use crate::ops::OpCtx;
use crate::read::structure::images::{inches, picture_rid, pictures, sniff, ImageInfo, Picture};
use crate::read::ReadCtx;
use crate::{invalid, refuse, unsupported, DocxEngine};
use lumeo_core::content_types::{self, ContentTypes};
use lumeo_core::rels;
use lumeo_core::xmltree::{NodeId, XmlDoc};
use lumeo_core::{FixOption, RefusalKind, Result};
use serde_json::{json, Value};

/// A new image, read and recognised.
pub(super) struct NewImage {
    pub bytes: Vec<u8>,
    pub info: ImageInfo,
}

fn base64_decode(s: &str) -> std::result::Result<Vec<u8>, String> {
    let mut out = Vec::with_capacity(s.len() * 3 / 4);
    let (mut acc, mut bits) = (0u32, 0u32);
    for (i, c) in s.bytes().enumerate() {
        let v = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' | b'-' => 62,
            b'/' | b'_' => 63,
            b'=' | b'\n' | b'\r' | b' ' | b'\t' => continue,
            other => return Err(format!("character {:?} at position {i}", other as char)),
        };
        acc = acc << 6 | u32::from(v);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
            acc &= (1 << bits) - 1;
        }
    }
    Ok(out)
}

/// Read the new image from a file or from base64, and check what it is.
pub(super) fn load_image(
    engine: &DocxEngine,
    path: Option<&str>,
    data: Option<&str>,
    field: &str,
) -> Result<NewImage> {
    let (bytes, from) = match (path, data) {
        (Some(p), None) => {
            let io = |e: std::io::Error| {
                refuse(RefusalKind::IoError, format!("cannot read '{p}': {e}")).at(field.to_string())
            };
            let meta = std::fs::metadata(p).map_err(io)?;
            if !meta.is_file() {
                return Err(
                    refuse(RefusalKind::IoError, format!("'{p}' is not a file")).at(field.to_string())
                );
            }
            let max = engine.pkg.limits().max_part_bytes;
            if meta.len() > max {
                return Err(refuse(
                    RefusalKind::PartTooLarge,
                    format!("'{p}' is {} bytes; the limit for one part is {max}", meta.len()),
                )
                .at(field.to_string()));
            }
            (std::fs::read(p).map_err(io)?, field)
        }
        (None, Some(d)) => (
            base64_decode(d)
                .map_err(|e| invalid(format!("\"data\" is not valid base64: {e}")).at("data"))?,
            "data",
        ),
        (Some(_), Some(_)) => {
            return Err(invalid("give either \"path\" or \"data\", not both").at("data"))
        }
        (None, None) => {
            return Err(invalid(
                "the new image is missing: give \"path\" (a PNG, JPEG or GIF file) or \"data\" (base64)",
            )
            .at("path"))
        }
    };
    let Some(info) = sniff(&bytes) else {
        let head: Vec<String> = bytes.iter().take(8).map(|b| format!("{b:02x}")).collect();
        return Err(invalid(format!(
            "the new image is not a PNG, JPEG or GIF (first bytes: {}); only those formats are accepted",
            if head.is_empty() {
                "none, it is empty".to_string()
            } else {
                head.join(" ")
            }
        ))
        .at(from.to_string()));
    };
    Ok(NewImage { bytes, info })
}

/// Relationship target from the part `source` to the part `target`.
fn relative_target(source: &str, target: &str) -> String {
    let from: Vec<&str> = source.split('/').collect();
    let from_dir = &from[..from.len().saturating_sub(1)];
    let to: Vec<&str> = target.split('/').collect();
    let common = from_dir
        .iter()
        .zip(to.iter())
        .take_while(|(a, b)| a == b)
        .count();
    let mut parts: Vec<String> = vec!["..".to_string(); from_dir.len() - common];
    parts.extend(to[common..].iter().map(|s| s.to_string()));
    parts.join("/")
}

/// The fallback copy of a picture: the one `v:imagedata` in the
/// `mc:Fallback` next to the `mc:Choice` that holds the picture.
fn fallback_copy(doc: &XmlDoc, node: NodeId) -> Option<NodeId> {
    let choice = doc.ancestor(node, MC, "Choice")?;
    let alt = doc.parent(choice)?;
    let fallback = doc.child(alt, MC, "Fallback")?;
    let copies: Vec<NodeId> = doc
        .descendants(fallback)
        .into_iter()
        .filter(|&n| doc.is(n, V, "imagedata"))
        .collect();
    match copies.as_slice() {
        [one] => Some(*one),
        _ => None,
    }
}

fn uses_rid(doc: &XmlDoc, n: NodeId, rid: &str) -> bool {
    doc.try_el(n).is_some_and(|e| {
        e.attrs
            .iter()
            .any(|a| a.ns == R && !a.name.starts_with("xmlns") && a.value() == rid)
    })
}

/// What [`swap_media`] did.
pub(super) struct Swapped {
    pub old_part: String,
    pub new_part: String,
    /// The picture got a media part of its own because others use the old one.
    pub isolated: bool,
    /// The picture already showed these bytes.
    pub unchanged: bool,
}

/// Point one picture element at a new image. The media part is rewritten in
/// place only when this picture is its sole user and the image type stays;
/// otherwise the picture gets a new media part (and, when the relationship
/// is shared too, a relationship of its own).
pub(super) fn swap_media(
    engine: &mut DocxEngine,
    part: &str,
    node: NodeId,
    vml: bool,
    image: &NewImage,
) -> Result<Swapped> {
    let doc = engine.doc(part)?;
    let Some((rid, linked, _)) = picture_rid(&doc, node) else {
        return Err(unsupported(
            "the picture has no image relationship (r:embed) to replace",
        ));
    };
    let relationships = rels::relationships(&engine.pkg, part)?;
    let rel = relationships.iter().find(|r| r.id == rid).ok_or_else(|| {
        refuse(
            RefusalKind::CorruptPart,
            format!("the picture uses relationship {rid}, which {part} does not declare"),
        )
    })?;
    if linked || rel.external {
        return Err(unsupported(
            "the picture is linked to a file outside the document, not embedded; replacing a linked picture is not supported",
        ));
    }
    let media = rel
        .target_part
        .clone()
        .filter(|p| engine.pkg.has_part(p))
        .ok_or_else(|| {
            refuse(
                RefusalKind::MissingPart,
                format!(
                    "the picture points at {}, which is not in the package",
                    rel.target
                ),
            )
        })?;
    let media = engine.pkg.resolve(&media).unwrap_or(&media).to_string();
    if doc
        .descendants(node)
        .into_iter()
        .any(|n| doc.local(n) == "svgBlip")
    {
        return Err(unsupported(
            "the picture has an SVG version next to its bitmap (asvg:svgBlip), which Word shows instead of the bitmap; replacing only the bitmap would not change what is shown",
        ));
    }
    let mirror = fallback_copy(&doc, node);
    let rid_shared = doc
        .descendants(doc.document())
        .into_iter()
        .any(|n| n != node && Some(n) != mirror && uses_rid(&doc, n, &rid));
    let part_users = rels::part_graph(&engine.pkg)?
        .into_iter()
        .filter(|e| {
            e.rel
                .target_part
                .as_deref()
                .is_some_and(|t| t.eq_ignore_ascii_case(&media))
        })
        .count();
    let shared = rid_shared || part_users > 1;
    let types = ContentTypes::load(&engine.pkg)?;
    let same_type = types.type_of(&media) == Some(image.info.content_type);
    let rel_type = rel.rel_type.clone();
    drop(doc);

    let mut final_rid = rid.clone();
    let new_part = if !shared && same_type {
        if *engine.pkg.part(&media)? == image.bytes {
            return Ok(Swapped {
                old_part: media.clone(),
                new_part: media,
                isolated: false,
                unchanged: true,
            });
        }
        engine.pkg.set_part(&media, image.bytes.clone())?;
        media.clone()
    } else {
        let dir = match media.rfind('/') {
            Some(i) => media[..=i].to_string(),
            None => "word/media/".to_string(),
        };
        let mut k = engine
            .pkg
            .part_names()
            .iter()
            .filter_map(|n| {
                let digits: String = n
                    .strip_prefix(&dir)?
                    .strip_prefix("image")?
                    .chars()
                    .take_while(char::is_ascii_digit)
                    .collect();
                digits.parse::<u32>().ok()
            })
            .max()
            .unwrap_or(0)
            + 1;
        let new_part = loop {
            let name = format!("{dir}image{k}.{}", image.info.ext);
            if !engine.pkg.has_part(&name) {
                break name;
            }
            k += 1;
        };
        engine.pkg.add_part(&new_part, image.bytes.clone())?;
        if types.type_of(&new_part) != Some(image.info.content_type) {
            content_types::set_override(&mut engine.pkg, &new_part, image.info.content_type)?;
        }
        let rels_part = rels::rels_part_for(part);
        let target = relative_target(part, &new_part);
        if shared {
            final_rid = rels::add_relationship(&mut engine.pkg, part, &rel_type, &target)?;
        } else {
            // only this picture uses the relationship and the old part: the
            // relationship moves to the new part and the old part goes
            let text = engine.pkg.part_str(&rels_part)?;
            let mut tree = XmlDoc::parse(&text, crate::names::classify).map_err(|e| {
                refuse(RefusalKind::InvalidXml, format!("could not parse XML: {e}"))
                    .at(rels_part.clone())
            })?;
            let entry = tree
                .elements(tree.root())
                .find(|&n| tree.attr_q(n, "Id").as_deref() == Some(rid.as_str()));
            if let Some(entry) = entry {
                tree.set_attr_q(entry, "Target", NS_NONE, &target);
            }
            engine
                .pkg
                .set_part(&rels_part, tree.serialize().into_bytes())?;
            engine.pkg.remove_part(&media)?;
            drop_override(engine, &media)?;
        }
        engine.invalidate(&rels_part);
        new_part
    };
    let doc = engine.doc_mut(part)?;
    if final_rid != rid {
        let attr = if vml { "id" } else { "embed" };
        doc.set_attr(node, R, attr, "r", &final_rid);
    }
    if let Some(m) = mirror {
        // the copy older readers show follows the picture
        if doc.attr(m, R, "id").as_deref() != Some(final_rid.as_str()) {
            doc.set_attr(m, R, "id", "r", &final_rid);
        }
    }
    Ok(Swapped {
        old_part: media,
        new_part,
        isolated: shared,
        unchanged: false,
    })
}

/// Remove the content-type override of a part that left the package.
fn drop_override(engine: &mut DocxEngine, part: &str) -> Result<()> {
    let text = engine.pkg.part_str(content_types::PART)?;
    let Ok(mut tree) = XmlDoc::parse(&text, crate::names::classify) else {
        return Ok(());
    };
    let want = format!("/{}", part.trim_start_matches('/'));
    let stale: Vec<NodeId> = tree
        .elements(tree.root())
        .filter(|&n| {
            tree.local(n) == "Override"
                && tree
                    .attr_q(n, "PartName")
                    .is_some_and(|p| p.eq_ignore_ascii_case(&want))
        })
        .collect();
    if stale.is_empty() {
        return Ok(());
    }
    for n in stale {
        tree.detach(n);
    }
    engine
        .pkg
        .set_part(content_types::PART, tree.serialize().into_bytes())?;
    engine.invalidate(content_types::PART);
    Ok(())
}

// ---------------------------------------------------------------- targeting

struct Target {
    picture: Picture,
    part: String,
    at: String,
}

fn label(ctx: &ReadCtx, p: &Picture) -> String {
    let l = &ctx.stories[p.story];
    let at = match p.para {
        Some(i) => l.address(i),
        None => l.story.name.clone(),
    };
    let text = p
        .para
        .map(|i| l.model.paras[i].text(crate::model::View::Current))
        .filter(|t| !t.trim().is_empty())
        .map(|t| format!(" \"{}\"", clip(t.trim(), 40)))
        .unwrap_or_default();
    let name = p
        .name
        .as_ref()
        .map(|n| format!(" ({n})"))
        .unwrap_or_default();
    format!("{} at {at}{text}{name}", p.id)
}

fn options(ctx: &ReadCtx, op: &Value, list: &[&Picture]) -> Vec<FixOption> {
    list.iter()
        .take(10)
        .map(|p| {
            let mut fixed = op.clone();
            fixed["image"] = json!(p.id);
            FixOption::ops(format!("Replace {}", label(ctx, p)), vec![fixed])
        })
        .collect()
}

fn find_picture(engine: &DocxEngine, op: &Value) -> Result<Target> {
    let ctx = ReadCtx::new(engine)?;
    let all = pictures(&ctx);
    let done = |p: &Picture| -> Target {
        let l = &ctx.stories[p.story];
        Target {
            picture: p.clone(),
            part: l.story.part.clone(),
            at: match p.para {
                Some(i) => l.address(i),
                None => l.story.name.clone(),
            },
        }
    };
    let list_all = FixOption::call(
        "List the pictures",
        json!({"tool": "read", "target": "images"}),
    );
    if all.is_empty() {
        return Err(
            refuse(RefusalKind::TargetNotFound, "the document has no pictures").at("image"),
        );
    }
    let v = &op["image"];
    if let Some(s) = v.as_str() {
        let s = s.trim();
        let number = s
            .to_ascii_lowercase()
            .strip_prefix("img")
            .and_then(|n| n.parse::<usize>().ok());
        if let Some(n) = number {
            return match all.get(n.wrapping_sub(1)) {
                Some(p) => Ok(done(p)),
                None => {
                    let every: Vec<&Picture> = all.iter().collect();
                    let mut refusal = refuse(
                        RefusalKind::TargetNotFound,
                        format!(
                            "there is no picture {s}: the document has {} picture(s), img1 to img{}",
                            all.len(),
                            all.len()
                        ),
                    )
                    .at("image");
                    refusal.options = options(&ctx, op, &every);
                    Err(refusal.with_option(list_all))
                }
            };
        }
        if parse_address(s).is_none_or(|a| a.place.is_none()) {
            let named: Vec<&Picture> = all
                .iter()
                .filter(|p| {
                    [&p.name, &p.alt_text]
                        .into_iter()
                        .flatten()
                        .any(|n| n.trim().eq_ignore_ascii_case(s))
                })
                .collect();
            match named.as_slice() {
                [one] => return Ok(done(one)),
                [] => {}
                many => {
                    let mut refusal = refuse(
                        RefusalKind::AmbiguousTarget,
                        format!(
                            "{} pictures are named '{s}': {}. Name one by its id, or by the paragraph it is in",
                            many.len(),
                            many.iter().take(8).map(|p| label(&ctx, p)).collect::<Vec<_>>().join("; ")
                        ),
                    )
                    .at("image");
                    refusal.options = options(&ctx, op, many);
                    return Err(refusal);
                }
            }
        }
    }
    let anchor = Anchor::parse(v, "image")?;
    let (l, pi) = engine.resolve_paragraph(&anchor, op, "image")?;
    let here: Vec<&Picture> = all
        .iter()
        .filter(|p| ctx.stories[p.story].story.name == l.story.name && p.para == Some(pi))
        .collect();
    match here.as_slice() {
        [one] => Ok(done(one)),
        [] => {
            let every: Vec<&Picture> = all.iter().collect();
            let mut refusal = refuse(
                RefusalKind::TargetNotFound,
                format!(
                    "{} holds no picture. Pictures: {}",
                    l.address(pi),
                    every
                        .iter()
                        .take(10)
                        .map(|p| label(&ctx, p))
                        .collect::<Vec<_>>()
                        .join("; ")
                ),
            )
            .at("image");
            refusal.options = options(&ctx, op, &every);
            Err(refusal.with_option(list_all))
        }
        many => {
            let mut refusal = refuse(
                RefusalKind::AmbiguousTarget,
                format!(
                    "{} holds {} pictures: {}. Name one by its id",
                    l.address(pi),
                    many.len(),
                    many.iter()
                        .map(|p| label(&ctx, p))
                        .collect::<Vec<_>>()
                        .join("; ")
                ),
            )
            .at("image");
            refusal.options = options(&ctx, op, many);
            Err(refusal)
        }
    }
}

/// A length an op gives: EMU as a number, or text with a unit.
fn length(op: &Value, k: &str) -> Result<Option<i64>> {
    let bad = |v: &Value| {
        invalid(format!(
            "\"{k}\" must be a length such as \"2in\", \"5cm\", \"40mm\", \"120pt\", \"96px\", or EMU as a number (914400 per inch); got {v}"
        ))
        .at(k.to_string())
    };
    let v = match op.get(k) {
        None | Some(Value::Null) => return Ok(None),
        Some(v) => v,
    };
    let emu = match v {
        Value::Number(n) => n.as_f64(),
        Value::String(s) => {
            let s = s.trim().to_ascii_lowercase();
            let split = s
                .find(|c: char| !(c.is_ascii_digit() || c == '.'))
                .unwrap_or(s.len());
            let per_unit = match s[split..].trim() {
                "in" | "inch" | "inches" | "\"" => 914_400.0,
                "cm" => 360_000.0,
                "mm" => 36_000.0,
                "pt" => 12_700.0,
                "px" => 9_525.0,
                "emu" | "" => 1.0,
                _ => return Err(bad(v)),
            };
            s[..split].parse::<f64>().ok().map(|n| n * per_unit)
        }
        _ => None,
    };
    match emu {
        // a page is never wider than 22 inches
        Some(e) if (1.0..=20_116_800.0 * 4.0).contains(&e) => Ok(Some(e.round() as i64)),
        _ => Err(bad(v)),
    }
}

fn set_extent(doc: &mut XmlDoc, frame: NodeId, cx: i64, cy: i64) {
    let mut targets: Vec<NodeId> = doc.child(frame, WP, "extent").into_iter().collect();
    // the picture's own transform: pic:spPr/a:xfrm/a:ext
    for n in doc.descendants(frame) {
        if doc.is(n, A, "ext")
            && doc.parent(n).is_some_and(|x| {
                doc.is(x, A, "xfrm") && doc.parent(x).is_some_and(|sp| doc.is(sp, PIC, "spPr"))
            })
        {
            targets.push(n);
        }
    }
    for t in targets {
        doc.set_attr_q(t, "cx", NS_NONE, &cx.to_string());
        doc.set_attr_q(t, "cy", NS_NONE, &cy.to_string());
    }
}

pub(super) fn replace_image(engine: &mut DocxEngine, op: &Value, ctx: &mut OpCtx) -> Result<()> {
    let path = super::string(op, "path")?;
    let data = super::string(op, "data")?;
    let (width, height) = (length(op, "width")?, length(op, "height")?);
    let target = find_picture(engine, op)?;
    let image = load_image(engine, path.as_deref(), data.as_deref(), "path")?;
    let p = &target.picture;
    let size = match (width, height) {
        (None, None) => None,
        (w, h) => {
            let Some(frame) = p.frame.filter(|_| !p.vml) else {
                return Err(unsupported(
                    "the picture is a VML picture (w:pict), whose size is written in a style the engine does not rewrite; leave out \"width\" and \"height\" to keep its size",
                )
                .at("width"));
            };
            let (cx, cy) = match (w, h, image.info.pixels) {
                (Some(w), Some(h), _) => (w, h),
                (Some(w), None, Some((pw, ph))) if pw > 0 => {
                    (w, (w as f64 * f64::from(ph) / f64::from(pw)).round() as i64)
                }
                (None, Some(h), Some((pw, ph))) if ph > 0 => {
                    ((h as f64 * f64::from(pw) / f64::from(ph)).round() as i64, h)
                }
                _ => {
                    return Err(invalid(
                        "the new image does not say how large it is in pixels, so one of \"width\" / \"height\" cannot be worked out from the other; give both",
                    )
                    .at("width"))
                }
            };
            Some((frame, cx, cy))
        }
    };
    let before_bytes = p
        .media
        .as_ref()
        .and_then(|m| engine.pkg.part(m).ok())
        .map(|b| b.len());
    let swapped = swap_media(engine, &target.part, p.node, p.vml, &image)?;
    if let Some((frame, cx, cy)) = size {
        let doc = engine.doc_mut(&target.part)?;
        set_extent(doc, frame, cx, cy);
    }
    if swapped.unchanged && size.is_none() {
        ctx.warn(format!(
            "{} at {} already shows this image; nothing changed",
            p.id, target.at
        ));
        return Ok(());
    }
    let shown = size.map(|(_, cx, cy)| (cx, cy)).or(p.extent);
    let mut after = json!({
        "part": swapped.new_part,
        "bytes": image.bytes.len(),
        "format": image.info.ext,
    });
    if let Some(e) = shown {
        after["size"] = json!(inches(e));
    }
    ctx.requested(
        target.at.clone(),
        "image",
        Some(json!({"part": swapped.old_part, "bytes": before_bytes, "picture": p.id})),
        Some(after),
    );
    if swapped.isolated {
        ctx.side_effect(
            swapped.new_part.clone(),
            "media_part",
            None,
            Some(json!(format!(
                "new media part and relationship for {} only: {} is also used by {}, which keep it",
                p.id,
                swapped.old_part,
                if p.shared_with.is_empty() {
                    "other parts of the document".to_string()
                } else {
                    p.shared_with.join(", ")
                }
            ))),
        );
    } else if swapped.new_part != swapped.old_part {
        ctx.side_effect(
            swapped.old_part.clone(),
            "media_part",
            Some(json!("removed")),
            Some(json!(format!(
                "the image type changed, so the picture's media part is now {}",
                swapped.new_part
            ))),
        );
    }
    // a frame that keeps its size stretches an image of other proportions
    if let (None, Some((cx, cy)), Some((pw, ph))) = (size, p.extent, image.info.pixels) {
        if cx > 0 && cy > 0 && pw > 0 && ph > 0 {
            let frame = cx as f64 / cy as f64;
            let img = f64::from(pw) / f64::from(ph);
            if (frame / img - 1.0).abs() > 0.02 {
                ctx.warn(format!(
                    "the picture keeps its size ({}), but the new image is {pw}x{ph} pixels, which has other proportions: it will look stretched. Give \"width\" or \"height\" to resize it in proportion",
                    inches((cx, cy))
                ));
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_and_relative_targets() {
        assert_eq!(base64_decode("aGVsbG8=").unwrap(), b"hello");
        assert_eq!(base64_decode("aGVs\nbG8").unwrap(), b"hello");
        assert!(base64_decode("a*b").is_err());
        assert_eq!(
            relative_target("word/document.xml", "word/media/image2.png"),
            "media/image2.png"
        );
        assert_eq!(
            relative_target("word/glossary/document.xml", "word/media/image2.png"),
            "../media/image2.png"
        );
        let op = json!({"width": "2in", "height": 12700, "bad": "2 furlongs", "zero": 0});
        assert_eq!(length(&op, "width").unwrap(), Some(1_828_800));
        assert_eq!(length(&op, "height").unwrap(), Some(12_700));
        assert_eq!(length(&op, "none").unwrap(), None);
        assert!(length(&op, "bad").is_err());
        assert!(length(&op, "zero").is_err());
    }
}
