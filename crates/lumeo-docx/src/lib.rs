//! lumeo-docx: the Word engine of Lumeo Office.
//!
//! Parts are edited as lossless trees ([`lumeo_core::xmltree`]): a part that
//! no op touches is never rewritten, and inside a part that is edited every
//! element, attribute, prefix and namespace declaration the op did not mean
//! to change is written back exactly as it was read.
//!
//! Layout (one module per feature area; see `ops/mod.rs`, `read/mod.rs`,
//! `outline.rs` and `verify.rs` for the tables new features register in):
//! - [`names`]     namespace classes
//! - [`story`]     stories: body, headers, footers, notes, comments, text boxes
//! - [`model`]     paragraphs, tables and the text projection with its run map
//! - [`normalize`] folded text matching
//! - [`anchor`]    addresses (`header1/p2`, `t2/r1/c3`) and text anchors
//! - [`blank`]     the parts of a new, empty document
//! - [`edit`]      run splitting and the range replacement every text op uses
//! - [`track`]     revision ids, authors, `w:ins` / `w:del` wrappers
//! - [`protection`] `w:documentProtection` and the guard ops go through
//! - `ops/`        the op table and one file per feature area
//! - `read/`       read targets, one file per feature area

pub mod anchor;
pub mod blank;
pub mod edit;
pub mod model;
pub mod names;
pub mod normalize;
pub mod protection;
pub mod story;
pub mod track;

mod find;
mod ops;
mod outline;
mod read;
mod verify;

pub use ops::{op_fields, op_schema, EditKind, OpCtx, OpSpec};

use lumeo_core::xmltree::XmlDoc;
use lumeo_core::{Check, FormatEngine, Package, Receipt, Refusal, RefusalKind, Result};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex, OnceLock};

/// Word engine. Cheap to clone: the package shares its original bytes and
/// parsed parts are behind `Arc`s that are copied only when edited.
pub struct DocxEngine {
    pub(crate) pkg: Package,
    /// Parsed parts, filled on first use.
    docs: Mutex<BTreeMap<String, Arc<XmlDoc>>>,
    /// Parts whose tree changed since the last [`DocxEngine::flush`].
    dirty: BTreeSet<String>,
    /// The main document part (normally `word/document.xml`).
    main: String,
    /// Next free revision id (see [`track`]); found on first use.
    pub(crate) next_revision_id: Option<u64>,
    /// Problems the document already had when it was opened; verify reports
    /// those as warnings instead of failing the edit for them.
    pub(crate) baseline: Arc<OnceLock<verify::Baseline>>,
}

impl Clone for DocxEngine {
    fn clone(&self) -> Self {
        DocxEngine {
            pkg: self.pkg.clone(),
            docs: Mutex::new(self.docs.lock().unwrap_or_else(|e| e.into_inner()).clone()),
            dirty: self.dirty.clone(),
            main: self.main.clone(),
            next_revision_id: self.next_revision_id,
            baseline: self.baseline.clone(),
        }
    }
}

impl std::fmt::Debug for DocxEngine {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DocxEngine")
            .field("main", &self.main)
            .finish()
    }
}

pub(crate) fn refuse(kind: RefusalKind, why: impl Into<String>) -> Refusal {
    Refusal::new(kind, why)
}

pub(crate) fn invalid(why: impl Into<String>) -> Refusal {
    Refusal::new(RefusalKind::InvalidOp, why)
}

pub(crate) fn unsupported(why: impl Into<String>) -> Refusal {
    Refusal::new(RefusalKind::UnsupportedStructure, why)
}

impl DocxEngine {
    pub fn from_package(pkg: Package) -> Result<DocxEngine> {
        let main = lumeo_core::rels::relationships(&pkg, "")?
            .into_iter()
            .find(|r| r.short_type() == "officeDocument")
            .and_then(|r| r.target_part)
            .ok_or_else(|| {
                refuse(
                    RefusalKind::MissingPart,
                    "the package has no main document relationship",
                )
                .at("_rels/.rels")
            })?;
        let engine = DocxEngine {
            pkg,
            docs: Mutex::new(BTreeMap::new()),
            dirty: BTreeSet::new(),
            main,
            next_revision_id: None,
            baseline: Arc::new(OnceLock::new()),
        };
        let doc = engine.doc(&engine.main)?;
        let root = doc.root();
        if !doc.is(root, names::W, "document") || doc.child(root, names::W, "body").is_none() {
            return Err(unsupported(format!(
                "{} is not a Word document (its root is <{}>, not a w:document with a w:body)",
                engine.main,
                doc.el(root).name
            ))
            .at(engine.main.clone()));
        }
        Ok(engine)
    }

    /// Name of the main document part.
    pub fn main_part(&self) -> &str {
        &self.main
    }

