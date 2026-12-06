//! Reading content: stories, paragraph ranges, sections, tables, cells.
//!
//! A paragraph is `{"id": "p6", "text": "..."}` plus, only when they say
//! something: `style` (not the default style), `list` (`numId/level`),
//! `cell` (`t1/r2/c1`), `mark` (the paragraph mark is a pending insertion or
//! deletion) and `rich`.
//!
//! `text` is the paragraph's text in the view read, exactly as an anchor
//! must spell it. `rich` is the same paragraph with markers, present only
//! when there is something to mark:
//!
//! | marker                 | meaning                                         |
//! |------------------------|-------------------------------------------------|
//! | `**x**` `*x*` `__x__` `~~x~~` | bold, italic, underline, strike-through  |
//! | `[+x+]{Author}`        | pending insertion (or move destination)         |
//! | `[-x-]{Author}`        | pending deletion (or move source); not in `text` |
//! | `[x](url)` `[x](#bookmark)` | hyperlink                                  |
//! | `[^fn3]` `[^en2]`      | footnote / endnote reference                    |
//! | `[c5:` ... `:c5]`      | text a comment is anchored to                   |
//! | `{PAGE: 3}`            | field with its stored result                    |
//! | `[image]` `[math]`     | drawing or object, equation                     |

use super::{page, ReadCtx};
use crate::anchor::{clip, Address, Loaded, Place, Resolved};
use crate::model::{
    cells, grid_width, para_mark_revision, para_numbering, para_style, rows, table_grid, tables,
    Item, ItemKind, Mark, Styles, View,
};
use crate::names::{R, W};
use crate::normalize::same_folded;
use crate::track::author_of;
use crate::{refuse, DocxEngine};
use lumeo_core::xmltree::{NodeId, XmlDoc};
use lumeo_core::{FixOption, RefusalKind, Result};
use serde_json::{json, Map, Value};
use std::collections::BTreeMap;

fn on(doc: &XmlDoc, rpr: NodeId, local: &str) -> bool {
    doc.child(rpr, W, local).is_some_and(|n| {
        !matches!(
            doc.attr(n, W, "val").as_deref(),
            Some("0" | "false" | "off" | "none")
        )
    })
}

/// Direct character formatting of a run as marker flags: b, i, u, strike.
fn run_flags(doc: &XmlDoc, run: Option<NodeId>) -> u8 {
    let Some(rpr) = run.and_then(|r| doc.child(r, W, "rPr")) else {
        return 0;
    };
    u8::from(on(doc, rpr, "b"))
        | u8::from(on(doc, rpr, "i")) << 1
        | u8::from(on(doc, rpr, "u")) << 2
        | u8::from(on(doc, rpr, "strike") || on(doc, rpr, "dstrike")) << 3
}

fn wrap_flags(text: &str, flags: u8) -> String {
    let mut s = text.to_string();
    for (bit, mark) in [(8u8, "~~"), (4, "__"), (2, "*"), (1, "**")] {
        if flags & bit != 0 {
            s = format!("{mark}{s}{mark}");
        }
    }
    s
}

struct Renderer<'a> {
    l: &'a Loaded,
    rels: &'a [lumeo_core::rels::Relationship],
}

