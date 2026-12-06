//! Verify: run every check of `read/*.rs` ([`crate::read::CheckSpec`]).
//!
//! A problem the document already had when it was opened is reported as a
//! warning ("present before the edit"), never as a failure: an edit is not
//! refused a save for something it did not cause. A problem that appeared
//! with the edit fails.

use crate::read::{checks, ReadCtx};
use crate::DocxEngine;
use lumeo_core::{Check, Result};
use std::collections::BTreeSet;

/// Checks whose problems are a warning in a document nothing was applied
/// to: Word opens a file whose revision ids repeat, so a file that arrives
/// that way is not failed for it. A duplicate that appears with an edit
/// still fails.
const PREEXISTING_IS_A_WARNING: &[&str] = &["docx.revision_ids"];

/// The problem lines of every check for the document as it was opened.
#[derive(Debug, Clone, Default)]
pub struct Baseline {
    known: BTreeSet<(String, String)>,
}

fn problems(engine: &DocxEngine) -> std::result::Result<Vec<(&'static str, Vec<String>)>, String> {
    let ctx = ReadCtx::new(engine).map_err(|r| r.to_string())?;
    Ok(checks().map(|c| (c.name, (c.run)(&ctx))).collect())
}

impl Baseline {
    pub(crate) fn of(engine: &DocxEngine) -> Baseline {
        let mut known = BTreeSet::new();
        if let Ok(all) = problems(engine) {
            for (name, lines) in all {
                for l in lines {
                    known.insert((name.to_string(), l));
                }
            }
        }
        Baseline { known }
    }
}

pub(crate) fn verify(engine: &DocxEngine) -> Result<Vec<Check>> {
    let all = match problems(engine) {
        Ok(a) => a,
        Err(why) => return Ok(vec![Check::fail("docx.parts", why, vec![])]),
    };
    let mut out = vec![Check::pass("docx.parts", "every story part is well formed")];
    let baseline = engine.baseline.get();
    for (spec, (name, lines)) in checks().zip(all) {
        let (old, new): (Vec<String>, Vec<String>) = lines.into_iter().partition(|l| {
            baseline.is_some_and(|b| b.known.contains(&(name.to_string(), l.clone())))
        });
        if !new.is_empty() && baseline.is_none() && PREEXISTING_IS_A_WARNING.contains(&name) {
            // nothing was edited yet: the file came this way
            out.push(Check::warn(name, spec.failed, new));
        } else if !new.is_empty() {
            out.push(Check::fail(name, spec.failed, new));
        } else if !old.is_empty() {
            out.push(Check::warn(
                name,
                format!("{} (present before the edit)", spec.failed),
                old,
            ));
        } else {
            out.push(Check::pass(name, spec.ok));
        }
    }
    Ok(out)
}
