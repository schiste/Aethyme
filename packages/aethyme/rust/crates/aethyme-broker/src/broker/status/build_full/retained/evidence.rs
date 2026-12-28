//! The facts behind the retained-worktrees row.

use super::*;

pub(super) fn retained_evidence(
    cleanup_retention: &CleanupRetention,
    count: usize,
    now_ms: i64,
) -> Vec<String> {
    vec![
        format!("retained broker-owned worktrees: {count}"),
        format!(
            "retained session branches: {}",
            cleanup_retention.retained_session_branch_count
        ),
        format!(
            "retained/reclaimable bytes: {}/{}",
            cleanup_retention.estimated_retained_bytes,
            cleanup_retention.estimated_reclaimable_bytes
        ),
        host_free_space(cleanup_retention),
        format!(
            "blocked/budget bytes: {}/{}{}",
            cleanup_retention.estimated_blocked_bytes,
            cleanup_retention.retained_bytes_budget,
            if cleanup_retention.over_retained_bytes_budget {
                " (budget exceeded)"
            } else {
                ""
            }
        ),
        budget_deficit(cleanup_retention),
        size_measurement(cleanup_retention, now_ms),
        format!(
            "oldest closed age/policy: {}/{} days",
            cleanup_retention.oldest_closed_age_days,
            cleanup_retention.closed_worktrees_policy_days
        ),
        closed_worktree_evidence(&cleanup_retention.closed_worktrees),
    ]
}

fn host_free_space(cleanup_retention: &CleanupRetention) -> String {
    let required = crate::disk_headroom::DEFAULT_GATE_HEADROOM_BYTES;
    // Gates do not run beside the repository, so name the
    // directory read: "the disk is full" is not actionable
    // until the operator knows which disk.
    let probe = cleanup_retention
        .host_volume_probe
        .as_ref()
        .map(|probe| format!(" at {}", probe.display()))
        .unwrap_or_default();
    match cleanup_retention.host_available_bytes {
        Some(available) if available < required => format!(
            "host free space{probe}: {} of {} a gate needs to start \
                                 -- sweeps widen and run hourly until it clears",
            crate::disk_headroom::format_gibibytes(available),
            crate::disk_headroom::format_gibibytes(required)
        ),
        Some(available) => format!(
            "host free space{probe}: {} (this budget is per repository; \
                                 the volume is shared)",
            crate::disk_headroom::format_gibibytes(available)
        ),
        None => "host free space: unknown".to_string(),
    }
}

fn budget_deficit(cleanup_retention: &CleanupRetention) -> String {
    format!(
        "budget deficit: {} bytes ({})",
        cleanup_retention.retained_bytes_deficit,
        match cleanup_retention.budget_verdict {
            crate::BudgetVerdict::Unset => "no budget configured",
            crate::BudgetVerdict::Within => "within budget",
            crate::BudgetVerdict::Unknown => "unknown: part of the total was never measured",
            crate::BudgetVerdict::Over if cleanup_retention.clears_retained_bytes_budget =>
                "reclaimable work closes the gap",
            crate::BudgetVerdict::Over => "not closable by reclaiming eligible worktrees",
        }
    )
}

fn size_measurement(cleanup_retention: &CleanupRetention, now_ms: i64) -> String {
    // Status never walks the trees, so it has to say which of
    // its numbers are measurements and which are floors.
    // Reporting a floor as a total is how a budget reads as
    // satisfied because nobody looked (#176).
    format!(
        "size measurement: {}{}",
        if cleanup_retention.unmeasured_worktree_count == 0 {
            "complete".to_string()
        } else {
            format!(
                "{} worktree(s) never sized, so byte totals are a floor",
                cleanup_retention.unmeasured_worktree_count
            )
        },
        match cleanup_retention.sizes_measured_at_ms {
            Some(measured_at) => format!(
                "; oldest measurement {} days old",
                now_ms.saturating_sub(measured_at).max(0) / 86_400_000
            ),
            None => String::new(),
        }
    )
}
