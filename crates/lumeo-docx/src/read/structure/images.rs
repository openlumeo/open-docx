//! Pictures: where each one sits, the media part behind it, and whether
//! other pictures use the same part.
//!
//! A picture is an `a:blip` (DrawingML) or a `v:imagedata` (VML) whose
//! relationship id resolves, in the relationships of the part that holds
//! the story, to a media part. Several pictures may point at one media part
//! (one relationship used twice, or two relationships with one target):
//! such a part is `shared`, and changing its bytes changes every one of them.

use super::super::ReadCtx;
use crate::names::{A, R, V, WP};
use lumeo_core::content_types::ContentTypes;
use lumeo_core::xmltree::{NodeId, XmlDoc};
use lumeo_core::Result;
use serde_json::{json, Map, Value};
use std::collections::HashMap;

#[derive(Debug, Clone)]
pub(crate) struct Picture {
    /// `img3`: the third picture of the document, counted through the stories.
    pub id: String,
    /// Index into the stories of the read context.
    pub story: usize,
    /// Paragraph index in that story.
    pub para: Option<usize>,
    /// The `a:blip` or `v:imagedata`.
    pub node: NodeId,
    pub vml: bool,
    pub rid: String,
    /// `r:link`: the image is a file outside the document.
    pub linked: bool,
    /// The media part, when the relationship resolves to one in the package.
    pub media: Option<String>,
    /// `wp:inline` or `wp:anchor` around a DrawingML picture.
    pub frame: Option<NodeId>,
    pub name: Option<String>,
    pub alt_text: Option<String>,
    /// Shown size in EMU (914400 per inch).
    pub extent: Option<(i64, i64)>,
    /// Other pictures (ids) that use the same media part.
    pub shared_with: Vec<String>,
}

/// The relationship attribute a picture element carries.
pub(crate) fn picture_rid(doc: &XmlDoc, n: NodeId) -> Option<(String, bool, bool)> {
    if doc.is(n, A, "blip") {
        if let Some(e) = doc.attr(n, R, "embed").filter(|v| !v.is_empty()) {
            return Some((e, false, false));
        }
        return doc
            .attr(n, R, "link")
            .filter(|v| !v.is_empty())
            .map(|l| (l, true, false));
    }
    if doc.is(n, V, "imagedata") {
        return doc
            .attr(n, R, "id")
            .filter(|v| !v.is_empty())
            .map(|i| (i, false, true));
    }
    None
}

fn emu(doc: &XmlDoc, n: NodeId, name: &str) -> Option<i64> {
    doc.attr_q(n, name)?.trim().parse().ok()
}

/// Every picture of the document, in story order.
pub(crate) fn pictures(ctx: &ReadCtx) -> Vec<Picture> {
    let mut out: Vec<Picture> = vec![];
    for (si, l) in ctx.stories.iter().enumerate() {
        let doc = &*l.doc;
        let rels =
            lumeo_core::rels::relationships(&ctx.engine.pkg, &l.story.part).unwrap_or_default();
        for n in ctx.owned(l) {
            let Some((rid, linked, vml)) = picture_rid(doc, n) else {
                continue;
            };
            let rel = rels.iter().find(|r| r.id == rid);
            let media = rel
                .filter(|r| !r.external)
                .and_then(|r| r.target_part.clone())
                .filter(|p| ctx.engine.pkg.has_part(p));
            let mut frame = None;
            let mut para = None;
            let mut cur = doc.parent(n);
            while let Some(c) = cur {
                if frame.is_none() && (doc.is(c, WP, "inline") || doc.is(c, WP, "anchor")) {
                    frame = Some(c);
                }
                if let Some(i) = l.model.index_of(c) {
                    para = Some(i);
                    break;
                }
                cur = doc.parent(c);
            }
            let pr = frame.and_then(|f| doc.child(f, WP, "docPr"));
            let text = |attr: &str| {
                pr.and_then(|p| doc.attr_q(p, attr))
                    .filter(|v| !v.is_empty())
            };
            let extent = frame
                .and_then(|f| doc.child(f, WP, "extent"))
                .and_then(|e| Some((emu(doc, e, "cx")?, emu(doc, e, "cy")?)));
            out.push(Picture {
                id: format!("img{}", out.len() + 1),
                story: si,
                para,
                node: n,
                vml,
                rid,
                linked: linked || rel.is_some_and(|r| r.external),
                media,
                frame,
                name: text("name"),
                alt_text: text("descr"),
                extent,
                shared_with: vec![],
            });
        }
    }
    let mut users: HashMap<String, Vec<String>> = HashMap::new();
    for p in &out {
        if let Some(m) = &p.media {
            users
                .entry(m.to_ascii_lowercase())
                .or_default()
                .push(p.id.clone());
        }
    }
    for p in &mut out {
        if let Some(m) = &p.media {
            p.shared_with = users[&m.to_ascii_lowercase()]
                .iter()
                .filter(|id| **id != p.id)
                .cloned()
                .collect();
        }
    }
    out
}

