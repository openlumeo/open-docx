//! The document model over the lossless tree: blocks (paragraphs, tables),
//! and for every paragraph a flat list of [`Item`]s with an exact map from
//! text offsets back to the runs that hold the text.
//!
//! Nothing here owns XML: a [`StoryModel`] is a view computed from a tree and
//! is rebuilt after an edit (node ids stay valid across edits of the same
//! tree, positions do not).
//!
//! Text projection. A paragraph's text is the concatenation of its visible
//! items: `w:t` as Word reads it (white space at the edges of a `w:t` without
//! `xml:space="preserve"` is not text), `w:tab` and `w:ptab` as TAB, `w:br` and `w:cr` as
//! LF, `w:noBreakHyphen` as U+2011, `w:softHyphen` as U+00AD, `w:sym` as
//! U+FFFC. Field instructions are not text; field results are. Notes,
//! comment references, drawings and math contribute no characters but are
//! kept as [`Mark`] items so an edit can see that it would cross one.
//!
//! Views ([`View`]): `Current` hides pending deletions and move sources
//! (what the document reads now); `Original` hides pending insertions and
//! move destinations (what it read before the pending revisions).

use crate::names::{M, MC, W};
use crate::story::is_fallback;
use lumeo_core::xmltree::{NodeId, XmlDoc};
use std::collections::{BTreeMap, HashMap};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum View {
    Current,
    Original,
}

impl View {
    pub fn parse(s: &str) -> Option<View> {
        match s {
            "current" => Some(View::Current),
            "original" => Some(View::Original),
            _ => None,
        }
    }
    pub fn as_str(self) -> &'static str {
        match self {
            View::Current => "current",
            View::Original => "original",
        }
    }
}

// ---------------------------------------------------------------- blocks

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Block {
    Para(NodeId),
    Table(NodeId),
}

/// Wrappers a block can sit in without changing which container it is in.
fn is_block_wrapper(doc: &XmlDoc, id: NodeId) -> bool {
    doc.ns(id) == W
        && matches!(
            doc.local(id),
            "sdt" | "sdtContent" | "customXml" | "ins" | "del" | "moveFrom" | "moveTo" | "smartTag"
        )
}

fn collect_blocks(doc: &XmlDoc, container: NodeId, out: &mut Vec<Block>) {
    for c in doc.elements(container) {
        if doc.is(c, W, "p") {
            out.push(Block::Para(c));
        } else if doc.is(c, W, "tbl") {
            out.push(Block::Table(c));
        } else if is_block_wrapper(doc, c) {
            collect_blocks(doc, c, out);
        } else if doc.is(c, MC, "AlternateContent") {
            if let Some(choice) = doc.child(c, MC, "Choice") {
                collect_blocks(doc, choice, out);
            }
        }
    }
}

/// The blocks directly in a container (story root, table cell), looking
/// through content controls and block-level revision wrappers.
pub fn blocks(doc: &XmlDoc, container: NodeId) -> Vec<Block> {
    let mut out = vec![];
    collect_blocks(doc, container, &mut out);
    out
}

fn collect_wrapped(doc: &XmlDoc, parent: NodeId, local: &str, out: &mut Vec<NodeId>) {
    for c in doc.elements(parent) {
        if doc.is(c, W, local) {
            out.push(c);
        } else if is_block_wrapper(doc, c) {
            collect_wrapped(doc, c, local, out);
        }
    }
}

/// Rows of a table (`w:tr`), looking through row-level wrappers.
pub fn rows(doc: &XmlDoc, tbl: NodeId) -> Vec<NodeId> {
    let mut out = vec![];
    collect_wrapped(doc, tbl, "tr", &mut out);
    out
}

/// Cells of a row (`w:tc`), looking through cell-level wrappers.
pub fn cells(doc: &XmlDoc, tr: NodeId) -> Vec<NodeId> {
    let mut out = vec![];
    collect_wrapped(doc, tr, "tc", &mut out);
    out
}

fn collect_paragraphs(doc: &XmlDoc, container: NodeId, out: &mut Vec<NodeId>) {
    for b in blocks(doc, container) {
        match b {
            Block::Para(p) => out.push(p),
            Block::Table(t) => {
                for r in rows(doc, t) {
                    for c in cells(doc, r) {
                        collect_paragraphs(doc, c, out);
                    }
                }
            }
        }
    }
}

