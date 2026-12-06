//! Stories: every place a document keeps running text.
//!
//! | name          | where                                                   |
//! |---------------|---------------------------------------------------------|
//! | `body`        | `w:body` of the main document                           |
//! | `header1`     | a header part (`word/header1.xml`); `footer2` likewise  |
//! | `footnote:3`  | `w:footnote w:id="3"`; `endnote:2` likewise             |
//! | `comment:5`   | `w:comment w:id="5"`                                    |
//! | `textbox:2`   | the second `w:txbxContent`, counted through the stories |
//!
//! A text box is its own story: its paragraphs are not paragraphs of the
//! story that holds the box. Word stores many text boxes twice (the drawing
//! in `mc:Choice`, a VML copy in `mc:Fallback`); the fallback copy is the
//! story's `mirror`, never a story of its own, and is skipped by every walk
//! ([`in_fallback`]) so its text and ids are not counted twice.

use crate::names::{MC, W};
use crate::{refuse, DocxEngine};
use lumeo_core::xmltree::{NodeId, XmlDoc};
use lumeo_core::{FixOption, RefusalKind, Result};
use serde_json::json;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StoryKind {
    Body,
    Header,
    Footer,
    Footnote,
    Endnote,
    Comment,
    TextBox,
}

impl StoryKind {
    pub fn as_str(self) -> &'static str {
        match self {
            StoryKind::Body => "body",
            StoryKind::Header => "header",
            StoryKind::Footer => "footer",
            StoryKind::Footnote => "footnote",
            StoryKind::Endnote => "endnote",
            StoryKind::Comment => "comment",
            StoryKind::TextBox => "textbox",
        }
    }
}

#[derive(Debug, Clone)]
pub struct Story {
    pub name: String,
    pub kind: StoryKind,
    /// Package part holding the story.
    pub part: String,
    /// Container of the story's blocks in that part's tree.
    pub root: NodeId,
    /// Text boxes: the story that holds the box.
    pub host: Option<String>,
    /// Text boxes: the `w:txbxContent` of the `mc:Fallback` copy.
    pub mirror: Option<NodeId>,
}

/// True for `mc:Fallback`: the copy of a drawing for older readers.
pub fn is_fallback(doc: &XmlDoc, id: NodeId) -> bool {
    doc.is(id, MC, "Fallback")
}

/// True when `id` lies inside an `mc:Fallback`.
pub fn in_fallback(doc: &XmlDoc, id: NodeId) -> bool {
    doc.ancestor(id, MC, "Fallback").is_some()
}

/// Element descendants of `root` that belong to the live document (nothing
/// inside `mc:Fallback`).
pub fn live_descendants(doc: &XmlDoc, root: NodeId) -> Vec<NodeId> {
    doc.descendants_filtered(root, &is_fallback)
}

fn part_story_name(part: &str, kind: &str, ordinal: usize) -> String {
    let stem = part
        .rsplit('/')
        .next()
        .unwrap_or(part)
        .trim_end_matches(".xml");
    let digits = stem.strip_prefix(kind).unwrap_or("x");
    if !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()) {
        stem.to_string()
    } else {
        format!("{kind}{ordinal}")
    }
}