impl Renderer<'_> {
    fn link_target(&self, link: NodeId) -> String {
        let doc = &*self.l.doc;
        if let Some(rid) = doc.attr(link, R, "id") {
            if let Some(r) = self.rels.iter().find(|r| r.id == rid) {
                return r.target.clone();
            }
        }
        doc.attr(link, W, "anchor")
            .map(|a| format!("#{a}"))
            .unwrap_or_default()
    }

    /// The paragraph with markers. It is the same in every view: pending
    /// insertions and deletions are both shown, each marked.
    fn rich(&self, items: &[Item]) -> String {
        let doc = &*self.l.doc;
        let mut out = String::new();
        // a group is a stretch of text with one look: (flags, revision, deleted?)
        type Key = (u8, Option<NodeId>, bool);
        let mut group: Option<(Key, String)> = None;
        let flush = |group: &mut Option<(Key, String)>, out: &mut String| {
            let Some(((flags, rev, deleted), text)) = group.take() else {
                return;
            };
            let s = wrap_flags(&text, flags);
            match (rev, deleted) {
                (Some(r), true) => out.push_str(&format!("[-{s}-]{{{}}}", author_of(doc, r))),
                (Some(r), false) => out.push_str(&format!("[+{s}+]{{{}}}", author_of(doc, r))),
                (None, true) => out.push_str(&format!("[-{s}-]")),
                (None, false) => out.push_str(&s),
            }
        };
        // links and fields wrap whole stretches of groups
        let mut link: Option<NodeId> = None;
        let mut field: Option<u32> = None;
        let mut brace = false;
        for it in items {
            match it.kind {
                ItemKind::Text | ItemKind::Special => {
                    if it.ctx.in_code || it.text.is_empty() {
                        continue;
                    }
                    if it.ctx.field != field {
                        flush(&mut group, &mut out);
                        if std::mem::take(&mut brace) {
                            out.push('}');
                        }
                    }
                    if it.ctx.link != link {
                        flush(&mut group, &mut out);
                        if let Some(k) = link {
                            out.push_str(&format!("]({})", self.link_target(k)));
                        }
                        if it.ctx.link.is_some() {
                            out.push('[');
                        }
                        link = it.ctx.link;
                    }
                    if it.ctx.field != field {
                        field = it.ctx.field;
                        if let Some(f) = field {
                            let f = &self.l.model.fields[f as usize];
                            if f.kind() != "HYPERLINK" {
                                out.push_str(&format!("{{{}: ", f.kind()));
                                brace = true;
                            }
                        }
                    }
                    let deleted = it.is_deleted();
                    let rev = if deleted { it.ctx.del } else { it.ctx.ins };
                    let key: Key = (run_flags(doc, it.run), rev, deleted);
                    if group.as_ref().is_some_and(|g| g.0 != key) {
                        flush(&mut group, &mut out);
                    }
                    match &mut group {
                        Some(g) => g.1.push_str(&it.text),
                        None => group = Some((key, it.text.clone())),
                    }
                }
                ItemKind::Mark(m) => {
                    let id = || doc.attr(it.node, W, "id").unwrap_or_default();
                    let s = match m {
                        Mark::FootnoteRef => format!("[^fn{}]", id()),
                        Mark::EndnoteRef => format!("[^en{}]", id()),
                        Mark::CommentStart => format!("[c{}:", id()),
                        Mark::CommentEnd => format!(":c{}]", id()),
                        Mark::Object => "[image]".to_string(),
                        Mark::Math => "[math]".to_string(),
                        Mark::FieldEnd => {
                            flush(&mut group, &mut out);
                            if std::mem::take(&mut brace) {
                                out.push('}');
                            }
                            field = None;
                            continue;
                        }
                        _ => continue,
                    };
                    if it.is_deleted() {
                        continue;
                    }
                    flush(&mut group, &mut out);
                    out.push_str(&s);
                }
            }
        }
        flush(&mut group, &mut out);
        if brace {
            out.push('}');
        }
        if let Some(k) = link {
            out.push_str(&format!("]({})", self.link_target(k)));
        }
        out
    }
}

/// `t1/r2/c1` for every paragraph that sits in a table cell.
fn cell_addresses(l: &Loaded) -> BTreeMap<NodeId, String> {
    fn walk(l: &Loaded, container: NodeId, prefix: &str, out: &mut BTreeMap<NodeId, String>) {
        let doc = &*l.doc;
        for (ti, t) in tables(doc, container).into_iter().enumerate() {
            for (ri, r) in rows(doc, t).into_iter().enumerate() {
                for (ci, c) in cells(doc, r).into_iter().enumerate() {
                    let at = format!("{prefix}t{}/r{}/c{}", ti + 1, ri + 1, ci + 1);
                    for b in crate::model::blocks(doc, c) {
                        if let crate::model::Block::Para(p) = b {
                            out.insert(p, at.clone());
                        }
                    }
                    walk(l, c, &format!("{at}/"), out);
                }
            }
        }
    }
    let mut out = BTreeMap::new();
    walk(l, l.story.root, "", &mut out);
    out
}

