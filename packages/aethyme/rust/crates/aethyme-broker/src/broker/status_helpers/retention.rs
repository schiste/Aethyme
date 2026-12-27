//! Severity and evidence of kept and unclaimed checkouts.

use super::*;

/// Severity for the retained-worktree advisory, from per-repository signals.
///
/// The shared volume is reported by its own advisory, [`gate_headroom_advice`],
/// so a full disk is said once rather than folded into housekeeping here.
pub(in super::super) fn cleanup_retention_severity(
    retained_worktrees: usize,
    retained_bytes: u64,
    oldest_age_days: u64,
    policy_days: u32,
    retained_bytes_budget: u64,
) -> StatusAdviceSeverity {
    if retained_worktrees >= 5
        || (retained_bytes_budget > 0 && retained_bytes >= retained_bytes_budget)
        || oldest_age_days >= u64::from(policy_days)
    {
        StatusAdviceSeverity::Warning
    } else {
        StatusAdviceSeverity::Notice
    }
}

/// How many drifted directories to name inline before deferring to `gc plan`.
///
/// Status advice is read in a terminal. A root that has drifted badly would
/// otherwise bury every other advisory under its own path list, which is the
/// failure mode -- a warning nobody reads -- reproduced in a new place.
pub(in super::super) const UNCLAIMED_EVIDENCE_LIMIT: usize = 5;

/// Drift severity on the same threshold the retained-worktree advice uses.
///
/// One unexplained directory is worth saying; five is worth interrupting for,
/// because at that point the broker's records describe materially less of the
/// disk than the disk holds.
pub(in super::super) fn unclaimed_worktree_severity(unclaimed: usize) -> StatusAdviceSeverity {
    if unclaimed >= 5 {
        StatusAdviceSeverity::Warning
    } else {
        StatusAdviceSeverity::Notice
    }
}

/// One status evidence line for checkouts closed sessions left on disk.
pub(in super::super) fn closed_worktree_evidence(
    closed: &crate::retention::ClosedWorktreeSummary,
) -> String {
    let bytes = if closed.unmeasured_count == 0 {
        format!("{} bytes", closed.estimated_bytes)
    } else {
        format!(
            "at least {} bytes ({} never sized)",
            closed.estimated_bytes, closed.unmeasured_count
        )
    };
    let adopted = if closed.adopted_count == 0 {
        String::new()
    } else {
        format!(
            "; {} adopted {} GC never removes",
            closed.adopted_count,
            plural_word(closed.adopted_count, "checkout", "checkouts")
        )
    };
    match closed.command.as_deref() {
        Some(command) => format!(
            "closed sessions with checkouts on disk: {}, {bytes}{adopted}; see which GC would reclaim: {command}",
            closed.count
        ),
        None => "closed sessions with checkouts on disk: 0".into(),
    }
}

pub(in super::super) fn cleanup_retention_warning(retention: &CleanupRetention) -> Option<String> {
    retention.over_retained_bytes_budget.then(|| {
        // Naming the deficit rather than the total is what makes this
        // actionable, and saying when reclamation cannot close it stops the
        // warning from recommending work that would not help (#176).
        //
        // A floor proves the budget is broken -- unmeasured bytes are still
        // bytes -- but it cannot prove the gap is closable: everything nobody
        // walked counts against the deficit and none of it is known to be
        // reclaimable. So an incomplete measurement may report the breach and
        // must not promise the cure.
        if retention.unmeasured_worktree_count > 0 {
            format!(
                "retained broker storage is at least {} bytes over the configured {} byte budget, \
                 and {} retained {} never been sized -- measure first with \
                 `aethyme broker gc plan`",
                retention.retained_bytes_deficit,
                retention.retained_bytes_budget,
                retention.unmeasured_worktree_count,
                if retention.unmeasured_worktree_count == 1 {
                    "worktree has"
                } else {
                    "worktrees have"
                }
            )
        } else if retention.clears_retained_bytes_budget {
            format!(
                "retained broker storage is {} bytes over the configured {} byte budget; \
                 reclaiming eligible worktrees would clear it -- review \
                 `aethyme broker gc plan`",
                retention.retained_bytes_deficit, retention.retained_bytes_budget
            )
        } else {
            format!(
                "retained broker storage is {} bytes over the configured {} byte budget and only \
                 {} bytes are reclaimable; the budget cannot be met by cleanup alone -- review \
                 `aethyme broker gc plan`",
                retention.retained_bytes_deficit,
                retention.retained_bytes_budget,
                retention.estimated_reclaimable_bytes
            )
        }
    })
}
