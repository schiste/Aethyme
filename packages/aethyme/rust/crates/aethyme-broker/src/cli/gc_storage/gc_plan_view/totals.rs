//! The counts, byte totals and budget lines.

use super::*;

/// The counted lists and the two reclaimable totals.
pub(super) fn render_header(plan: &crate::GcPlan) {
    let digest_status = if plan.digest.is_empty() {
        "incomplete; no apply digest"
    } else {
        plan.digest.as_str()
    };
    out!(
        "GC plan {}: {} rows, {} files, {} represented worktrees, {} build caches, {} gate cache entries, {} orphaned roots, {} reclaimable",
        digest_status,
        plan.rows.len(),
        plan.files.len(),
        plan.worktrees.len(),
        plan.artifacts.len(),
        plan.gate_caches.len(),
        plan.orphans.len(),
        human_bytes(plan.estimated_reclaimable_bytes),
    );
    out!(
        "  build output reclaimable: {} (finished sessions' build caches and gate cache entries)",
        human_bytes(plan.estimated_build_output_reclaimable_bytes),
    );
}

/// Reported-only, retained and blocked bytes.
pub(super) fn render_retained_totals(plan: &crate::GcPlan) {
    if !plan.declined_artifacts.is_empty() {
        out!(
            "  ignored but unclassified: {} {}, {}; reported only, not reclaimable",
            plan.declined_artifacts.len(),
            crate::broker::plural_word(plan.declined_artifacts.len(), "directory", "directories"),
            human_bytes(plan.estimated_declined_artifact_bytes),
        );
    }
    out!(
        "  retained: {}; blocked by policy or provenance: {}",
        human_bytes(plan.estimated_retained_bytes),
        human_bytes(plan.estimated_blocked_bytes),
    );
}

/// The budget verdict and the order candidates are in.
pub(super) fn render_budget_verdict(plan: &crate::GcPlan) {
    // The ordering line is not decoration: `Broker::gc_apply_bounded` drains
    // these lists in the order printed and stops at its deadline, so this says
    // which end of the backlog a bounded apply actually reaches (#176).
    let ordered = plan.reclaim_order.as_str().replace('_', " ");
    match plan.budget_verdict {
        crate::BudgetVerdict::Over => out!(
            "  over budget by {}: candidates ordered {}{}",
            human_bytes(plan.retained_bytes_deficit),
            ordered,
            if plan.clears_retained_bytes_budget {
                "; applying this plan clears the budget"
            } else {
                "; applying all of this plan still leaves retention over budget"
            },
        ),
        crate::BudgetVerdict::Within => {
            out!("  within budget: candidates ordered {ordered}")
        }
        // Distinguished from "within budget" on purpose. The bytes this
        // total skipped are exactly the ones that would have decided the
        // question, so silence here would read as a pass (#176).
        crate::BudgetVerdict::Unknown => {
            out!("  budget undecided, retained total is a floor: candidates ordered {ordered}")
        }
        crate::BudgetVerdict::Unset => {
            out!("  no retained bytes budget configured: candidates ordered {ordered}")
        }
    }
}