/// Paragraphs `indices` of a loaded story as JSON entries.
pub(crate) fn render_paragraphs(
    engine: &DocxEngine,
    l: &Loaded,
    styles: &Styles,
    indices: &[usize],
    view: View,
) -> Vec<Value> {
    let doc = &*l.doc;
    let rels = lumeo_core::rels::relationships(&engine.pkg, &l.story.part).unwrap_or_default();
    let r = Renderer { l, rels: &rels };
    let cell_at = cell_addresses(l);
    let list_items = super::structure::lists::Numbering::load(engine)
        .map(|n| {
            super::structure::lists::story_items(&n, doc, l.model.paras.iter().map(|p| p.node))
        })
        .unwrap_or_default();
    indices
        .iter()
        .map(|&i| {
            let pm = &l.model.paras[i];
            let text = pm.text(view);
            let mut m = Map::new();
            m.insert("id".into(), json!(format!("p{}", i + 1)));
            m.insert("text".into(), json!(text));
            if let Some(id) = para_style(doc, pm.node) {
                if !styles.by_id.get(&id).is_some_and(|s| s.is_default) {
                    m.insert("style".into(), json!(styles.name_of(&id)));
                }
            }
            if let Some((num, lvl)) = para_numbering(doc, pm.node) {
                m.insert("list".into(), json!(format!("{num}/{lvl}")));
            }
            // list membership through the paragraph style, and the label Word shows
            if let Some(item) = list_items.get(&pm.node) {
                m.insert(
                    "list".into(),
                    json!(format!("{}/{}", item.list.num_id, item.list.level)),
                );
                if let Some(label) = &item.label {
                    m.insert("label".into(), json!(label));
                }
            }
            if let Some(c) = cell_at.get(&pm.node) {
                m.insert("cell".into(), json!(c));
            }
            if let Some((kind, node)) = para_mark_revision(doc, pm.node) {
                let what = match kind {
                    "ins" | "moveTo" => "inserted",
                    _ => "deleted",
                };
                m.insert(
                    "mark".into(),
                    json!(format!("{what} by {}", author_of(doc, node))),
                );
            }
            let rich = r.rich(&pm.items);
            let flags: Vec<u8> = pm
                .items
                .iter()
                .filter(|it| it.visible(view) && it.kind == ItemKind::Text)
                .map(|it| run_flags(doc, it.run))
                .collect();
            // one format for the whole paragraph is named once, not marked
            let simple = flags
                .first()
                .filter(|_| flags.windows(2).all(|w| w[0] == w[1]))
                .map(|&f| (f, wrap_flags(&text, f)));
            match simple {
                Some((f, wrapped)) if wrapped == rich => {
                    let names: Vec<&str> = [
                        (1u8, "bold"),
                        (2, "italic"),
                        (4, "underline"),
                        (8, "strike"),
                    ]
                    .iter()
                    .filter(|(b, _)| f & b != 0)
                    .map(|(_, n)| *n)
                    .collect();
                    if !names.is_empty() {
                        m.insert("format".into(), json!(names.join(" ")));
                    }
                }
                _ if rich != text => {
                    m.insert("rich".into(), json!(rich));
                }
                _ => {}
            }
            Value::Object(m)
        })
        .collect()
}

fn head(l: &Loaded, view: View) -> Value {
    let mut v = json!({"story": l.story.name});
    if view == View::Original {
        v["view"] = json!("original");
    }
    if let Some(h) = &l.story.host {
        v["in"] = json!(h);
    }
    v
}

