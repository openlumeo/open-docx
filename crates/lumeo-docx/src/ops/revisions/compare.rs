//! `compare`: mark how the open document differs from an earlier version,
//! as tracked changes by one author. Accepting every change gives the open
//! (revised) document; rejecting every change gives the original's text.
//!
//! How the two bodies are compared:
//! 1. Blocks (paragraphs and tables) are aligned by a longest common
//!    subsequence over their normalised text; blocks left over between two
//!    matches pair up when they share half their words, or when exactly one
//!    paragraph (or table) stands against one.
//! 2. A paired paragraph is compared word by word: removed words come in
//!    from the original as `w:del` runs with the original's formatting, new
//!    words are wrapped in `w:ins`. Text that stayed but changed formatting
//!    gets a `w:rPrChange`; changed paragraph properties a `w:pPrChange`.
//! 3. A paragraph only in the revised document is marked inserted (text and
//!    paragraph mark); one only in the original is brought in and marked
//!    deleted.
//! 4. Paired tables are compared row by row (rows aligned like blocks, and
//!    position by position when as many rows changed as were replaced);
//!    paired rows with the same number of cells are compared cell by cell.
//!    Other rows are marked inserted or deleted (`w:trPr`).
//!
//! Refused, never half done: documents with pending revisions, and
//! original-only content that cannot be carried into another package (a
//! note reference, a picture or embedded object, an equation), or a
//! block-level equation or drawing that changed. A block-level content
//! control is compared through its blocks.

use super::diff::{align, likeness, opcodes, tokens, word_bag, Tag};
use crate::anchor::clip;
use crate::edit::{
    ensure_space_preserve, sibling_groups, split_after, split_before, wrap_deleted, IdAlloc,
};
use crate::model::{cells, rows, ItemKind, Mark, ParaModel, StoryModel};
use crate::names::{M, MC, R, W, W14};
use crate::ops::paragraphs::{ensure_ppr, mark_paragraph};
use crate::ops::OpCtx;
use crate::read::revisions::inventory;
use crate::read::ReadCtx;
use crate::track::{mark_run_deleted, new_revision, Track};
use crate::{invalid, unsupported, DocxEngine};
use lumeo_core::xmltree::{NodeId, XmlDoc};
use lumeo_core::{FixOption, Package, Result};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};

/// What the receipt says when a content control exists in one document only.
const WRAPPER_NOTE: &str = "a content control that only one of the documents has is marked through its paragraphs; the control itself is not a tracked change and stays, empty, when its insertion is rejected or its deletion accepted";

/// Score of two blocks with the same normalised text.
const SAME: u32 = 1000;
/// Share of common words (per mille) from which two blocks are one block edited.
const ALIKE: u32 = 500;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Para,
    Table,
    /// A block-level content control or custom-XML element: its blocks are
    /// compared like those of the body.
    Wrapper,
    /// Anything else (a block-level equation, a drawing): compared as a whole.
    Other,
}

struct Blk {
    node: NodeId,
    kind: Kind,
    key: String,
    bag: Vec<u64>,
    /// Tables: the text of the first row. Wrappers: the element's name.
    head: String,
    /// Rows: number of cells.
    width: usize,
}

/// One stretch of a paragraph's comparison text.
#[derive(Debug, Clone, Copy)]
struct Unit {
    start: usize,
    end: usize,
    item: usize,
    /// A mark that is compared as one token (a field boundary, a note
    /// reference, a drawing).
    opaque: bool,
}

#[derive(Debug, Default)]
struct Stats {
    insertions: usize,
    deletions: usize,
    formatting: usize,
    paragraphs_inserted: usize,
    paragraphs_deleted: usize,
    rows_inserted: usize,
    rows_deleted: usize,
    changed: Vec<String>,
}

struct Cmp<'a> {
    src: &'a XmlDoc,
    src_model: &'a StoryModel,
    dst_model: StoryModel,
    track: &'a Track,
    ids: IdAlloc,
    used: Vec<u64>,
    stats: Stats,
    warnings: Vec<String>,
    prefixes: BTreeMap<String, bool>,
    /// The lists (w:num ids) the revised document defines.
    num_ids: BTreeSet<String>,
}

