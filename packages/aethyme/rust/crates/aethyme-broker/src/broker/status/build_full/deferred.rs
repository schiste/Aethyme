//! The checks this document did not run.

use super::*;

pub(super) fn deferred_checks(
    refresh: bool,
    foreign_deferred: bool,
    budget_cut: &[&'static str],
) -> Vec<String> {
    let mut deferred: Vec<String> = if refresh {
        Vec::new()
    } else {
        vec![
            "dirty_worktrees",
            "unpushed_commits",
            "promoted_conflicts",
            "branch_drift",
            "shared_edit_classification",
            "pr_overlap_refresh",
            "cleanup_eligibility",
        ]
        .into_iter()
        .map(String::from)
        .collect()
    };
    if foreign_deferred {
        deferred.push("foreign_processes".into());
    }
    // Checks the inspection budget cut short (#460), named as the
    // routine view names the checks it never runs.
    for check in budget_cut {
        if !deferred.iter().any(|deferred| deferred == check) {
            deferred.push((*check).into());
        }
    }
    deferred.sort();
    deferred.dedup();
    deferred
}
