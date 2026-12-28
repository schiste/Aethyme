//! Directories no session claims.

use super::*;

pub(super) fn add_unclaimed_advice(
    cleanup_retention: &CleanupRetention,
    advice: &mut Vec<StatusAdvice>,
) {
    // Every other cleanup surface starts from a session row, so a
    // directory no row names is invisible to all of them -- not retained,
    // not reclaimable, not blocked, just absent from the arithmetic. That
    // is how a root grows to 54 directories while the broker reports 38
    // (#176). Naming them is the whole remedy: the broker cannot know what
    // is inside a directory it never created, so nothing here removes.
    let drift = &cleanup_retention.reconciliation;
    if drift.unclaimed_count > 0 {
        let count = drift.unclaimed_count;
        advice.push(StatusAdvice {
                id: "cleanup.unclaimed-worktrees",
                severity: unclaimed_worktree_severity(count),
                reason: "directories under a broker worktree root are claimed by no session",
                summary: format!(
                    "{count} {} under broker worktree roots {} to no session and no cleanup lane can reach {}; inspect and remove by hand",
                    plural_word(count, "directory", "directories"),
                    plural_word(count, "belongs", "belong"),
                    plural_word(count, "it", "them")
                ),
                session_id: None,
                queue_entry_id: None,
                evidence: {
                    let mut evidence = vec![format!(
                        "directories/claimed/unclaimed: {}/{}/{count}",
                        drift.directory_count, drift.claimed_count
                    )];
                    evidence.extend(
                        drift
                            .unclaimed
                            .iter()
                            .take(UNCLAIMED_EVIDENCE_LIMIT)
                            .map(|entry| format!("{} ({})", entry.path, entry.kind)),
                    );
                    if count > UNCLAIMED_EVIDENCE_LIMIT {
                        evidence.push(format!(
                            "... and {} more; `aethyme broker gc plan --json` lists all of them with sizes",
                            count - UNCLAIMED_EVIDENCE_LIMIT
                        ));
                    }
                    evidence
                },
                commands: vec!["aethyme broker gc plan --json".into()],
            });
    }
}
