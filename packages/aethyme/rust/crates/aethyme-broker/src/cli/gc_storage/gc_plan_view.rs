//! How a GC plan is printed.

use super::*;

mod apply_line;
mod caches;
mod candidates;
mod coverage_gaps;
mod protections;
mod totals;

use apply_line::render_apply_line;
use caches::{render_environment_cache, render_gate_cache};
use candidates::{render_leftover_candidates, render_metadata_releases, render_tree_candidates};
use coverage_gaps::{render_deferred_checks, render_unclaimed, render_unmeasured};
use protections::render_protections;
use totals::{render_budget_verdict, render_header, render_retained_totals};

pub(in super::super) fn render_gc_plan(plan: &crate::GcPlan, detail: bool, full_scan: bool) {
    render_header(plan);
    render_gate_cache(plan, detail);
    render_environment_cache(plan, detail);
    render_deferred_checks(plan, full_scan);
    render_retained_totals(plan);
    render_budget_verdict(plan);
    render_unmeasured(plan);
    render_unclaimed(plan, detail);
    render_tree_candidates(plan, detail);
    render_leftover_candidates(plan, detail);
    render_metadata_releases(plan, detail);
    render_protections(plan, detail);
    render_apply_line(plan, full_scan);
}

#[cfg(test)]
mod tests;