/// `1.50in x 0.40in` for a size in EMU.
pub(crate) fn inches(extent: (i64, i64)) -> String {
    format!(
        "{:.2}in x {:.2}in",
        extent.0 as f64 / 914_400.0,
        extent.1 as f64 / 914_400.0
    )
}

/// The text before a picture in its paragraph, to tell pictures apart.
fn lead_text(ctx: &ReadCtx, p: &Picture) -> Option<String> {
    let l = &ctx.stories[p.story];
    let pm = &l.model.paras[p.para?];
    let t = pm.text(crate::model::View::Current);
    let t = t.trim();
    (!t.is_empty()).then(|| crate::anchor::clip(t, 60))
}

pub(crate) fn list(ctx: &ReadCtx) -> Result<Vec<Value>> {
    let types = ContentTypes::load(&ctx.engine.pkg).ok();
    Ok(pictures(ctx)
        .into_iter()
        .map(|p| {
            let l = &ctx.stories[p.story];
            let mut m = Map::new();
            m.insert("id".into(), json!(p.id));
            m.insert(
                "at".into(),
                json!(match p.para {
                    Some(i) => l.address(i),
                    None => l.story.name.clone(),
                }),
            );
            if let Some(t) = lead_text(ctx, &p) {
                m.insert("paragraph_text".into(), json!(t));
            }
            m.insert("rid".into(), json!(p.rid));
            if let Some(part) = &p.media {
                if let Ok(b) = ctx.engine.pkg.part(part) {
                    m.insert("bytes".into(), json!(b.len()));
                    if let Some(info) = sniff(&b) {
                        m.insert("format".into(), json!(info.ext));
                        if let Some((w, h)) = info.pixels {
                            m.insert("pixels".into(), json!(format!("{w}x{h}")));
                        }
                    }
                }
                if let Some(t) = types.as_ref().and_then(|t| t.type_of(part)) {
                    m.insert("content_type".into(), json!(t));
                }
                m.insert("part".into(), json!(part));
            }
            if p.linked {
                m.insert("linked".into(), json!(true));
            }
            if p.vml {
                m.insert("vml".into(), json!(true));
            }
            if !p.shared_with.is_empty() {
                m.insert("shared_with".into(), json!(p.shared_with));
            }
            if let Some(e) = p.extent {
                m.insert("size".into(), json!(inches(e)));
            }
            if let Some(n) = &p.name {
                m.insert("name".into(), json!(n));
            }
            if let Some(a) = &p.alt_text {
                m.insert("alt_text".into(), json!(a));
            }
            Value::Object(m)
        })
        .collect())
}

pub(crate) fn check(ctx: &ReadCtx) -> Vec<String> {
    let types = ContentTypes::load(&ctx.engine.pkg).ok();
    let mut out = vec![];
    for p in pictures(ctx) {
        if p.linked {
            continue;
        }
        let part = &ctx.stories[p.story].story.part;
        match &p.media {
            None => out.push(format!(
                "{part}: the picture relationship {} does not lead to a part of the package",
                p.rid
            )),
            Some(m) => {
                if types.as_ref().is_some_and(|t| t.type_of(m).is_none()) {
                    out.push(format!("{m} has no content type"));
                }
            }
        }
    }
    out.sort();
    out.dedup();
    out
}