/// Every paragraph of a story in document order, including those in table
/// cells. `pN` is the N-th entry (1-based). Paragraphs of text boxes inside
/// the story are not included: a text box is its own story.
pub fn story_paragraphs(doc: &XmlDoc, root: NodeId) -> Vec<NodeId> {
    let mut out = vec![];
    collect_paragraphs(doc, root, &mut out);
    out
}

/// Tables directly in a container (`tN` counts these), not nested ones.
pub fn tables(doc: &XmlDoc, container: NodeId) -> Vec<NodeId> {
    blocks(doc, container)
        .into_iter()
        .filter_map(|b| match b {
            Block::Table(t) => Some(t),
            Block::Para(_) => None,
        })
        .collect()
}

fn usize_attr(doc: &XmlDoc, node: Option<NodeId>) -> Option<usize> {
    doc.attr(node?, W, "val")?.trim().parse().ok()
}

/// Cap on a `w:gridSpan`, `w:gridBefore` or `w:gridAfter` value (Word's own
/// limit is 63 columns), so a hostile value cannot overflow the column
/// arithmetic or make an op build one cell per spanned column.
const MAX_GRID_STEP: usize = 4096;

fn grid_attr(doc: &XmlDoc, node: Option<NodeId>) -> Option<usize> {
    usize_attr(doc, node).map(|v| v.min(MAX_GRID_STEP))
}

#[derive(Debug, Clone)]
pub struct CellModel {
    pub node: NodeId,
    /// First grid column the cell covers (0-based).
    pub col: usize,
    /// Number of grid columns it covers (`w:gridSpan`).
    pub span: usize,
    /// `Some(true)`: starts a vertical merge; `Some(false)`: continues one.
    pub vmerge: Option<bool>,
}

#[derive(Debug, Clone)]
pub struct RowModel {
    pub node: NodeId,
    /// Grid columns skipped before the first cell (`w:gridBefore`).
    pub grid_before: usize,
    /// Grid columns skipped after the last cell (`w:gridAfter`).
    pub grid_after: usize,
    pub cells: Vec<CellModel>,
}

/// The visual grid of a table: where each stored cell sits once
/// `w:gridBefore`, `w:gridAfter`, `w:gridSpan` and `w:vMerge` are applied.
pub fn table_grid(doc: &XmlDoc, tbl: NodeId) -> Vec<RowModel> {
    rows(doc, tbl)
        .into_iter()
        .map(|tr| {
            let trpr = doc.child(tr, W, "trPr");
            let before = trpr
                .and_then(|p| grid_attr(doc, doc.child(p, W, "gridBefore")))
                .unwrap_or(0);
            let after = trpr
                .and_then(|p| grid_attr(doc, doc.child(p, W, "gridAfter")))
                .unwrap_or(0);
            let mut col = before;
            let cells = cells(doc, tr)
                .into_iter()
                .map(|tc| {
                    let tcpr = doc.child(tc, W, "tcPr");
                    let span = tcpr
                        .and_then(|p| grid_attr(doc, doc.child(p, W, "gridSpan")))
                        .unwrap_or(1)
                        .max(1);
                    let vmerge = tcpr
                        .and_then(|p| doc.child(p, W, "vMerge"))
                        .map(|v| doc.attr(v, W, "val").as_deref() == Some("restart"));
                    let cell = CellModel {
                        node: tc,
                        col,
                        span,
                        vmerge,
                    };
                    col += span;
                    cell
                })
                .collect();
            RowModel {
                node: tr,
                grid_before: before,
                grid_after: after,
                cells,
            }
        })
        .collect()
}

/// Number of grid columns a table spans.
pub fn grid_width(doc: &XmlDoc, tbl: NodeId, grid: &[RowModel]) -> usize {
    let declared = doc.child(tbl, W, "tblGrid").map_or(0, |g| {
        doc.elements(g).filter(|&c| doc.is(c, W, "gridCol")).count()
    });
    grid.iter()
        .map(|r| r.cells.last().map_or(r.grid_before, |c| c.col + c.span) + r.grid_after)
        .max()
        .unwrap_or(0)
        .max(declared)
}