fn table_value(
    l: &Loaded,
    tbl: NodeId,
    name: &str,
    offset: usize,
    limit: usize,
    view: View,
) -> Value {
    let doc = &*l.doc;
    let grid = table_grid(doc, tbl);
    let width = grid_width(doc, tbl, &grid);
    let range = |c: NodeId| -> Option<String> {
        let ps: Vec<usize> = l.paras_of(&Resolved::Cell(c));
        match (ps.first(), ps.last()) {
            (Some(a), Some(b)) if a == b => Some(format!("p{}", a + 1)),
            (Some(a), Some(b)) => Some(format!("p{}-p{}", a + 1, b + 1)),
            _ => None,
        }
    };
    let entries: Vec<Value> = grid
        .iter()
        .enumerate()
        .map(|(ri, row)| {
            let cells: Vec<Value> = row
                .cells
                .iter()
                .enumerate()
                .map(|(ci, c)| {
                    let text: Vec<String> = l
                        .paras_of(&Resolved::Cell(c.node))
                        .into_iter()
                        .map(|p| l.model.paras[p].text(view))
                        .collect();
                    let mut m = Map::new();
                    m.insert("c".into(), json!(ci + 1));
                    m.insert("col".into(), json!(c.col + 1));
                    if c.span > 1 {
                        m.insert("span".into(), json!(c.span));
                    }
                    if let Some(start) = c.vmerge {
                        m.insert(
                            "vmerge".into(),
                            json!(if start { "start" } else { "continues" }),
                        );
                    }
                    m.insert("text".into(), json!(clip(&text.join("\n"), 200)));
                    if let Some(r) = range(c.node) {
                        m.insert("paragraphs".into(), json!(r));
                    }
                    if !tables(doc, c.node).is_empty() {
                        m.insert("nested_tables".into(), json!(tables(doc, c.node).len()));
                    }
                    Value::Object(m)
                })
                .collect();
            let mut m = Map::new();
            m.insert("r".into(), json!(ri + 1));
            if row.grid_before > 0 {
                m.insert("grid_before".into(), json!(row.grid_before));
            }
            if row.grid_after > 0 {
                m.insert("grid_after".into(), json!(row.grid_after));
            }
            m.insert("cells".into(), Value::Array(cells));
            Value::Object(m)
        })
        .collect();
    let mut h = head(l, view);
    h["table"] = json!(name);
    h["grid_columns"] = json!(width);
    h["note"] = json!("c counts the cells stored in a row; col is the first grid column a cell covers (span: how many). A vmerge 'continues' cell is covered by the cell above it. The table ops (set_cell, merge_cells, ...) take r as \"row\" and a grid column as \"col\"");
    let mut v = page("rows", entries, offset, limit, h);
    if let Some(o) = v.as_object_mut() {
        if let Some(t) = o.remove("total") {
            o.insert("row_count".into(), t);
        }
    }
    v
}

pub(crate) fn read_address(
    engine: &DocxEngine,
    addr: &Address,
    spelled: &str,
    view: View,
    offset: usize,
    limit: usize,
) -> Result<Value> {
    let styles = engine.styles()?;
    let story = engine.story(addr.story.as_deref().unwrap_or("body"))?;
    let l = engine.load_story(&story, &styles)?;
    let (indices, extra): (Vec<usize>, Option<Value>) = match &addr.place {
        None => ((0..l.model.paras.len()).collect(), None),
        Some(place) => match l.resolve(place, spelled)? {
            Resolved::Table(t) => {
                let name = spelled
                    .rsplit_once('/')
                    .filter(|_| addr.story.is_some() && !spelled.contains("/r"))
                    .map_or(spelled, |x| x.1);
                return Ok(table_value(&l, t, name, offset, limit, view));
            }
            r @ Resolved::Paras(_) => (l.paras_of(&r), None),
            r @ (Resolved::Row(..) | Resolved::Cell(_)) => {
                let Place::Table(steps) = place else {
                    unreachable!("rows and cells come from table places")
                };
                let what = if matches!(r, Resolved::Cell(_)) {
                    "cell"
                } else {
                    "row"
                };
                let at: Vec<String> = steps.iter().map(|(c, n)| format!("{c}{n}")).collect();
                (l.paras_of(&r), Some(json!({what: at.join("/")})))
            }
        },
    };
    let entries = render_paragraphs(engine, &l, &styles, &indices, view);
    let mut h = head(&l, view);
    if let Some(Value::Object(e)) = extra {
        for (k, v) in e {
            h[k] = v;
        }
    }
    let mut v = page("paragraphs", entries, offset, limit, h);
    if addr.place.is_none() {
        let n = tables(&l.doc, l.story.root).len();
        if n > 0 {
            v["tables"] = json!(n);
        }
    }
    Ok(v)
}

