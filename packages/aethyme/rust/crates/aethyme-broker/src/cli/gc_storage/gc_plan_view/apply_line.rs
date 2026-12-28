//! How to apply the plan, or why not.

use super::*;

/// The last line.
pub(super) fn render_apply_line(plan: &crate::GcPlan, full_scan: bool) {
    if !plan.deferred_checks.is_empty() || plan.digest.is_empty() {
        out!("  apply: unavailable until the plan is complete");
    } else if plan.rows.is_empty()
        && plan.files.is_empty()
        && plan.worktrees.is_empty()
        && plan.artifacts.is_empty()
        && plan.orphans.is_empty()
        && plan.gate_caches.is_empty()
        && plan.environment_caches.is_empty()
        && plan.checkpoint_pin_releases.is_empty()
        && plan.publication_exposure_expiries.is_empty()
        && plan.recovery_archives.is_empty()
    {
        out!("  apply: nothing eligible");
    } else {
        out!(
            "  apply: aethyme broker gc apply --confirm {}{}{}{}",
            plan.digest,
            if plan
                .gate_cache
                .as_ref()
                .is_some_and(|cache| cache.include_active)
            {
                " --include-active-gate-cache"
            } else {
                ""
            },
            if full_scan { " --full-scan" } else { "" },
            if plan
                .blockers
                .iter()
                .any(|blocker| blocker.kind == "orphans_excluded")
            {
                " --exclude-orphans"
            } else {
                ""
            }
        );
    }
}