// ---------------------------------------------------------------- paragraph facts

/// `w:pStyle` of a paragraph.
pub fn para_style(doc: &XmlDoc, p: NodeId) -> Option<String> {
    doc.attr(doc.path(p, W, &["pPr", "pStyle"])?, W, "val")
}

/// A pending revision of the paragraph mark: `("ins" | "del" | "moveFrom" |
/// "moveTo", element)` from `w:pPr/w:rPr`.
pub fn para_mark_revision(doc: &XmlDoc, p: NodeId) -> Option<(&'static str, NodeId)> {
    let rpr = doc.path(p, W, &["pPr", "rPr"])?;
    for kind in ["ins", "del", "moveFrom", "moveTo"] {
        if let Some(n) = doc.child(rpr, W, kind) {
            return Some((kind, n));
        }
    }
    None
}

/// `(numId, ilvl)` of a list paragraph (direct formatting only).
pub fn para_numbering(doc: &XmlDoc, p: NodeId) -> Option<(String, u32)> {
    let numpr = doc.path(p, W, &["pPr", "numPr"])?;
    let id = doc.attr(doc.child(numpr, W, "numId")?, W, "val")?;
    let lvl = doc
        .child(numpr, W, "ilvl")
        .and_then(|l| doc.attr(l, W, "val"))
        .and_then(|v| v.parse().ok())
        .unwrap_or(0);
    Some((id, lvl))
}

#[derive(Debug, Clone, Default)]
pub struct StyleInfo {
    pub id: String,
    pub name: String,
    /// `paragraph`, `character`, `table` or `numbering`.
    pub kind: String,
    pub based_on: Option<String>,
    pub next: Option<String>,
    pub outline_level: Option<u8>,
    pub is_default: bool,
}

/// The style sheet, as far as the engine needs it.
#[derive(Debug, Clone, Default)]
pub struct Styles {
    pub by_id: BTreeMap<String, StyleInfo>,
}

impl Styles {
    pub fn load(doc: &XmlDoc) -> Styles {
        let mut by_id = BTreeMap::new();
        for s in doc.elements(doc.root()) {
            if !doc.is(s, W, "style") {
                continue;
            }
            let Some(id) = doc.attr(s, W, "styleId") else {
                continue;
            };
            let val = |local: &str| doc.child(s, W, local).and_then(|n| doc.attr(n, W, "val"));
            let info = StyleInfo {
                id: id.clone(),
                name: val("name").unwrap_or_else(|| id.clone()),
                kind: doc.attr(s, W, "type").unwrap_or_default(),
                based_on: val("basedOn"),
                next: val("next"),
                outline_level: doc
                    .path(s, W, &["pPr", "outlineLvl"])
                    .and_then(|n| doc.attr(n, W, "val"))
                    .and_then(|v| v.parse().ok()),
                is_default: matches!(doc.attr(s, W, "default").as_deref(), Some("1" | "true")),
            };
            by_id.insert(id, info);
        }
        Styles { by_id }
    }

    /// A style by id, or by display name (case-insensitive, spaces ignored).
    pub fn find(&self, id_or_name: &str) -> Option<&StyleInfo> {
        if let Some(s) = self.by_id.get(id_or_name) {
            return Some(s);
        }
        let fold = |s: &str| s.to_lowercase().replace(' ', "");
        let wanted = fold(id_or_name);
        self.by_id
            .values()
            .find(|s| fold(&s.name) == wanted || fold(&s.id) == wanted)
    }

    pub fn name_of(&self, id: &str) -> String {
        self.by_id
            .get(id)
            .map_or_else(|| id.to_string(), |s| s.name.clone())
    }