impl DocxEngine {
    /// Every story, in reading order: body, headers, footers, footnotes,
    /// endnotes, comments, then the text boxes found in those.
    pub fn stories(&self) -> Result<Vec<Story>> {
        let mut out: Vec<Story> = vec![];
        let main = self.main_part().to_string();
        let doc = self.doc(&main)?;
        let body = doc
            .child(doc.root(), W, "body")
            .expect("checked when the document was opened");
        out.push(Story {
            name: "body".into(),
            kind: StoryKind::Body,
            part: main.clone(),
            root: body,
            host: None,
            mirror: None,
        });
        let rels = lumeo_core::rels::relationships(&self.pkg, &main)?;
        for (kind, word) in [(StoryKind::Header, "header"), (StoryKind::Footer, "footer")] {
            let mut parts: Vec<String> = rels
                .iter()
                .filter(|r| r.short_type() == word && !r.external)
                .filter_map(|r| r.target_part.clone())
                .filter(|p| self.pkg.has_part(p))
                .collect();
            parts.sort_by_key(|p| {
                let digits: String = p.chars().filter(|c| c.is_ascii_digit()).collect();
                (digits.parse::<u64>().unwrap_or(u64::MAX), p.clone())
            });
            parts.dedup();
            for (i, part) in parts.iter().enumerate() {
                let d = self.doc(part)?;
                let mut name = part_story_name(part, word, i + 1);
                if out.iter().any(|s| s.name == name) {
                    name = format!("{word}{}", out.len());
                }
                out.push(Story {
                    name,
                    kind,
                    part: part.clone(),
                    root: d.root(),
                    host: None,
                    mirror: None,
                });
            }
        }
        for (kind, rel, element) in [
            (StoryKind::Footnote, "footnotes", "footnote"),
            (StoryKind::Endnote, "endnotes", "endnote"),
            (StoryKind::Comment, "comments", "comment"),
        ] {
            let Some(part) = rels
                .iter()
                .find(|r| r.short_type() == rel && !r.external)
                .and_then(|r| r.target_part.clone())
                .filter(|p| self.pkg.has_part(p))
            else {
                continue;
            };
            let d = self.doc(&part)?;
            for node in d.elements(d.root()) {
                if !d.is(node, W, element) {
                    continue;
                }
                // separators and continuation notices are layout, not text
                let ty = d.attr(node, W, "type");
                if matches!(ty.as_deref(), Some(t) if t != "normal") {
                    continue;
                }
                let Some(id) = d.attr(node, W, "id") else {
                    continue;
                };
                out.push(Story {
                    name: format!("{}:{id}", kind.as_str()),
                    kind,
                    part: part.clone(),
                    root: node,
                    host: None,
                    mirror: None,
                });
            }
        }
        // text boxes, numbered through the stories above
        let mut boxes: Vec<Story> = vec![];
        for s in &out {
            let d = self.doc(&s.part)?;
            for node in live_descendants(&d, s.root) {
                if !d.is(node, W, "txbxContent") {
                    continue;
                }
                let host = boxes
                    .iter()
                    .rev()
                    .find(|b| b.part == s.part && d.is_ancestor_or_self(b.root, node))
                    .map_or_else(|| s.name.clone(), |b| b.name.clone());
                boxes.push(Story {
                    name: format!("textbox:{}", boxes.len() + 1),
                    kind: StoryKind::TextBox,
                    part: s.part.clone(),
                    root: node,
                    host: Some(host),
                    mirror: mirror_of(&d, node),
                });
            }
        }
        out.extend(boxes);
        Ok(out)
    }

    /// One story by name, or a refusal listing the names that exist.
    pub fn story(&self, name: &str) -> Result<Story> {
        let stories = self.stories()?;
        let wanted = name.trim();
        let wanted =
            if wanted.eq_ignore_ascii_case("main") || wanted.eq_ignore_ascii_case("document") {
                "body"
            } else {
                wanted
            };
        if let Some(s) = stories.iter().find(|s| s.name.eq_ignore_ascii_case(wanted)) {
            return Ok(s.clone());
        }
        let prefix = wanted
            .split(|c: char| c == ':' || c.is_ascii_digit())
            .next()
            .unwrap_or("")
            .to_ascii_lowercase();
        let near: Vec<&Story> = stories
            .iter()
            .filter(|s| !prefix.is_empty() && s.name.starts_with(&prefix))
            .collect();
        let names: Vec<String> = stories.iter().map(|s| s.name.clone()).collect();
        let mut r = refuse(
            RefusalKind::TargetNotFound,
            format!(
                "no story named '{name}'. Stories in this document: {}",
                short_list(&names, 30)
            ),
        )
        .at(name.to_string());
        for s in near.into_iter().take(6) {
            r = r.with_option(FixOption::call(
                format!("Read {}", s.name),
                json!({"tool": "read", "target": s.name}),
            ));
        }
        Err(r)
    }
}

pub(crate) fn short_list(names: &[String], show: usize) -> String {
    if names.len() <= show {
        names.join(", ")
    } else {
        format!(
            "{}, ... (+{} more)",
            names[..show].join(", "),
            names.len() - show
        )
    }
}

/// The fallback copy of a text box: the `w:txbxContent` at the same position
/// under the `mc:Fallback` of the box's `mc:AlternateContent`.
fn mirror_of(doc: &XmlDoc, txbx: NodeId) -> Option<NodeId> {
    let choice = doc.ancestor(txbx, MC, "Choice")?;
    let alt = doc
        .parent(choice)
        .filter(|&a| doc.is(a, MC, "AlternateContent"))?;
    let fallback = doc.child(alt, MC, "Fallback")?;
    let in_choice: Vec<NodeId> = doc
        .descendants(choice)
        .into_iter()
        .filter(|&n| doc.is(n, W, "txbxContent"))
        .collect();
    let in_fallback: Vec<NodeId> = doc
        .descendants(fallback)
        .into_iter()
        .filter(|&n| doc.is(n, W, "txbxContent"))
        .collect();
    if in_choice.len() != in_fallback.len() {
        return None;
    }
    let k = in_choice.iter().position(|&n| n == txbx)?;
    in_fallback.get(k).copied()
}
