//! The row for closed worktrees kept until cleanup.

use super::*;

mod evidence;

pub(super) fn add_retained_advice(
    cleanup_retention: &CleanupRetention,
    (now_ms, refresh): (i64, bool),
    advice: &mut Vec<StatusAdvice>,
) {
    if refresh && cleanup_retention.broker_owned_worktree_count > 0 {
        let count = cleanup_retention.broker_owned_worktree_count;
        advice.push(StatusAdvice {
            id: "cleanup.retained-worktrees",
            severity: cleanup_retention.severity,
            reason: "closed broker-owned worktrees are retained until explicit cleanup",
            summary: retained_summary(cleanup_retention, count),
            session_id: None,
            queue_entry_id: None,
            evidence: evidence::retained_evidence(cleanup_retention, count, now_ms),
            commands: retained_commands(cleanup_retention),
        });
    }
}

fn retained_summary(cleanup_retention: &CleanupRetention, count: usize) -> String {
    // An unmeetable budget is a different situation from a
    // backlog and must not be advised as one: telling an operator
    // to run cleanup when cleanup provably cannot close the gap is
    // how a budget stays a gauge (#176).
    if cleanup_retention.over_retained_bytes_budget
        && !cleanup_retention.clears_retained_bytes_budget
    {
        format!(
            "retained broker storage is {} bytes over the {} byte budget and removing everything currently eligible would reclaim only {}; the budget cannot be met by cleanup alone",
            cleanup_retention.retained_bytes_deficit,
            cleanup_retention.retained_bytes_budget,
            cleanup_retention.estimated_reclaimable_bytes
        )
    } else {
        format!(
            "{count} closed broker-owned {} remain on disk; review reclaimable bytes and remove only eligible worktrees",
            plural_word(count, "worktree", "worktrees")
        )
    }
}

fn retained_commands(cleanup_retention: &CleanupRetention) -> Vec<String> {
    if cleanup_retention.over_retained_bytes_budget {
        vec![
            "aethyme broker gc plan".into(),
            "aethyme broker gc apply --confirm <sha256-from-plan>".into(),
        ]
    } else {
        vec![
            "aethyme broker finish cleanup --all-cleaned".into(),
            "aethyme broker finish cleanup --all-cleaned --apply --confirm <sha256-from-plan>"
                .into(),
        ]
    }
}