// ---------------------------------------------------------------- image files

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ImageInfo {
    /// File extension without the dot.
    pub ext: &'static str,
    pub content_type: &'static str,
    /// Width and height in pixels, when the header gives them.
    pub pixels: Option<(u32, u32)>,
}

fn jpeg_size(b: &[u8]) -> Option<(u32, u32)> {
    let mut i = 2;
    while i + 9 < b.len() {
        if b[i] != 0xFF {
            i += 1;
            continue;
        }
        let marker = b[i + 1];
        // standalone markers have no length
        if marker == 0xFF || marker == 0x01 || (0xD0..=0xD8).contains(&marker) {
            i += if marker == 0xFF { 1 } else { 2 };
            continue;
        }
        let len = usize::from(b[i + 2]) << 8 | usize::from(b[i + 3]);
        let is_sof = (0xC0..=0xCF).contains(&marker) && !matches!(marker, 0xC4 | 0xC8 | 0xCC);
        if is_sof {
            let h = u32::from(b[i + 5]) << 8 | u32::from(b[i + 6]);
            let w = u32::from(b[i + 7]) << 8 | u32::from(b[i + 8]);
            return Some((w, h));
        }
        if len < 2 {
            return None;
        }
        i += 2 + len;
    }
    None
}

/// What kind of image these bytes are: PNG, JPEG or GIF, by their header.
pub(crate) fn sniff(b: &[u8]) -> Option<ImageInfo> {
    let be =
        |o: usize| -> Option<u32> { Some(u32::from_be_bytes(b.get(o..o + 4)?.try_into().ok()?)) };
    if b.starts_with(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]) {
        let pixels = (b.get(12..16) == Some(b"IHDR".as_slice()))
            .then(|| Some((be(16)?, be(20)?)))
            .flatten();
        return Some(ImageInfo {
            ext: "png",
            content_type: "image/png",
            pixels,
        });
    }
    if b.starts_with(&[0xFF, 0xD8, 0xFF]) {
        return Some(ImageInfo {
            ext: "jpeg",
            content_type: "image/jpeg",
            pixels: jpeg_size(b),
        });
    }
    if b.starts_with(b"GIF87a") || b.starts_with(b"GIF89a") {
        let le = |o: usize| {
            b.get(o..o + 2)
                .map(|s| u32::from(s[0]) | u32::from(s[1]) << 8)
        };
        return Some(ImageInfo {
            ext: "gif",
            content_type: "image/gif",
            pixels: le(6).zip(le(8)),
        });
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn image_headers_give_type_and_size() {
        let mut png = vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0, 0, 0, 13];
        png.extend(b"IHDR");
        png.extend([0, 0, 0, 180, 0, 0, 0, 48, 8, 2, 0, 0, 0]);
        let i = sniff(&png).unwrap();
        assert_eq!((i.ext, i.pixels), ("png", Some((180, 48))));

        let mut jpeg = vec![0xFF, 0xD8, 0xFF, 0xE0, 0, 4, 0, 0];
        jpeg.extend([0xFF, 0xC0, 0, 11, 8, 2, 0, 1, 0x8B, 3, 0, 0, 0, 0, 0]);
        let i = sniff(&jpeg).unwrap();
        assert_eq!((i.ext, i.content_type), ("jpeg", "image/jpeg"));
        assert_eq!(i.pixels, Some((395, 512)));

        let gif = b"GIF89a\x10\x00\x08\x00rest";
        assert_eq!(sniff(gif).unwrap().pixels, Some((16, 8)));
        assert!(sniff(b"<svg/>").is_none());
        assert!(sniff(b"").is_none());
        assert_eq!(inches((1_371_600, 365_760)), "1.50in x 0.40in");
    }
}
