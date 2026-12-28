//! What the plan did not check, measure or claim.

use super::*;

/// Retention warnings, omitted checks and what to run next.
pub(super) fn render_deferred_checks(plan: &crate::GcPlan, full_scan: bool) {
    for warning in &plan.retention_config_warnings {
        out!("  retention warning: {warning}");
    }
    if !plan.deferred_checks.is_empty() {
        out!("  deferred checks: {}", plan.deferred_checks.join(", "));
        if !full_scan
            && plan
                .deferred_checks
                .iter()
                .any(|check| check == "recovery_archives")
        {
            out!("  recovery archives: nonempty archive inventory is verified only by --full-scan");
        }
        if full_scan {
            out!("  next: resolve the deferred checks and review a new plan");
        } else {
            out!(
                "  next: use `aethyme broker gc reclaim plan --session <id>` for one session's build caches or repeat with `aethyme broker gc plan --full-scan` for an exhaustive inventory"
            );
        }
    }
}

/// Directories that were never sized.
pub(super) fn render_unmeasured(plan: &crate::GcPlan) {
    // Says which of the byte figures above are measurements. A plan that
    // reports a floor as a total lets the budget read as satisfied because
    // nobody looked (#176).
    if plan.unmeasured_directory_count > 0 {
        out!(
            "  size measurement: {} retained {} never been sized, so byte totals are a floor",
            plan.unmeasured_directory_count,
            crate::broker::plural_word(
                plan.unmeasured_directory_count,
                "directory has",
                "directories have",
            ),
        );
    }
}

/// Directories no session claims.
pub(super) fn render_unclaimed(plan: &crate::GcPlan, detail: bool) {
    // Listed apart from the candidate sections above because it is not a
    // candidate list: `gc apply` will not touch any of these, and printing
    // them among things the digest authorizes would imply otherwise (#176).
    if let Some(sweep) = &plan.reconciliation
        && sweep.unclaimed_count > 0
    {
        out!(
            "  unclaimed by any session ({} of {} {} under {} broker worktree {}, {}): reported only, `gc apply` does not remove these",
            sweep.unclaimed_count,
            sweep.directory_count,
            crate::broker::plural_word(sweep.directory_count, "directory", "directories"),
            sweep.scanned_root_count,
            crate::broker::plural_word(sweep.scanned_root_count, "root", "roots"),
            if sweep.sized {
                human_bytes(sweep.unclaimed_bytes)
            } else {
                "unsized".to_string()
            },
        );
        render_capped(&sweep.unclaimed, GC_LIST_CAP, detail, |entry| {
            out!(
                "  unclaimed: {} ({}{})",
                entry.path,
                entry.kind,
                entry
                    .estimated_bytes
                    .map(|bytes| format!(", {}", human_bytes(bytes)))
                    .unwrap_or_default()
            );
        });
    }
}
