//! Measure tier: the deterministic consumer of `arena measure`'s facts
//! files. Like the Playwright verifier it never drives a browser; unlike
//! it, the facts hold raw measurements (boxes, colours, text), and the
//! verdict is computed here by [`crate::measure::evaluate`], so re-scoring
//! a run gives the same verdict every time.
//!
//! No measure directory → skip (no measure pass ran, e.g. the build
//! failed). A directory without this item's file → fail: the pass ran and
//! didn't reach the item.

use super::{RunContext, Verifier, VerifyResult};
use crate::measure::{evaluate, Facts};
use crate::rubric::RubricItem;

pub struct MeasureVerifier;

impl Verifier for MeasureVerifier {
    fn verify(&self, item: &RubricItem, ctx: &RunContext) -> VerifyResult {
        let Some(spec) = &item.assertion.measure else {
            return VerifyResult::fail("measure item has no [item.assertion.measure] check");
        };
        let Some(dir) = &ctx.measure_dir else {
            return VerifyResult::skip("no measure pass ran (measure_dir unset)");
        };
        let path = dir.join(format!("{}.json", item.id));
        let raw = match std::fs::read_to_string(&path) {
            Ok(r) => r,
            Err(_) => return VerifyResult::fail(format!("no measure facts at {}", path.display())),
        };
        let facts: Facts = match serde_json::from_str(&raw) {
            Ok(f) => f,
            Err(e) => return VerifyResult::fail(format!("malformed measure facts {}: {e}", path.display())),
        };
        let v = evaluate(spec, &facts);
        if v.passed {
            VerifyResult::pass(v.evidence)
        } else {
            VerifyResult::fail(v.evidence)
        }
    }
}