fn norm(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn transparent(m: Mark) -> bool {
    matches!(
        m,
        Mark::BookmarkStart
            | Mark::BookmarkEnd
            | Mark::CommentStart
            | Mark::CommentEnd
            | Mark::CommentRef
    )
}

/// The text two paragraphs are compared by: their characters, with one
/// token for every mark that is not text.
fn diff_string(doc: &XmlDoc, pm: &ParaModel) -> (String, Vec<Unit>) {
    let mut s = String::new();
    let mut units = vec![];
    for (i, it) in pm.items.iter().enumerate() {
        if it.is_deleted() {
            continue;
        }
        let start = s.len();
        let opaque = match it.kind {
            ItemKind::Text | ItemKind::Special if !it.ctx.in_code => {
                s.push_str(&it.text);
                false
            }
            ItemKind::Text | ItemKind::Special => {
                s.push_str("\u{e000}tx");
                s.push_str(&it.text);
                true
            }
            ItemKind::Mark(m) if transparent(m) => continue,
            ItemKind::Mark(m) => {
                s.push('\u{e000}');
                match m {
                    Mark::FootnoteRef => s.push_str("fn"),
                    Mark::EndnoteRef => s.push_str("en"),
                    Mark::FieldBegin => s.push_str("fb"),
                    Mark::FieldSeparate => s.push_str("fs"),
                    Mark::FieldEnd => s.push_str("fe"),
                    Mark::FieldCode => {
                        s.push_str("fc");
                        s.push_str(&it.text);
                    }
                    Mark::Object => s.push_str("ob"),
                    Mark::Math => {
                        s.push_str("ma");
                        for n in doc.descendants(it.node) {
                            if doc.local(n) == "t" {
                                s.push_str(&doc.own_text(n));
                            }
                        }
                    }
                    Mark::NoteMark => s.push_str("nm"),
                    _ => {
                        s.push_str("ot");
                        s.push_str(doc.local(it.node));
                    }
                }
                true
            }
        };
        if s.len() > start {
            units.push(Unit {
                start,
                end: s.len(),
                item: i,
                opaque,
            });
        }
    }
    (s, units)
}

/// A canonical spelling of an element, whatever prefixes and attribute
/// order the file uses. Children named in `skip` are left out.
fn signature(doc: &XmlDoc, node: Option<NodeId>, skip: &[&str]) -> String {
    fn write(doc: &XmlDoc, n: NodeId, out: &mut String) {
        let e = doc.el(n);
        out.push_str(&format!("<{}:{}", e.ns, e.local()));
        let mut attrs: Vec<(u8, &str, String)> = e
            .attrs
            .iter()
            .filter(|a| !a.name.starts_with("xmlns") && !a.local().starts_with("rsid"))
            .map(|a| (a.ns, a.local(), a.value()))
            .collect();
        attrs.sort();
        for (ns, local, value) in attrs {
            out.push_str(&format!(" {ns}:{local}={value:?}"));
        }
        out.push('>');
        let mut any = false;
        for c in doc.elements(n) {
            any = true;
            write(doc, c, out);
        }
        if !any {
            out.push_str(&doc.own_text(n));
        }
        out.push_str("</>");
    }
    let mut out = String::new();
    if let Some(n) = node {
        for c in doc.elements(n) {
            if doc.ns(c) == W && skip.contains(&doc.local(c)) {
                continue;
            }
            write(doc, c, &mut out);
        }
    }
    out
}

const MARK_RPR_SKIP: &[&str] = &["ins", "del", "moveFrom", "moveTo", "rPrChange"];
const PPR_SKIP: &[&str] = &["rPr", "sectPr", "pPrChange"];

/// Runs of a paragraph that are not inside another run (a text box in a
/// drawing has runs of its own).
fn top_runs(doc: &XmlDoc, node: NodeId, out: &mut Vec<NodeId>) {
    for c in doc.elements(node) {
        if doc.is(c, W, "r") {
            out.push(c);
        } else if !doc.is(c, W, "pPr") {
            top_runs(doc, c, out);
        }
    }
}

fn declared(doc: &XmlDoc, at: NodeId, attr: &str) -> Option<String> {
    let mut cur = Some(at);
    while let Some(n) = cur {
        if let Some(v) = doc.attr_q(n, attr) {
            return Some(v);
        }
        cur = doc.parent(n);
    }
    None
}

impl Cmp<'_> {
    fn warn(&mut self, w: impl Into<String>) {
        let w = w.into();
        if !self.warnings.contains(&w) {
            self.warnings.push(w);
        }
    }

    fn next_id(&mut self) -> u64 {
        let id = self.ids.take();
        self.used.push(id);
        id
    }

    /// `original p12`: where something is in the original document.
    fn src_at(&self, node: NodeId) -> String {
        let mut cur = Some(node);
        while let Some(n) = cur {
            if let Some(i) = self.src_model.index_of(n) {
                return format!("p{} of the original", i + 1);
            }
            cur = self.src.parent(n);
        }
        // a table or a row: its first paragraph
        self.src
            .descendants(node)
            .into_iter()
            .find_map(|d| self.src_model.index_of(d))
            .map_or_else(
                || "the original".to_string(),
                |i| format!("the table at p{} of the original", i + 1),
            )
    }

    // ------------------------------------------------------------ text of blocks

    fn para_text(doc: &XmlDoc, model: &StoryModel, p: NodeId) -> String {
        match model.index_of(p) {
            Some(i) => diff_string(doc, &model.paras[i]).0,
            None => crate::read::revisions::text_of(doc, p),
        }
    }

    fn deep_text(doc: &XmlDoc, model: &StoryModel, node: NodeId) -> String {
        let mut out = String::new();
        for d in doc.descendants(node) {
            if doc.is(d, W, "p") && model.index_of(d).is_some() {
                out.push_str(&Self::para_text(doc, model, d));
                out.push('\n');
            }
        }
        out
    }

    fn blocks_of(doc: &XmlDoc, model: &StoryModel, container: NodeId) -> Vec<Blk> {
        let mut out = vec![];
        for c in doc.elements(container) {
            let (kind, text) = if doc.is(c, W, "p") {
                (Kind::Para, Self::para_text(doc, model, c))
            } else if doc.is(c, W, "tbl") {
                (Kind::Table, Self::deep_text(doc, model, c))
            } else if doc.ns(c) == W && matches!(doc.local(c), "sdt" | "customXml") {
                (Kind::Wrapper, Self::deep_text(doc, model, c))
            } else if doc.ns(c) == MC || doc.ns(c) == M {
                let all: String = doc
                    .descendants(c)
                    .into_iter()
                    .filter(|&d| doc.elements(d).next().is_none())
                    .map(|d| doc.own_text(d))
                    .collect();
                (Kind::Other, format!("{}\u{1}{all}", doc.local(c)))
            } else {
                // properties, range markers, proofing marks
                continue;
            };
            let head = match kind {
                Kind::Table => rows(doc, c)
                    .first()
                    .map(|&r| norm(&Self::deep_text(doc, model, r)))
                    .unwrap_or_default(),
                Kind::Wrapper => doc.local(c).to_string(),
                _ => String::new(),
            };
            out.push(Blk {
                node: c,
                kind,
                bag: word_bag(&text),
                key: norm(&text),
                head,
                width: 0,
            });
        }
        out
    }

    fn rows_of(doc: &XmlDoc, model: &StoryModel, tbl: NodeId) -> Vec<Blk> {
        rows(doc, tbl)
            .into_iter()
            .map(|r| {
                let cs = cells(doc, r);
                let text = cs
                    .iter()
                    .map(|&c| norm(&Self::deep_text(doc, model, c)))
                    .collect::<Vec<_>>()
                    .join("\u{1}");
                Blk {
                    node: r,
                    kind: Kind::Table,
                    bag: word_bag(&text),
                    key: text,
                    head: String::new(),
                    width: cs.len(),
                }
            })
            .collect()
    }

    /// Align the blocks (or rows) of the original with those of the revised
    /// document.
    fn pair_up(
        &self,
        a: &[Blk],
        b: &[Blk],
        rows: bool,
        at: &str,
    ) -> Result<Vec<(Option<usize>, Option<usize>)>> {
        let same = |x: &Blk, y: &Blk| x.kind == y.kind && x.key == y.key && x.width == y.width;
        let mut pre = 0;
        while pre < a.len() && pre < b.len() && same(&a[pre], &b[pre]) {
            pre += 1;
        }
        let mut suf = 0;
        while suf < a.len() - pre
            && suf < b.len() - pre
            && same(&a[a.len() - 1 - suf], &b[b.len() - 1 - suf])
        {
            suf += 1;
        }
        let (ma, mb) = (&a[pre..a.len() - suf], &b[pre..b.len() - suf]);
        let score = |i: usize, j: usize| -> u32 {
            let (x, y) = (&ma[i], &mb[j]);
            if x.kind != y.kind
                || (rows && x.width != y.width)
                || (x.kind == Kind::Wrapper && x.head != y.head)
            {
                return 0;
            }
            if x.key == y.key {
                return SAME;
            }
            if x.kind == Kind::Other {
                return 0;
            }
            let l = likeness(&x.bag, &y.bag);
            if l >= ALIKE {
                l * 6 / 10
            } else if !rows && x.kind == Kind::Table && !x.head.is_empty() && x.head == y.head {
                ALIKE * 6 / 10
            } else {
                0
            }
        };
        let Some(mid) = align(ma.len(), mb.len(), &score) else {
            return Err(unsupported(format!(
                "{at}: {} blocks of the original stand against {} of the revised document with nothing in common to line them up by; the two are too different to compare",
                ma.len(),
                mb.len()
            ))
            .at("original"));
        };
        // what stays unpaired between two pairs: one against one is an edit
        // of the same block; rows are also paired position by position
        let mut fixed: Vec<(Option<usize>, Option<usize>)> = vec![];
        let mut k = 0;
        while k < mid.len() {
            if mid[k].0.is_some() && mid[k].1.is_some() {
                fixed.push(mid[k]);
                k += 1;
                continue;
            }
            let mut end = k;
            while end < mid.len() && !(mid[end].0.is_some() && mid[end].1.is_some()) {
                end += 1;
            }
            let gone: Vec<usize> = mid[k..end].iter().filter_map(|x| x.0).collect();
            let new: Vec<usize> = mid[k..end].iter().filter_map(|x| x.1).collect();
            let pairable = |i: usize, j: usize| {
                ma[i].kind == mb[j].kind
                    && ma[i].kind != Kind::Other
                    && ma[i].width == mb[j].width
                    && (ma[i].kind != Kind::Wrapper || ma[i].head == mb[j].head)
            };
            let one_to_one = gone.len() == new.len()
                && !gone.is_empty()
                && (gone.len() == 1 || rows)
                && gone.iter().zip(&new).all(|(&i, &j)| pairable(i, j));
            if one_to_one {
                fixed.extend(gone.iter().zip(&new).map(|(&i, &j)| (Some(i), Some(j))));
            } else {
                fixed.extend_from_slice(&mid[k..end]);
            }
            k = end;
        }
        let mut out: Vec<(Option<usize>, Option<usize>)> =
            (0..pre).map(|i| (Some(i), Some(i))).collect();
        out.extend(
            fixed
                .into_iter()
                .map(|(i, j)| (i.map(|i| i + pre), j.map(|j| j + pre))),
        );
        out.extend((0..suf).map(|k| (Some(a.len() - suf + k), Some(b.len() - suf + k))));
        Ok(out)
    }

    // ------------------------------------------------------------ bringing content in

    fn prefix_ok(&mut self, dst: &XmlDoc, dst_at: NodeId, src_at: NodeId, name: &str) -> bool {
        let Some((prefix, _)) = name.split_once(':') else {
            return true;
        };
        if prefix == "xml" {
            return true;
        }
        if let Some(&ok) = self.prefixes.get(prefix) {
            return ok;
        }
        let attr = format!("xmlns:{prefix}");
        let (s, d) = (
            declared(self.src, src_at, &attr),
            declared(dst, dst_at, &attr),
        );
        let ok = s.is_some() && s == d;
        self.prefixes.insert(prefix.to_string(), ok);
        ok
    }

    /// Copy an element of the original into the revised document's tree.
    /// Returns the copies (none for an element that is left behind, several
    /// for a wrapper that is opened up).
    fn import(&mut self, dst: &mut XmlDoc, dst_at: NodeId, node: NodeId) -> Result<Vec<NodeId>> {
        let src = self.src;
        let e = src.el(node);
        let cannot = |what: &str, s: &Cmp| {
            unsupported(format!(
                "{} holds {what} that the revised document no longer has; a redline cannot carry it from one document into the other yet. Nothing was written",
                s.src_at(node)
            ))
            .at("original")
        };
        if e.ns == W {
            match e.local() {
                "numPr" => {
                    let id = src
                        .child(node, W, "numId")
                        .and_then(|n| src.attr(n, W, "val"))
                        .unwrap_or_default();
                    if id != "0" && !self.num_ids.contains(&id) {
                        self.warn("a list paragraph of the original uses list numbering the revised document does not define; it is carried into the redline without its numbering");
                        return Ok(vec![]);
                    }
                }
                "bookmarkStart" => {
                    self.warn("a bookmark in deleted text of the original is not carried into the redline");
                    return Ok(vec![]);
                }
                "bookmarkEnd"
                | "commentRangeStart"
                | "commentRangeEnd"
                | "commentReference"
                | "proofErr"
                | "permStart"
                | "permEnd"
                | "lastRenderedPageBreak" => return Ok(vec![]),
                "sectPr" => {
                    self.warn("a section break in deleted text of the original is not carried into the redline");
                    return Ok(vec![]);
                }
                "footnoteReference" => return Err(cannot("a footnote", self)),
                "endnoteReference" => return Err(cannot("an endnote", self)),
                "drawing" | "pict" | "object" => {
                    return Err(cannot("a picture, drawing or embedded object", self))
                }
                "hyperlink" if e.attrs.iter().any(|a| a.ns == R) => {
                    self.warn("a hyperlink in deleted text of the original is shown as deleted text without its link");
                    let mut out = vec![];
                    for k in src.elements(node).collect::<Vec<_>>() {
                        out.extend(self.import(dst, dst_at, k)?);
                    }
                    return Ok(out);
                }
                _ => {}
            }
        } else if e.ns == M {
            return Err(cannot("an equation", self));
        } else if e.ns == MC {
            return Err(cannot("a drawing or text box", self));
        }
        if e.attrs.iter().any(|a| a.ns == R) {
            return Err(cannot("a link to another part of its package", self));
        }
        if !self.prefix_ok(dst, dst_at, node, &e.name) {
            return Err(unsupported(format!(
                "the two documents bind the XML prefix of <{}> differently, so content of the original cannot be copied into the revised document",
                e.name
            ))
            .at("original"));
        }
        let copy = dst.new_element_q(&e.name, e.ns);
        for a in &e.attrs {
            if a.name.starts_with("xmlns")
                || (a.ns == W14 && matches!(a.local(), "paraId" | "textId"))
            {
                continue;
            }
            if !self.prefix_ok(dst, dst_at, node, &a.name) {
                continue;
            }
            dst.set_attr_q(copy, &a.name, a.ns, &a.value());
        }
        let kids: Vec<NodeId> = src.elements(node).collect();
        if kids.is_empty() {
            let t = src.own_text(node);
            if !t.is_empty() {
                dst.set_text(copy, &t);
            }
        } else {
            for k in kids {
                for c in self.import(dst, dst_at, k)? {
                    dst.append(copy, c);
                }
            }
        }
        // a run left with nothing but its formatting says nothing
        if e.ns == W && e.local() == "r" && dst.elements(copy).all(|c| dst.is(c, W, "rPr")) {
            return Ok(vec![]);
        }
        Ok(vec![copy])
    }

    // ------------------------------------------------------------ whole blocks

    fn mark_para(&mut self, dst: &mut XmlDoc, p: NodeId, local: &str) {
        let mut runs = vec![];
        top_runs(dst, p, &mut runs);
        if local == "ins" {
            for (first, last) in sibling_groups(dst, &runs) {
                let id = self.next_id();
                let ins = new_revision(dst, first, "ins", id, self.track);
                dst.wrap(first, last, ins);
            }
            self.stats.paragraphs_inserted += 1;
        } else {
            wrap_deleted(dst, &runs, self.track, &mut self.ids, &mut self.used);
            self.stats.paragraphs_deleted += 1;
        }
        let id = self.next_id();
        mark_paragraph(dst, p, local, id, self.track);
    }

    fn mark_row(&mut self, dst: &mut XmlDoc, tr: NodeId, local: &str) {
        let trpr = match dst.child(tr, W, "trPr") {
            Some(t) => t,
            None => {
                let t = dst.new_element(tr, W, "trPr", "w");
                let at = dst
                    .child(tr, W, "tblPrEx")
                    .and_then(|x| dst.index_in_parent(x))
                    .map_or(0, |i| i + 1);
                dst.insert(tr, at, t);
                t
            }
        };
        let id = self.next_id();
        let mark = new_revision(dst, trpr, local, id, self.track);
        match dst.child(trpr, W, "trPrChange") {
            Some(c) => dst.insert_before(c, mark),
            None => dst.append(trpr, mark),
        }
        if local == "ins" {
            self.stats.rows_inserted += 1;
        } else {
            self.stats.rows_deleted += 1;
        }
        for c in cells(dst, tr) {
            self.mark_blocks(dst, c, local);
        }
    }

    /// Mark everything in a container inserted or deleted.
    fn mark_blocks(&mut self, dst: &mut XmlDoc, container: NodeId, local: &str) {
        for c in dst.elements(container).collect::<Vec<_>>() {
            self.mark_block(dst, c, local);
        }
    }

    fn mark_block(&mut self, dst: &mut XmlDoc, node: NodeId, local: &str) {
        if dst.is(node, W, "p") {
            self.mark_para(dst, node, local);
        } else if dst.is(node, W, "tbl") {
            for r in rows(dst, node) {
                self.mark_row(dst, r, local);
            }
        } else if dst.is(node, W, "sdt") {
            if let Some(content) = dst.child(node, W, "sdtContent") {
                self.mark_blocks(dst, content, local);
            }
        } else if dst.is(node, W, "customXml") {
            self.mark_blocks(dst, node, local);
        }
    }

    /// Put a block of the original into the revised tree before `before`
    /// (or at the end of `container`), marked deleted.
    fn bring_deleted(
        &mut self,
        dst: &mut XmlDoc,
        container: NodeId,
        before: Option<NodeId>,
        node: NodeId,
        row: bool,
    ) -> Result<()> {
        let Some(copy) = self.import(dst, container, node)?.into_iter().next() else {
            return Ok(());
        };
        match before {
            Some(b) => dst.insert_before(b, copy),
            None => dst.append(container, copy),
        }
        if row {
            self.mark_row(dst, copy, "del");
        } else {
            self.mark_block(dst, copy, "del");
        }
        Ok(())
    }

    // ------------------------------------------------------------ containers

    fn diff_blocks(&mut self, dst: &mut XmlDoc, sc: NodeId, dc: NodeId) -> Result<()> {
        let a = Self::blocks_of(self.src, self.src_model, sc);
        let b = Self::blocks_of(dst, &self.dst_model, dc);
        let pairs = self.pair_up(&a, &b, false, "the body")?;
        // where a block of the original goes: before the next revised block,
        // else before the section properties that end the body
        let tail = dst
            .elements(dc)
            .rfind(|&c| dst.is(c, W, "sectPr"))
            .filter(|_| dst.is(dc, W, "body"));
        let mut next: Vec<Option<NodeId>> = vec![tail; pairs.len()];
        let mut cur = tail;
        for (k, p) in pairs.iter().enumerate().rev() {
            next[k] = cur;
            if let Some(j) = p.1 {
                cur = Some(b[j].node);
            }
        }
        for (k, p) in pairs.iter().enumerate() {
            match *p {
                (Some(i), Some(j)) => match a[i].kind {
                    Kind::Para => self.diff_paragraph(dst, a[i].node, b[j].node)?,
                    Kind::Table => self.diff_table(dst, a[i].node, b[j].node)?,
                    Kind::Wrapper => self.diff_wrapper(dst, a[i].node, b[j].node)?,
                    Kind::Other => {}
                },
                (Some(i), None) => {
                    if a[i].kind == Kind::Other {
                        return Err(self.other_changed(&format!(
                            "{} (removed in the revised document)",
                            self.src_at(a[i].node)
                        )));
                    }
                    if a[i].kind == Kind::Wrapper {
                        self.warn(WRAPPER_NOTE);
                    }
                    self.stats
                        .changed
                        .push(format!("deleted: {}", clip(&a[i].key, 60)));
                    self.bring_deleted(dst, dc, next[k], a[i].node, false)?;
                }
                (None, Some(j)) => {
                    if b[j].kind == Kind::Other {
                        return Err(self.other_changed(&format!(
                            "'{}' (new or changed in the revised document)",
                            clip(&b[j].key, 60)
                        )));
                    }
                    if b[j].kind == Kind::Wrapper {
                        self.warn(WRAPPER_NOTE);
                    }
                    self.stats
                        .changed
                        .push(format!("inserted: {}", clip(&b[j].key, 60)));
                    self.mark_block(dst, b[j].node, "ins");
                }
                (None, None) => {}
            }
        }
        Ok(())
    }

    /// A content control (or custom-XML element) on both sides: its blocks
    /// are compared; the control itself is the revised one.
    fn diff_wrapper(&mut self, dst: &mut XmlDoc, sw: NodeId, dw: NodeId) -> Result<()> {
        let src = self.src;
        let (sc, dc) = if src.is(sw, W, "sdt") {
            if signature(src, src.child(sw, W, "sdtPr"), &[])
                != signature(dst, dst.child(dw, W, "sdtPr"), &[])
            {
                self.warn("a content control's own settings differ between the two documents; the redline keeps the revised ones and does not mark that change");
            }
            (
                src.child(sw, W, "sdtContent"),
                dst.child(dw, W, "sdtContent"),
            )
        } else {
            (Some(sw), Some(dw))
        };
        match (sc, dc) {
            (Some(sc), Some(dc)) => self.diff_blocks(dst, sc, dc),
            _ => Ok(()),
        }
    }

    fn other_changed(&self, what: &str) -> lumeo_core::Refusal {
        unsupported(format!(
            "a block that is neither a paragraph, a table nor a content control (an equation or a drawing on a line of its own) differs between the two documents: {what}. compare cannot mark a change to such a block yet. Nothing was written"
        ))
        .at("original")
    }

    fn diff_table(&mut self, dst: &mut XmlDoc, st: NodeId, dt: NodeId) -> Result<()> {
        let src = self.src;
        let skip = &["tblPrChange"][..];
        if signature(src, src.child(st, W, "tblPr"), skip)
            != signature(dst, dst.child(dt, W, "tblPr"), skip)
            || signature(src, src.child(st, W, "tblGrid"), &["tblGridChange"])
                != signature(dst, dst.child(dt, W, "tblGrid"), &["tblGridChange"])
        {
            self.warn("a table's properties or column widths differ between the two documents; the redline keeps the revised ones and does not mark that change");
        }
        let a = Self::rows_of(src, self.src_model, st);
        let b = Self::rows_of(dst, &self.dst_model, dt);
        let pairs = self.pair_up(&a, &b, true, &self.src_at(st))?;
        let mut next: Vec<Option<NodeId>> = vec![None; pairs.len()];
        let mut cur = None;
        for (k, p) in pairs.iter().enumerate().rev() {
            next[k] = cur;
            if let Some(j) = p.1 {
                cur = Some(b[j].node);
            }
        }
        for (k, p) in pairs.iter().enumerate() {
            match *p {
                (Some(i), Some(j)) => {
                    if a[i].key == b[j].key {
                        // same text: the cells are still compared for formatting
                    }
                    let (sc, dc) = (cells(src, a[i].node), cells(dst, b[j].node));
                    for (&x, &y) in sc.iter().zip(&dc) {
                        self.diff_blocks(dst, x, y)?;
                    }
                }
                (Some(i), None) => {
                    self.stats.changed.push(format!(
                        "deleted row: {}",
                        clip(&a[i].key.replace('\u{1}', " | "), 60)
                    ));
                    // a row goes into the table itself, also when the next
                    // revised row sits in a wrapper
                    let before = next[k].filter(|&n| dst.parent(n) == Some(dt));
                    self.bring_deleted(dst, dt, before, a[i].node, true)?;
                }
                (None, Some(j)) => {
                    self.stats.changed.push(format!(
                        "inserted row: {}",
                        clip(&b[j].key.replace('\u{1}', " | "), 60)
                    ));
                    self.mark_row(dst, b[j].node, "ins");
                }
                (None, None) => {}
            }
        }
        Ok(())
    }

    // ------------------------------------------------------------ one paragraph

    fn diff_paragraph(&mut self, dst: &mut XmlDoc, sp: NodeId, dp: NodeId) -> Result<()> {
        let src = self.src;
        let (Some(si), Some(di)) = (self.src_model.index_of(sp), self.dst_model.index_of(dp))
        else {
            return Ok(());
        };
        let spm = &self.src_model.paras[si];
        let (a, a_units) = diff_string(src, spm);
        let (b, b_units) = diff_string(dst, &self.dst_model.paras[di]);
        let opaque = |units: &[Unit]| -> Vec<(usize, usize)> {
            units
                .iter()
                .filter(|u| u.opaque)
                .map(|u| (u.start, u.end))
                .collect()
        };
        let (ta, tb) = (tokens(&a, &opaque(&a_units)), tokens(&b, &opaque(&b_units)));
        let wa: Vec<&str> = ta.iter().map(|&(s, e)| &a[s..e]).collect();
        let wb: Vec<&str> = tb.iter().map(|&(s, e)| &b[s..e]).collect();
        // byte ranges of every stretch: (changed?, a0, a1, b0, b1)
        let at = |t: &[(usize, usize)], k: usize, len: usize| t.get(k).map_or(len, |x| x.0);
        let ops: Vec<(bool, usize, usize, usize, usize)> = opcodes(&wa, &wb)
            .into_iter()
            .map(|o| {
                let (a0, b0) = (at(&ta, o.a0, a.len()), at(&tb, o.b0, b.len()));
                let a1 = if o.a1 > o.a0 { ta[o.a1 - 1].1 } else { a0 };
                let b1 = if o.b1 > o.b0 { tb[o.b1 - 1].1 } else { b0 };
                (o.tag == Tag::Changed, a0, a1, b0, b1)
            })
            .collect();

        // nothing the redline cannot carry may be among the removed text
        for &(changed, a0, a1, _, _) in &ops {
            if !changed {
                continue;
            }
            for u in a_units
                .iter()
                .filter(|u| u.start < a1 && u.end > a0 && u.opaque)
            {
                let it = &spm.items[u.item];
                let what = match it.kind {
                    ItemKind::Mark(Mark::FootnoteRef) => "a footnote",
                    ItemKind::Mark(Mark::EndnoteRef) => "an endnote",
                    ItemKind::Mark(Mark::Object) => "a picture, drawing or embedded object",
                    ItemKind::Mark(Mark::Math) => "an equation",
                    ItemKind::Mark(
                        Mark::FieldBegin | Mark::FieldSeparate | Mark::FieldEnd | Mark::FieldCode,
                    ) => continue,
                    _ => "an element that is not text",
                };
                return Err(unsupported(format!(
                    "p{} of the original holds {what} that the revised document no longer has; a redline cannot carry it from one document into the other yet. Nothing was written",
                    si + 1
                ))
                .at("original"));
            }
        }

        // formatting of the text that stayed: found now, while the units
        // describe the paragraph as it is, and recorded after the words
        let differs = src.inner_xml(sp) != dst.inner_xml(dp);
        let mut todo: Vec<(usize, usize, NodeId, usize)> = vec![];
        if differs {
            for &(changed, a0, _, b0, b1) in &ops {
                if changed {
                    continue;
                }
                let mut pos = b0;
                while pos < b1 {
                    let (Some(bu), Some(au)) = (
                        b_units.iter().find(|u| u.start <= pos && pos < u.end),
                        a_units
                            .iter()
                            .find(|u| u.start <= a0 + (pos - b0) && a0 + (pos - b0) < u.end),
                    ) else {
                        break;
                    };
                    let end = bu.end.min(au.end - a0 + b0).min(b1);
                    let s_run = spm.items[au.item].run;
                    let d_run = self.dst_model.paras[di].items[bu.item].run;
                    if let (false, false, Some(sr), Some(dr)) = (bu.opaque, au.opaque, s_run, d_run)
                    {
                        if signature(src, src.child(sr, W, "rPr"), &["rPrChange"])
                            != signature(dst, dst.child(dr, W, "rPr"), &["rPrChange"])
                        {
                            match todo.last_mut() {
                                Some(last)
                                    if last.1 == pos && last.2 == sr && last.3 == bu.item =>
                                {
                                    last.1 = end
                                }
                                _ => todo.push((pos, end, sr, bu.item)),
                            }
                        }
                    }
                    pos = end.max(pos + 1);
                }
            }
        }

        let mut touched = false;
        // 1. words: from the end of the paragraph backwards, so the offsets
        // of what is still to do stay as computed
        for &(changed, a0, a1, b0, b1) in ops.iter().rev() {
            if !changed {
                continue;
            }
            if touched {
                self.dst_model.rebuild_para(dst, di);
            }
            touched = true;
            self.replace_stretch(dst, dp, di, spm, &a_units, (a0, a1), (b0, b1))?;
            self.stats.changed.push(format!(
                "[-{}-][+{}+]",
                clip(&a[a0..a1].replace('\u{e000}', ""), 40),
                clip(&b[b0..b1].replace('\u{e000}', ""), 40)
            ));
        }

        // 2. the formatting changes found above. A stretch lies inside one
        // text node of the revised paragraph, and marking the words split
        // nodes only at the edges of stretches
        if differs {
            for (from, to, s_run, _) in todo.into_iter().rev() {
                if touched {
                    self.dst_model.rebuild_para(dst, di);
                }
                touched = true;
                self.format_change(dst, di, from, to, s_run)?;
            }
            self.paragraph_props(dst, sp, dp)?;
        }
        if touched {
            self.dst_model.rebuild_para(dst, di);
        }
        Ok(())
    }

    /// Replace bytes `b.0..b.1` of the revised paragraph's comparison text
    /// by a tracked insertion, after a tracked deletion of the original's
    /// `a.0..a.1`.
    #[allow(clippy::too_many_arguments)]
    fn replace_stretch(
        &mut self,
        dst: &mut XmlDoc,
        dp: NodeId,
        di: usize,
        spm: &ParaModel,
        a_units: &[Unit],
        a: (usize, usize),
        b: (usize, usize),
    ) -> Result<()> {
        let (_, units) = diff_string(dst, &self.dst_model.paras[di]);
        let items = self.dst_model.paras[di].items.clone();
        let offset_in = |u: &Unit, at: usize| if u.opaque { 0 } else { at - u.start };
        // the deleted runs, built first: an import can still be refused
        let mut del_runs: Vec<NodeId> = vec![];
        if a.1 > a.0 {
            let src = self.src;
            let mut cur: Option<(Option<NodeId>, NodeId)> = None;
            for u in a_units.iter().filter(|u| u.start < a.1 && u.end > a.0) {
                let it = &spm.items[u.item];
                if it.ctx.link.is_some() {
                    self.warn("a hyperlink in deleted text of the original is shown as deleted text without its link");
                }
                if cur.map(|c| c.0) != Some(it.run) {
                    let run = dst.new_element(dp, W, "r", "w");
                    if let Some(rpr) = it.run.and_then(|r| src.child(r, W, "rPr")) {
                        for c in self.import(dst, dp, rpr)? {
                            dst.append(run, c);
                        }
                    }
                    del_runs.push(run);
                    cur = Some((it.run, run));
                }
                let run = cur.expect("set above").1;
                match it.kind {
                    ItemKind::Text | ItemKind::Mark(Mark::FieldCode) => {
                        let (from, to) = if u.opaque {
                            (0, it.text.len())
                        } else {
                            (a.0.max(u.start) - u.start, a.1.min(u.end) - u.start)
                        };
                        let local = if it.kind == ItemKind::Text {
                            "t"
                        } else {
                            "instrText"
                        };
                        let t = dst.new_element(run, W, local, "w");
                        dst.set_text(t, &it.text[from..to]);
                        ensure_space_preserve(dst, t);
                        dst.append(run, t);
                    }
                    _ => {
                        for c in self.import(dst, dp, it.node)? {
                            dst.append(run, c);
                        }
                    }
                }
            }
            del_runs.retain(|&r| dst.elements(r).any(|c| !dst.is(c, W, "rPr")));
            for &r in &del_runs {
                mark_run_deleted(dst, r);
            }
        }

        // the inserted stretch of the revised paragraph
        let covered: Vec<&Unit> = units
            .iter()
            .filter(|u| u.start < b.1 && u.end > b.0)
            .collect();
        let mut first_ins: Option<NodeId> = None;
        if let (Some(first), Some(last)) = (covered.first(), covered.last()) {
            let (fi, li) = (&items[first.item], &items[last.item]);
            if let Some(run) = li.run.and(dst.parent(li.node)) {
                let to = if last.opaque || li.kind != ItemKind::Text {
                    1
                } else {
                    b.1.min(last.end) - last.start
                };
                split_after(dst, run, li.node, to);
            }
            if let Some(run) = fi.run.and(dst.parent(fi.node)) {
                let from = if fi.kind == ItemKind::Text {
                    offset_in(first, b.0.max(first.start))
                } else {
                    0
                };
                split_before(dst, run, fi.node, from);
            }
            let mut nodes: Vec<NodeId> = vec![];
            for it in &items[first.item..=last.item] {
                if it.is_deleted() {
                    continue;
                }
                let n = match (it.run, it.kind) {
                    (Some(_), _) => dst.parent(it.node),
                    (None, ItemKind::Mark(m)) if !transparent(m) => Some(it.node),
                    _ => None,
                };
                if let Some(n) = n {
                    if nodes.last() != Some(&n) {
                        nodes.push(n);
                    }
                }
            }
            for (f, l) in sibling_groups(dst, &nodes) {
                let id = self.next_id();
                let ins = new_revision(dst, f, "ins", id, self.track);
                dst.wrap(f, l, ins);
                first_ins.get_or_insert(ins);
            }
            self.stats.insertions += 1;
        }

        if del_runs.is_empty() {
            return Ok(());
        }
        let id = self.next_id();
        let del = new_revision(dst, dp, "del", id, self.track);
        for r in del_runs {
            dst.append(del, r);
        }
        self.stats.deletions += 1;
        if let Some(ins) = first_ins {
            dst.insert_before(ins, del);
            return Ok(());
        }
        // nothing was inserted here: the deletion stands before the
        // character that follows it, or at the end of the paragraph
        match units.iter().find(|u| u.end > b.0) {
            Some(u) => {
                let it = &items[u.item];
                match it.run.and(dst.parent(it.node)) {
                    Some(run) => {
                        let from = if it.kind == ItemKind::Text {
                            offset_in(u, b.0.max(u.start))
                        } else {
                            0
                        };
                        split_before(dst, run, it.node, from);
                        let run = dst.parent(it.node).expect("attached");
                        dst.insert_before(run, del);
                    }
                    None => dst.insert_before(it.node, del),
                }
            }
            None => match units.last().map(|u| &items[u.item]) {
                Some(it) => {
                    let anchor = it.run.and(dst.parent(it.node)).unwrap_or(it.node);
                    dst.insert_after(anchor, del);
                }
                None => dst.append(dp, del),
            },
        }
        Ok(())
    }

    /// Record that bytes `from..to` of the revised paragraph's comparison
    /// text had the formatting of `s_run` in the original.
    fn format_change(
        &mut self,
        dst: &mut XmlDoc,
        di: usize,
        from: usize,
        to: usize,
        s_run: NodeId,
    ) -> Result<()> {
        let (_, units) = diff_string(dst, &self.dst_model.paras[di]);
        let Some(u) = units.iter().find(|u| u.start <= from && from < u.end) else {
            return Ok(());
        };
        let it = self.dst_model.paras[di].items[u.item].clone();
        let Some(run) = it.run.and(dst.parent(it.node)) else {
            return Ok(());
        };
        let text = it.kind == ItemKind::Text;
        split_after(
            dst,
            run,
            it.node,
            if text { to.min(u.end) - u.start } else { 1 },
        );
        let run = dst.parent(it.node).expect("attached");
        split_before(dst, run, it.node, if text { from - u.start } else { 0 });
        let run = dst.parent(it.node).expect("attached");
        let rpr = match dst.child(run, W, "rPr") {
            Some(r) => r,
            None => {
                let r = dst.new_element(run, W, "rPr", "w");
                dst.insert(run, 0, r);
                r
            }
        };
        if dst.child(rpr, W, "rPrChange").is_some() {
            return Ok(());
        }
        let id = self.next_id();
        let change = new_revision(dst, rpr, "rPrChange", id, self.track);
        let old = dst.new_element(change, W, "rPr", "w");
        dst.append(change, old);
        if let Some(s_rpr) = self.src.child(s_run, W, "rPr") {
            for c in self.src.elements(s_rpr).collect::<Vec<_>>() {
                if self.src.is(c, W, "rPrChange") {
                    continue;
                }
                for k in self.import(dst, rpr, c)? {
                    dst.append(old, k);
                }
            }
        }
        dst.append(rpr, change);
        self.stats.formatting += 1;
        Ok(())
    }

    /// `w:pPrChange` and the paragraph mark's `w:rPrChange` when the
    /// paragraph's own properties differ.
    fn paragraph_props(&mut self, dst: &mut XmlDoc, sp: NodeId, dp: NodeId) -> Result<()> {
        let src = self.src;
        let (s_ppr, d_ppr) = (src.child(sp, W, "pPr"), dst.child(dp, W, "pPr"));
        let s_mark = s_ppr.and_then(|p| src.child(p, W, "rPr"));
        let d_mark = d_ppr.and_then(|p| dst.child(p, W, "rPr"));
        if signature(src, s_mark, MARK_RPR_SKIP) != signature(dst, d_mark, MARK_RPR_SKIP) {
            let ppr = ensure_ppr(dst, dp);
            let rpr = match dst.child(ppr, W, "rPr") {
                Some(r) => r,
                None => {
                    let r = dst.new_element(ppr, W, "rPr", "w");
                    let before = dst
                        .elements(ppr)
                        .find(|&c| dst.is(c, W, "sectPr") || dst.is(c, W, "pPrChange"));
                    match before {
                        Some(b) => dst.insert_before(b, r),
                        None => dst.append(ppr, r),
                    }
                    r
                }
            };
            let id = self.next_id();
            let change = new_revision(dst, rpr, "rPrChange", id, self.track);
            let old = dst.new_element(change, W, "rPr", "w");
            dst.append(change, old);
            if let Some(m) = s_mark {
                for c in src.elements(m).collect::<Vec<_>>() {
                    if src.ns(c) == W && MARK_RPR_SKIP.contains(&src.local(c)) {
                        continue;
                    }
                    for k in self.import(dst, rpr, c)? {
                        dst.append(old, k);
                    }
                }
            }
            dst.append(rpr, change);
            self.stats.formatting += 1;
        }
        if signature(src, s_ppr, PPR_SKIP) != signature(dst, d_ppr, PPR_SKIP) {
            let ppr = ensure_ppr(dst, dp);
            let id = self.next_id();
            let change = new_revision(dst, ppr, "pPrChange", id, self.track);
            let old = dst.new_element(change, W, "pPr", "w");
            dst.append(change, old);
            if let Some(p) = s_ppr {
                for c in src.elements(p).collect::<Vec<_>>() {
                    if src.ns(c) == W && PPR_SKIP.contains(&src.local(c)) {
                        continue;
                    }
                    for k in self.import(dst, ppr, c)? {
                        dst.append(old, k);
                    }
                }
            }
            dst.append(ppr, change);
            self.stats.formatting += 1;
        }
        let sect = |doc: &XmlDoc, ppr: Option<NodeId>| {
            signature(
                doc,
                ppr.and_then(|p| doc.child(p, W, "sectPr")),
                &["sectPrChange"],
            )
        };
        if sect(src, s_ppr) != sect(dst, d_ppr) {
            self.warn("a section break's page setup differs between the two documents; the redline keeps the revised one and does not mark that change");
        }
        Ok(())
    }
}