    /// Heading level of a paragraph style: 1-9 from `w:outlineLvl` (through
    /// `w:basedOn`) or a "heading N" name; 0 for the Title style.
    pub fn heading_level(&self, style_id: &str) -> Option<u8> {
        let mut cur = self.by_id.get(style_id);
        let mut hops = 0;
        while let Some(s) = cur {
            if let Some(l) = s.outline_level {
                return (l < 9).then_some(l + 1);
            }
            let name = s.name.to_lowercase();
            if let Some(n) = name
                .strip_prefix("heading ")
                .and_then(|n| n.trim().parse::<u8>().ok())
            {
                return (1..=9).contains(&n).then_some(n);
            }
            if name == "title" {
                return Some(0);
            }
            hops += 1;
            if hops > 20 {
                break;
            }
            cur = s.based_on.as_ref().and_then(|b| self.by_id.get(b));
        }
        None
    }
}

/// Heading level of a paragraph: its own `w:outlineLvl`, else its style's.
pub fn heading_level(doc: &XmlDoc, styles: &Styles, p: NodeId) -> Option<u8> {
    if let Some(l) = doc
        .path(p, W, &["pPr", "outlineLvl"])
        .and_then(|n| doc.attr(n, W, "val"))
        .and_then(|v| v.parse::<u8>().ok())
    {
        return (l < 9).then_some(l + 1);
    }
    styles.heading_level(&para_style(doc, p)?)
}

// ---------------------------------------------------------------- text nodes

/// True when white space at the edges of this element's text counts:
/// `xml:space="preserve"` on it or on an ancestor.
pub fn preserves_space(doc: &XmlDoc, node: NodeId) -> bool {
    let mut cur = Some(node);
    while let Some(n) = cur {
        if let Some(v) = doc.attr(n, crate::names::NS_XML, "space") {
            return v == "preserve";
        }
        cur = doc.parent(n);
    }
    false
}

/// The text of a `w:t` split into `(lead, text, trail)`: `text` is what Word
/// reads, `lead` and `trail` the white space around it that Word drops
/// because the element has no `xml:space="preserve"` (both empty when it has).
pub fn split_space(doc: &XmlDoc, node: NodeId) -> (String, String, String) {
    let raw = doc.own_text(node);
    if preserves_space(doc, node) {
        return (String::new(), raw, String::new());
    }
    let ws = |c: char| matches!(c, ' ' | '\t' | '\r' | '\n');
    let body = raw.trim_matches(ws);
    if body.is_empty() {
        return (raw.clone(), String::new(), String::new());
    }
    let lead = raw.len() - raw.trim_start_matches(ws).len();
    (
        raw[..lead].to_string(),
        body.to_string(),
        raw[lead + body.len()..].to_string(),
    )
}

/// The text of a `w:t` as Word reads it (see [`split_space`]).
pub fn effective_text(doc: &XmlDoc, node: NodeId) -> String {
    split_space(doc, node).1
}

// ---------------------------------------------------------------- items

/// Something in a paragraph that is not text but that an edit must respect.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mark {
    FootnoteRef,
    EndnoteRef,
    CommentRef,
    CommentStart,
    CommentEnd,
    BookmarkStart,
    BookmarkEnd,
    FieldBegin,
    FieldSeparate,
    FieldEnd,
    /// `w:instrText`: the item's text is the instruction fragment.
    FieldCode,
    /// Drawing, picture, embedded object.
    Object,
    Math,
    /// The automatic number of a note or the mark of a comment.
    NoteMark,
    Other,
}

