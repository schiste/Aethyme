//! What a slice kept and why.

use super::*;

pub(super) fn slice_budget() -> Duration {
    #[cfg(test)]
    if let Some(budget) = SLICE_BUDGET_FOR_TEST.with(std::cell::Cell::get) {
        return budget;
    }
    SLICE_BUDGET
}

pub(super) fn attach_summary(summary: &MergedBranchSummary) {
    crate::phase_telemetry::attach(
        "merged_branches",
        serde_json::json!({
            "cleaned_session_branches": summary.cleaned_session_branches,
            "deleted": summary.deleted,
            "kept_by_reason": summary.kept_by_reason,
        }),
    );
}

pub(super) fn record_keep(summary: &mut MergedBranchSummary, reason: &'static str) {
    *summary
        .kept_by_reason
        .entry(reason.to_string())
        .or_default() += 1;
    crate::phase_telemetry::add(keep_counter(reason), Duration::ZERO);
}

fn keep_counter(reason: &str) -> &'static str {
    match reason {
        "session_not_cleaned" => "merged_branches_kept_session_not_cleaned",
        "checked_out" => "merged_branches_kept_checked_out",
        "recovery_archive" => "merged_branches_kept_recovery_archive",
        "unmerged" => "merged_branches_kept_unmerged",
        "unknown" => "merged_branches_kept_unknown",
        "delete_failed" => "merged_branches_kept_delete_failed",
        "start_reserved" => "merged_branches_kept_start_reserved",
        _ => "merged_branches_kept_other",
    }
}