fn pending(engine: &DocxEngine) -> Result<usize> {
    let ctx = ReadCtx::new(engine)?;
    Ok(inventory(&ctx).iter().filter(|r| !r.is_marker()).count())
}

pub(super) fn compare(engine: &mut DocxEngine, op: &Value, ctx: &mut OpCtx) -> Result<()> {
    let path = op["original"]
        .as_str()
        .map(str::trim)
        .filter(|p| !p.is_empty())
        .ok_or_else(|| {
            invalid("\"original\" must be the path of the earlier version of this document (a .docx file)")
                .at("original")
        })?;
    let Some(track) = Track::parse(op)? else {
        return Err(invalid(
            "compare records the differences as tracked changes and needs their author: \"track\": {\"author\": \"Name\", \"date\": \"2026-07-13T09:00:00Z\"} (date optional)",
        )
        .at("track"));
    };
    let pkg = Package::open_path(path).map_err(|mut r| {
        r.why = format!("could not open the original document '{path}': {}", r.why);
        r.at("original")
    })?;
    let original = DocxEngine::from_package(pkg).map_err(|mut r| {
        r.why = format!("the original '{path}': {}", r.why);
        r.at("original")
    })?;
    let accept_all = json!({"op": "accept_revisions", "all": true});
    let n = pending(engine)?;
    if n > 0 {
        return Err(unsupported(format!(
            "this document has {n} pending revision(s); a redline compares two clean texts. Accept or reject them first (Word's own Compare treats them as accepted)"
        ))
        .at("revisions")
        .with_option(FixOption::ops(
            "Accept every pending revision here, then compare",
            vec![accept_all.clone(), op.clone()],
        ))
        .with_option(FixOption::call(
            "List the pending revisions",
            json!({"tool": "read", "target": "revisions"}),
        )));
    }
    let n = pending(&original)?;
    if n > 0 {
        return Err(unsupported(format!(
            "the original '{path}' has {n} pending revision(s); a redline compares two clean texts. Accept or reject them in a copy of the original first and compare with that copy"
        ))
        .at("original")
        .with_option(FixOption::call(
            "Accept every pending revision in a copy of the original",
            json!({"tool": "apply", "file": path, "ops": [accept_all]}),
        )));
    }

    let src_part = original.main_part().to_string();
    let src = original.doc(&src_part)?;
    let src_body = src
        .child(src.root(), W, "body")
        .expect("checked when the document was opened");
    let src_model = StoryModel::build(&src, src_body);

    // the stories that are not compared, and the sheets both lean on
    let mut differing: Vec<String> = vec![];
    let mut story_parts: Vec<String> = engine.stories()?.into_iter().map(|s| s.part).collect();
    story_parts.extend(original.stories()?.into_iter().map(|s| s.part));
    for rel in ["styles", "numbering"] {
        story_parts.extend(engine.main_related(rel));
    }
    story_parts.sort();
    story_parts.dedup();
    for part in story_parts {
        if part == engine.main_part() || part == src_part {
            continue;
        }
        let (a, b) = (original.pkg.part(&part).ok(), engine.pkg.part(&part).ok());
        if a != b {
            differing.push(part);
        }
    }

    let mut num_ids = BTreeSet::new();
    if let Some(part) = engine.main_related("numbering") {
        let doc = engine.doc(&part)?;
        for n in doc.elements(doc.root()) {
            if doc.is(n, W, "num") {
                num_ids.extend(doc.attr(n, W, "numId"));
            }
        }
    }
    let main = engine.main_part().to_string();
    let ids = IdAlloc::start(engine)?;
    let dst = engine.doc_mut(&main)?;
    let dst_body = dst
        .child(dst.root(), W, "body")
        .expect("checked when the document was opened");
    let mut cmp = Cmp {
        src: &src,
        src_model: &src_model,
        dst_model: StoryModel::build(dst, dst_body),
        track: &track,
        ids,
        used: vec![],
        stats: Stats::default(),
        warnings: vec![],
        prefixes: BTreeMap::new(),
        num_ids,
    };
    cmp.diff_blocks(dst, src_body, dst_body)?;
    let sect = |doc: &XmlDoc, body: NodeId| {
        signature(doc, doc.child(body, W, "sectPr"), &["sectPrChange"])
    };
    if sect(&src, src_body) != sect(dst, dst_body) {
        cmp.warn("the page setup of the last section differs between the two documents; the redline keeps the revised one and does not mark that change");
    }
    let Cmp {
        ids,
        used,
        stats,
        warnings,
        ..
    } = cmp;
    ids.finish(engine);

    if !differing.is_empty() {
        ctx.warn(format!(
            "only the body text is compared. These parts differ between the two documents and are taken from the revised one without marks: {}",
            differing.join(", ")
        ));
    }
    for w in warnings {
        ctx.warn(w);
    }
    if used.is_empty() {
        ctx.warn("the two documents have the same body text and formatting: no revision was written and the output equals the revised document");
    }
    ctx.requested(
        "body",
        "redline",
        Some(json!({"original": path})),
        Some(json!({
            "revisions": used.len(),
            "author": track.author,
            "insertions": stats.insertions,
            "deletions": stats.deletions,
            "formatting_changes": stats.formatting,
            "paragraphs_inserted": stats.paragraphs_inserted,
            "paragraphs_deleted": stats.paragraphs_deleted,
            "rows_inserted": stats.rows_inserted,
            "rows_deleted": stats.rows_deleted,
            "changes": stats.changed.iter().take(40).collect::<Vec<_>>(),
        })),
    );
    Ok(())
}