impl Mark {
    /// Marks that a replaced span may contain: they stay where they are.
    pub fn survives_replacement(self) -> bool {
        matches!(
            self,
            Mark::CommentStart | Mark::CommentEnd | Mark::BookmarkStart | Mark::BookmarkEnd
        )
    }
    pub fn describe(self) -> &'static str {
        match self {
            Mark::FootnoteRef => "a footnote reference",
            Mark::EndnoteRef => "an endnote reference",
            Mark::CommentRef => "a comment reference",
            Mark::CommentStart | Mark::CommentEnd => "a comment range boundary",
            Mark::BookmarkStart | Mark::BookmarkEnd => "a bookmark boundary",
            Mark::FieldBegin | Mark::FieldSeparate | Mark::FieldEnd => "a field boundary",
            Mark::FieldCode => "a field instruction",
            Mark::Object => "a drawing or embedded object",
            Mark::Math => "an equation",
            Mark::NoteMark => "a note number",
            Mark::Other => "an element that is not text",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ItemKind {
    /// `w:t` or `w:delText`.
    Text,
    /// An element that reads as characters (`w:tab`, `w:br`...).
    Special,
    Mark(Mark),
}

/// Where an item sits. Two items with equal contexts can be edited as one
/// stretch of text.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Ctx {
    /// Nearest `w:ins` / `w:moveTo` around the item.
    pub ins: Option<NodeId>,
    /// Nearest `w:del` / `w:moveFrom` around the item.
    pub del: Option<NodeId>,
    /// `w:hyperlink` around the item.
    pub link: Option<NodeId>,
    /// Innermost field whose result holds the item (index into
    /// [`StoryModel::fields`]).
    pub field: Option<u32>,
    /// Inside a field's instruction: not document text.
    pub in_code: bool,
    /// Inline content control around the item.
    pub sdt: Option<NodeId>,
    /// In a table row whose insertion is pending (`w:trPr/w:ins`).
    pub row_ins: bool,
    /// In a table row whose deletion is pending (`w:trPr/w:del`).
    pub row_del: bool,
}

/// The starting context of a paragraph: the pending row insertion or
/// deletion of any table row around it. Rejecting (accepting) the row takes
/// the paragraph with it, marked runs or not.
fn para_ctx(doc: &XmlDoc, p: NodeId) -> Ctx {
    let mut ctx = Ctx::default();
    for a in doc.ancestors(p) {
        if doc.ns(a) == W && doc.local(a) == "tr" {
            if let Some(trpr) = doc.child(a, W, "trPr") {
                ctx.row_ins |= doc.child(trpr, W, "ins").is_some();
                ctx.row_del |= doc.child(trpr, W, "del").is_some();
            }
        }
    }
    ctx
}

#[derive(Debug, Clone)]
pub struct Item {
    pub kind: ItemKind,
    /// The `w:t`, `w:tab`, `w:fldChar`... element.
    pub node: NodeId,
    /// Enclosing `w:r` (none for paragraph-level marks such as bookmarks).
    pub run: Option<NodeId>,
    /// Projected text (instruction text for [`Mark::FieldCode`]).
    pub text: String,
    /// A `w:delText` (deleted even when no `w:del` wraps it).
    pub deleted_text: bool,
    pub ctx: Ctx,
}

impl Item {
    pub fn is_text(&self) -> bool {
        matches!(self.kind, ItemKind::Text | ItemKind::Special)
    }
    /// Deleted (or moved away) and still pending.
    pub fn is_deleted(&self) -> bool {
        self.ctx.del.is_some() || self.deleted_text
    }
    /// True when the item's characters are part of the paragraph in `view`.
    pub fn visible(&self, view: View) -> bool {
        if !self.is_text() || self.ctx.in_code {
            return false;
        }
        match view {
            View::Current => !self.is_deleted() && !self.ctx.row_del,
            View::Original => self.ctx.ins.is_none() && !self.ctx.row_ins,
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct Field {
    /// Instruction text, e.g. `HYPERLINK "https://..."` or ` PAGE `.
    pub instr: String,
    /// `w:fldSimple` element, for simple fields.
    pub simple: Option<NodeId>,
    /// Index of the paragraph the field starts in.
    pub para: usize,
    /// The `w:fldChar` begin element, for complex fields.
    pub begin: Option<NodeId>,
    /// Visible result text (current view).
    pub result: String,
    /// Begin, separate and end were all seen in order.
    pub complete: bool,
}

impl Field {
    /// First word of the instruction, upper-cased (`PAGE`, `REF`, `HYPERLINK`).
    pub fn kind(&self) -> String {
        self.instr
            .split_whitespace()
            .next()
            .unwrap_or("")
            .trim_start_matches('\\')
            .to_ascii_uppercase()
    }
    /// Fields whose result is the user's own text, not a computed value.
    pub fn result_is_user_text(&self) -> bool {
        matches!(
            self.kind().as_str(),
            "HYPERLINK" | "FORMTEXT" | "MACROBUTTON" | "QUOTE"
        )
    }
}

#[derive(Debug, Clone)]
pub struct ParaModel {
    pub node: NodeId,
    pub items: Vec<Item>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Span {
    /// Byte range in the projected text.
    pub start: usize,
    pub end: usize,
    /// Index into [`ParaModel::items`].
    pub item: usize,
}

/// A slice of one item: bytes `from..to` of its text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Piece {
    pub item: usize,
    pub from: usize,
    pub to: usize,
}

/// Paragraph text in one view with the map back to items.
#[derive(Debug, Clone, Default)]
pub struct Projection {
    pub text: String,
    pub spans: Vec<Span>,
}

impl Projection {
    /// The item slices covering bytes `start..end` of the text.
    pub fn pieces(&self, start: usize, end: usize) -> Vec<Piece> {
        if start >= end {
            return vec![];
        }
        self.spans
            .iter()
            .filter(|s| s.start < end && s.end > start && s.end > s.start)
            .map(|s| Piece {
                item: s.item,
                from: start.max(s.start) - s.start,
                to: end.min(s.end) - s.start,
            })
            .collect()
    }

    /// The item holding the character that starts at byte `at`.
    pub fn item_at(&self, at: usize) -> Option<Piece> {
        self.spans
            .iter()
            .find(|s| s.start <= at && at < s.end)
            .map(|s| Piece {
                item: s.item,
                from: at - s.start,
                to: at - s.start,
            })
    }
}

impl ParaModel {
    pub fn project(&self, view: View) -> Projection {
        let mut p = Projection::default();
        for (i, it) in self.items.iter().enumerate() {
            if it.visible(view) && !it.text.is_empty() {
                let start = p.text.len();
                p.text.push_str(&it.text);
                p.spans.push(Span {
                    start,
                    end: p.text.len(),
                    item: i,
                });
            }
        }
        p
    }

    pub fn text(&self, view: View) -> String {
        self.project(view).text
    }

    /// True when the paragraph has no text in `view` although it has text in
    /// the other one (all of it is a pending deletion, or a pending insertion).
    pub fn only_in_other_view(&self, view: View) -> bool {
        let other = match view {
            View::Current => View::Original,
            View::Original => View::Current,
        };
        self.text(view).is_empty() && !self.text(other).is_empty()
    }
}

/// All paragraphs of one story with their items, and the story's fields.
#[derive(Debug, Clone, Default)]
pub struct StoryModel {
    pub paras: Vec<ParaModel>,
    pub fields: Vec<Field>,
    /// Field boundaries that did not pair up (verify reports them).
    pub field_errors: Vec<String>,
    /// Paragraph node -> index in `paras`.
    index: HashMap<NodeId, usize>,
    /// Per paragraph: the complex fields open where it starts.
    open_at: Vec<Vec<(u32, bool)>>,
}

struct Walk<'a> {
    doc: &'a XmlDoc,
    fields: Vec<Field>,
    /// Open complex fields: (index, in_result).
    stack: Vec<(u32, bool)>,
    errors: Vec<String>,
    para: usize,
    /// False when one paragraph is walked again: field results were
    /// collected the first time.
    collect: bool,
}

impl Walk<'_> {
    fn field_ctx(&self, mut ctx: Ctx) -> Ctx {
        ctx.in_code = ctx.in_code || self.stack.iter().any(|f| !f.1);
        if let Some(top) = self.stack.last() {
            if top.1 {
                ctx.field = Some(top.0);
            }
        }
        ctx
    }

    fn push(
        &mut self,
        items: &mut Vec<Item>,
        kind: ItemKind,
        node: NodeId,
        run: Option<NodeId>,
        text: String,
        ctx: Ctx,
    ) {
        let ctx = self.field_ctx(ctx);
        if self.collect
            && matches!(kind, ItemKind::Text | ItemKind::Special)
            && !ctx.in_code
            && ctx.del.is_none()
        {
            for f in &self.stack {
                if f.1 {
                    self.fields[f.0 as usize].result.push_str(&text);
                }
            }
        }
        items.push(Item {
            kind,
            node,
            run,
            text,
            deleted_text: false,
            ctx,
        });
    }

    fn run(&mut self, run: NodeId, ctx: Ctx, items: &mut Vec<Item>) {
        let doc = self.doc;
        for c in doc.elements(run) {
            if doc.ns(c) == MC && doc.local(c) == "AlternateContent" {
                self.push(
                    items,
                    ItemKind::Mark(Mark::Object),
                    c,
                    Some(run),
                    String::new(),
                    ctx,
                );
                continue;
            }
            if doc.ns(c) != W {
                self.push(
                    items,
                    ItemKind::Mark(Mark::Other),
                    c,
                    Some(run),
                    String::new(),
                    ctx,
                );
                continue;
            }
            let special = |s: &str| (ItemKind::Special, s.to_string());
            let mark = |m: Mark| (ItemKind::Mark(m), String::new());
            let (kind, text) = match doc.local(c) {
                "rPr" | "lastRenderedPageBreak" => continue,
                "t" | "delText" => (ItemKind::Text, effective_text(doc, c)),
                "instrText" | "delInstrText" => {
                    let t = doc.own_text(c);
                    if let Some(top) = self.stack.last().filter(|f| !f.1) {
                        self.fields[top.0 as usize].instr.push_str(&t);
                    } else {
                        self.errors.push(format!(
                            "p{}: field instruction outside a field's instruction region",
                            self.para + 1
                        ));
                    }
                    (ItemKind::Mark(Mark::FieldCode), t)
                }
                "tab" | "ptab" => special("\t"),
                "br" | "cr" => special("\n"),
                "noBreakHyphen" => special("\u{2011}"),
                "softHyphen" => special("\u{ad}"),
                "sym" => special("\u{fffc}"),
                "fldChar" => {
                    let ty = doc.attr(c, W, "fldCharType").unwrap_or_default();
                    match ty.as_str() {
                        "begin" => {
                            self.push(
                                items,
                                ItemKind::Mark(Mark::FieldBegin),
                                c,
                                Some(run),
                                String::new(),
                                ctx,
                            );
                            self.fields.push(Field {
                                para: self.para,
                                begin: Some(c),
                                ..Field::default()
                            });
                            self.stack.push((self.fields.len() as u32 - 1, false));
                            continue;
                        }
                        "separate" => {
                            match self.stack.last_mut() {
                                Some(top) if !top.1 => top.1 = true,
                                _ => self.errors.push(format!(
                                    "p{}: field separator without an open field",
                                    self.para + 1
                                )),
                            }
                            mark(Mark::FieldSeparate)
                        }
                        _ => {
                            match self.stack.pop() {
                                Some(top) => self.fields[top.0 as usize].complete = true,
                                None => self.errors.push(format!(
                                    "p{}: field end without a field begin",
                                    self.para + 1
                                )),
                            }
                            self.push(
                                items,
                                ItemKind::Mark(Mark::FieldEnd),
                                c,
                                Some(run),
                                String::new(),
                                ctx,
                            );
                            continue;
                        }
                    }
                }
                "footnoteReference" => mark(Mark::FootnoteRef),
                "endnoteReference" => mark(Mark::EndnoteRef),
                "commentReference" => mark(Mark::CommentRef),
                "footnoteRef"
                | "endnoteRef"
                | "annotationRef"
                | "separator"
                | "continuationSeparator" => mark(Mark::NoteMark),
                "drawing" | "pict" | "object" => mark(Mark::Object),
                _ => mark(Mark::Other),
            };
            let deleted_text = doc.local(c) == "delText";
            self.push(items, kind, c, Some(run), text, ctx);
            if deleted_text {
                items.last_mut().expect("just pushed").deleted_text = true;
            }
        }
    }

    fn inline(&mut self, container: NodeId, ctx: Ctx, items: &mut Vec<Item>) {
        let doc = self.doc;
        for c in doc.elements(container) {
            let ns = doc.ns(c);
            if ns == MC && doc.local(c) == "AlternateContent" {
                if let Some(choice) = doc.child(c, MC, "Choice") {
                    self.inline(choice, ctx, items);
                }
                continue;
            }
            if ns == M && matches!(doc.local(c), "oMath" | "oMathPara") {
                self.push(
                    items,
                    ItemKind::Mark(Mark::Math),
                    c,
                    None,
                    String::new(),
                    ctx,
                );
                continue;
            }
            if ns != W || is_fallback(doc, c) {
                continue;
            }
            let mut inner = ctx;
            match doc.local(c) {
                "r" => self.run(c, ctx, items),
                "hyperlink" => {
                    inner.link = Some(c);
                    self.inline(c, inner, items);
                }
                "ins" | "moveTo" => {
                    inner.ins = Some(c);
                    self.inline(c, inner, items);
                }
                "del" | "moveFrom" => {
                    inner.del = Some(c);
                    self.inline(c, inner, items);
                }
                "smartTag" | "customXml" | "dir" | "bdo" => self.inline(c, ctx, items),
                "sdt" => {
                    inner.sdt = Some(c);
                    if let Some(content) = doc.child(c, W, "sdtContent") {
                        self.inline(content, inner, items);
                    }
                }
                "fldSimple" => {
                    self.fields.push(Field {
                        instr: doc.attr(c, W, "instr").unwrap_or_default(),
                        simple: Some(c),
                        para: self.para,
                        complete: true,
                        ..Field::default()
                    });
                    self.stack.push((self.fields.len() as u32 - 1, true));
                    self.inline(c, ctx, items);
                    self.stack.pop();
                }
                "bookmarkStart" => self.push(
                    items,
                    ItemKind::Mark(Mark::BookmarkStart),
                    c,
                    None,
                    String::new(),
                    ctx,
                ),
                "bookmarkEnd" => self.push(
                    items,
                    ItemKind::Mark(Mark::BookmarkEnd),
                    c,
                    None,
                    String::new(),
                    ctx,
                ),
                "commentRangeStart" => self.push(
                    items,
                    ItemKind::Mark(Mark::CommentStart),
                    c,
                    None,
                    String::new(),
                    ctx,
                ),
                "commentRangeEnd" => self.push(
                    items,
                    ItemKind::Mark(Mark::CommentEnd),
                    c,
                    None,
                    String::new(),
                    ctx,
                ),
                _ => {}
            }
        }
    }
}

impl StoryModel {
    pub fn build(doc: &XmlDoc, root: NodeId) -> StoryModel {
        let mut w = Walk {
            doc,
            fields: vec![],
            stack: vec![],
            errors: vec![],
            para: 0,
            collect: true,
        };
        let mut paras = vec![];
        let mut index = HashMap::new();
        let mut open_at = vec![];
        for (i, p) in story_paragraphs(doc, root).into_iter().enumerate() {
            w.para = i;
            open_at.push(w.stack.clone());
            index.insert(p, i);
            let mut items = vec![];
            w.inline(p, para_ctx(doc, p), &mut items);
            paras.push(ParaModel { node: p, items });
        }
        for open in &w.stack {
            let f = &w.fields[open.0 as usize];
            w.errors.push(format!(
                "p{}: field {} is never closed",
                f.para + 1,
                f.kind()
            ));
        }
        StoryModel {
            paras,
            fields: w.fields,
            field_errors: w.errors,
            index,
            open_at,
        }
    }

    /// The complex fields (indices into [`StoryModel::fields`]) open where
    /// paragraph `para` starts; none past the last paragraph.
    pub fn open_fields_at(&self, para: usize) -> Vec<u32> {
        self.open_at
            .get(para)
            .map(|v| v.iter().map(|f| f.0).collect())
            .unwrap_or_default()
    }

    /// Index of a paragraph node.
    pub fn index_of(&self, p: NodeId) -> Option<usize> {
        self.index.get(&p).copied()
    }

    /// Walk one paragraph again after an edit inside it (its runs were split
    /// or its text changed). The other paragraphs' items stay valid: an edit
    /// of one paragraph does not touch the nodes of another.
    pub fn rebuild_para(&mut self, doc: &XmlDoc, para: usize) {
        let mut w = Walk {
            doc,
            fields: std::mem::take(&mut self.fields),
            stack: self.open_at[para].clone(),
            errors: vec![],
            para,
            collect: false,
        };
        let mut items = vec![];
        let node = self.paras[para].node;
        w.inline(node, para_ctx(doc, node), &mut items);
        self.paras[para].items = items;
        self.fields = w.fields;
    }
}