    /// The parsed tree of a part (parsed once, then shared).
    pub fn doc(&self, part: &str) -> Result<Arc<XmlDoc>> {
        let canon = self
            .pkg
            .resolve(part)
            .ok_or_else(|| {
                refuse(RefusalKind::MissingPart, "no such part in the package").at(part)
            })?
            .to_string();
        let mut docs = self.docs.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(d) = docs.get(&canon) {
            return Ok(d.clone());
        }
        let text = self.pkg.part_str(&canon)?;
        let parsed = XmlDoc::parse(&text, names::classify).map_err(|e| {
            refuse(RefusalKind::InvalidXml, format!("could not parse XML: {e}")).at(canon.clone())
        })?;
        let arc = Arc::new(parsed);
        docs.insert(canon, arc.clone());
        Ok(arc)
    }

    /// The tree of a part for editing. The part is written back to the
    /// package by [`DocxEngine::flush`] (the op dispatcher calls it after
    /// every op), and only if its text really changed.
    pub fn doc_mut(&mut self, part: &str) -> Result<&mut XmlDoc> {
        let arc = self.doc(part)?;
        let canon = self
            .pkg
            .resolve(part)
            .expect("doc() resolved it")
            .to_string();
        drop(arc);
        self.dirty.insert(canon.clone());
        let docs = self.docs.get_mut().unwrap_or_else(|e| e.into_inner());
        Ok(Arc::make_mut(
            docs.get_mut(&canon).expect("doc() cached it"),
        ))
    }

    /// Serialize edited trees into the package. Parts whose text did not
    /// change are left alone, so they stay byte-identical in the saved file.
    pub fn flush(&mut self) -> Result<()> {
        for name in std::mem::take(&mut self.dirty) {
            let docs = self.docs.get_mut().unwrap_or_else(|e| e.into_inner());
            let Some(doc) = docs.get(&name) else { continue };
            let text = doc.serialize();
            if self.pkg.part(&name)?.as_slice() != text.as_bytes() {
                self.pkg.set_part(&name, text.into_bytes())?;
            }
        }
        Ok(())
    }

    /// Forget the parsed tree of a part (after writing its bytes directly).
    pub fn invalidate(&mut self, part: &str) {
        let docs = self.docs.get_mut().unwrap_or_else(|e| e.into_inner());
        docs.retain(|k, _| !k.eq_ignore_ascii_case(part));
        self.dirty.retain(|k| !k.eq_ignore_ascii_case(part));
    }

    /// Part a relationship of `source` with this short type points at
    /// (`settings`, `styles`, `numbering`, `comments`, `footnotes`...).
    pub fn related_part(&self, source: &str, short_type: &str) -> Option<String> {
        lumeo_core::rels::relationships(&self.pkg, source)
            .ok()?
            .into_iter()
            .find(|r| r.short_type() == short_type && !r.external)
            .and_then(|r| r.target_part)
            .filter(|p| self.pkg.has_part(p))
    }

    /// Part related to the main document (`settings`, `styles`, ...).
    pub fn main_related(&self, short_type: &str) -> Option<String> {
        self.related_part(&self.main, short_type)
    }
}