pub(crate) fn read_section(
    engine: &DocxEngine,
    heading: &str,
    view: View,
    offset: usize,
    limit: usize,
) -> Result<Value> {
    let styles = engine.styles()?;
    let l = engine.load_story(&engine.story("body")?, &styles)?;
    let by_id = crate::anchor::parse_address(heading).and_then(|a| match a.place {
        Some(Place::Paras(n, m)) if n == m && a.story.is_none() => Some(n - 1),
        _ => None,
    });
    let found: Vec<&crate::anchor::Heading> = l
        .headings
        .iter()
        .filter(|h| match by_id {
            Some(p) => h.para == p,
            None => same_folded(&h.text, heading),
        })
        .collect();
    let h = match found.as_slice() {
        [h] => *h,
        [] => {
            let names: Vec<String> = l
                .headings
                .iter()
                .take(40)
                .map(|h| format!("p{} {}", h.para + 1, clip(&h.text, 50)))
                .collect();
            return Err(refuse(
                RefusalKind::TargetNotFound,
                format!(
                    "no heading reads '{heading}'. Headings: {}",
                    names.join(" | ")
                ),
            )
            .at(format!("section:{heading}"))
            .with_option(FixOption::call(
                "See the outline",
                json!({"tool": "outline"}),
            )));
        }
        many => {
            let mut r = refuse(
                RefusalKind::AmbiguousTarget,
                format!(
                    "{} headings read '{heading}'; name one by its paragraph id",
                    many.len()
                ),
            )
            .at(format!("section:{heading}"));
            for h in many.iter().take(10) {
                r = r.with_option(FixOption::call(
                    format!("The section that starts at p{}", h.para + 1),
                    json!({"tool": "read", "target": format!("section:p{}", h.para + 1)}),
                ));
            }
            return Err(r);
        }
    };
    let range = l.section(h);
    let indices: Vec<usize> = range.clone().collect();
    let entries = render_paragraphs(engine, &l, &styles, &indices, view);
    let mut hd = head(&l, view);
    hd["section"] = json!(h.text);
    hd["range"] = json!(format!("p{}-p{}", range.start + 1, range.end));
    Ok(page("paragraphs", entries, offset, limit, hd))
}

pub(crate) fn explain_address(engine: &DocxEngine, addr: &Address, spelled: &str) -> Result<Value> {
    let styles = engine.styles()?;
    let story = engine.story(addr.story.as_deref().unwrap_or("body"))?;
    let l = engine.load_story(&story, &styles)?;
    let doc = &*l.doc;
    let mut v = json!({"target": spelled, "story": l.story.name, "part": l.story.part});
    let Some(place) = &addr.place else {
        v["paragraphs"] = json!(l.model.paras.len());
        v["tables"] = json!(tables(doc, l.story.root).len());
        return Ok(v);
    };
    let resolved = l.resolve(place, spelled)?;
    let paras = l.paras_of(&resolved);
    let node = match &resolved {
        Resolved::Paras(p) if p.len() == 1 => {
            let i = p[0];
            let pm = &l.model.paras[i];
            if let Some(h) = l.heading_of(i) {
                v["section"] = json!(h.text);
            }
            if let Some(id) = para_style(doc, pm.node) {
                v["style"] = json!({"id": id, "name": styles.name_of(&id)});
            }
            v["heading_level"] = json!(crate::model::heading_level(doc, &styles, pm.node));
            v["runs"] = json!(pm
                .items
                .iter()
                .filter_map(|it| it.run)
                .collect::<std::collections::BTreeSet<_>>()
                .len());
            Some(pm.node)
        }
        Resolved::Paras(_) => None,
        Resolved::Table(t) => {
            let grid = table_grid(doc, *t);
            v["rows"] = json!(grid.len());
            v["grid_columns"] = json!(grid_width(doc, *t, &grid));
            None
        }
        Resolved::Row(..) | Resolved::Cell(_) => None,
    };
    v["paragraphs"] = json!(match (paras.first(), paras.last()) {
        (Some(a), Some(b)) if a != b => format!("p{}-p{}", a + 1, b + 1),
        (Some(a), _) => format!("p{}", a + 1),
        _ => String::new(),
    });
    v["entries"] = Value::Array(render_paragraphs(
        engine,
        &l,
        &styles,
        &paras[..paras.len().min(5)],
        View::Current,
    ));
    if let Some(n) = node {
        v["xml"] = json!(clip(&doc.outer_xml(n), 3000));
    }
    Ok(v)
}

/// Body headings for the outline.
pub(crate) fn headings(ctx: &ReadCtx) -> Vec<Value> {
    ctx.stories
        .iter()
        .flat_map(|l| {
            l.headings.iter().map(|h| {
                json!({"id": format!("p{}", h.para + 1), "level": h.level, "text": clip(&h.text, 80)})
            })
        })
        .collect()
}