impl FormatEngine for DocxEngine {
    fn format(&self) -> &'static str {
        "docx"
    }
    fn package(&self) -> &Package {
        &self.pkg
    }
    fn outline(&self, budget_tokens: usize) -> Result<Value> {
        outline::outline(self, budget_tokens)
    }
    fn read(&self, target: &str, offset: usize, limit: usize) -> Result<Value> {
        read::read(self, target, offset, limit)
    }
    fn find(&self, query: &str, options: &Value) -> Result<Value> {
        find::find(self, query, options)
    }
    fn explain(&self, target: &str) -> Result<Value> {
        read::explain(self, target)
    }
    fn apply(&mut self, ops: &[Value], receipt: &mut Receipt) -> Result<()> {
        // what was already wrong is not blamed on the edit
        if self.baseline.get().is_none() {
            let base = verify::Baseline::of(self);
            self.baseline.get_or_init(|| base);
        }
        // the form's shown values before any fill, to tell when another field
        // still shows a value a fill just replaced
        let fills: Vec<&Value> = ops.iter().filter(|o| o["op"] == "fill_control").collect();
        let before_fill = if fills.is_empty() {
            vec![]
        } else {
            read::structure::controls::snapshot(&read::ReadCtx::new(self)?)
        };
        for (i, op) in ops.iter().enumerate() {
            let done = ops::apply_op(self, op, i, receipt).and_then(|()| self.flush());
            let done = done.map_err(|r| self.runnable_options(r, i, receipt));
            done.map_err(|mut r| {
                let w = match op.get("id").and_then(|v| v.as_str()) {
                    Some(id) => format!("ops[{i}] (id {id})"),
                    None => format!("ops[{i}]"),
                };
                r.location = Some(match r.location.take() {
                    Some(l) => format!("{w}: {l}"),
                    None => w,
                });
                r
            })?;
        }
        // a field that still shows a value a fill just replaced (two fields for
        // the same thing, such as a name shown twice): named, so it is not missed
        if !fills.is_empty() {
            let after = read::structure::controls::snapshot(&read::ReadCtx::new(self)?);
            let names = |o: &Value, c: &read::structure::controls::Shown| {
                o.get("tag")
                    .and_then(Value::as_str)
                    .is_some_and(|t| c.0.as_deref() == Some(t))
                    || o.get("title")
                        .and_then(Value::as_str)
                        .is_some_and(|t| c.1.as_deref() == Some(t))
                    || o.get("control_id")
                        .map(|v| v.to_string().trim_matches('"').to_string())
                        .is_some_and(|t| c.2.as_deref() == Some(t.as_str()))
            };
            for o in &fills {
                let Some(old) = before_fill.iter().position(|c| names(o, c)) else {
                    continue;
                };
                let (_, _, _, _, old_text, was_placeholder) = &before_fill[old];
                let old_text = old_text.trim();
                if *was_placeholder || old_text.chars().count() < 3 {
                    continue;
                }
                let others: Vec<String> = before_fill
                    .iter()
                    .enumerate()
                    .filter(|(j, c)| {
                        *j != old
                            && !c.5
                            && c.4.trim() == old_text
                            && !fills.iter().any(|f| names(f, c))
                            && after.get(*j).is_some_and(|a| a.4.trim() == old_text)
                    })
                    .map(|(_, c)| {
                        let who = match (&c.0, &c.1) {
                            (Some(t), _) => format!("the control tagged '{t}'"),
                            (None, Some(a)) => format!("the control titled '{a}'"),
                            _ => "a control".to_string(),
                        };
                        format!("{who} at {}", c.3)
                    })
                    .collect();
                if !others.is_empty() {
                    let m = format!(
                        "'{}', the value this fill replaced, is still shown by {} other control(s): {}. If it shows the same thing, fill it too",
                        old_text,
                        others.len(),
                        others.join("; ")
                    );
                    if !receipt.warnings.contains(&m) {
                        receipt.warnings.push(m);
                    }
                }
            }
        }
        // a form fill says which fields are still empty, once per apply, so a
        // value the request gave is not silently left out
        if !fills.is_empty() {
            let ctx = read::ReadCtx::new(self)?;
            let left = read::structure::controls::unfilled(&ctx);
            if !left.is_empty() {
                let shown: Vec<&str> = left.iter().take(5).map(String::as_str).collect();
                let more = left.len().saturating_sub(shown.len());
                let m = format!(
                    "{} fillable control(s) still show their placeholder (not filled): {}{}. If the request gave a value for one of them, fill it; match a value to a control by its tag or title, or by its type and place in the form",
                    left.len(),
                    shown.join("; "),
                    if more > 0 { format!("; and {more} more") } else { String::new() }
                );
                if !receipt.warnings.contains(&m) {
                    receipt.warnings.push(m);
                }
            }
        }
        Ok(())
    }
    fn verify(&self) -> Result<Vec<Check>> {
        verify::verify(self)
    }
    fn op_schema(&self) -> Value {
        ops::op_schema()
    }
    fn box_clone(&self) -> Box<dyn FormatEngine> {
        Box::new(self.clone())
    }
}

impl DocxEngine {
    /// An ambiguous target is refused with each candidate as a ready-to-run
    /// op. A candidate the op cannot act on (a list item already at that
    /// level, a paragraph already in that list) would only be refused again,
    /// so each option is tried on a copy of the document and kept only if it
    /// runs.
    fn runnable_options(
        &self,
        mut r: lumeo_core::Refusal,
        index: usize,
        receipt: &lumeo_core::Receipt,
    ) -> lumeo_core::Refusal {
        if r.kind != lumeo_core::RefusalKind::AmbiguousTarget {
            return r;
        }
        let before = r.options.len();
        r.options.retain(|o| {
            if o.ops.is_empty() {
                return true;
            }
            let mut copy = self.clone();
            let mut scratch = receipt.clone();
            o.ops.iter().all(|op| {
                ops::apply_op(&mut copy, op, index, &mut scratch).is_ok() && copy.flush().is_ok()
            })
        });
        if before > 0 && r.options.is_empty() {
            r.why.push_str(
                "; none of the places it matches can take this op as given (each is already in that state, or refuses it)",
            );
        }
        r
    }
}
