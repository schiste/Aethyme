//! What a pass drained and why it reclaimed nothing.

use super::*;

/// Consecutive passes that reclaimed nothing before `broker status` says so
/// (two hours at the fixed 900 s interval).
pub(super) const UNRECLAIMED_PASSES_ADVICE_THRESHOLD: u64 = 8;

/// What the paced host deleter did to the confirmed trash between the
/// previous pass and this one. It deletes the oldest entries first, so a
/// backlog that shrank (net of this pass's confirmations, and of entries
/// held back without being deleted) or whose oldest entry moved forward
/// while nothing was held back is draining. `None` without a previous
/// observation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct TrashDrain {
    /// Entries deleted from the deletable backlog since the previous pass
    /// (a floor: entries trashed meanwhile hide some).
    pub(super) entries: usize,
    /// Entries that left the deletable backlog without being deleted
    /// (identity changed, failure cap, in use) since the previous pass.
    pub(super) held_back: usize,
    pub(super) draining: bool,
}

pub(super) fn trash_drain_since(
    previous: Option<&crate::CheckoutTrashBacklog>,
    current: &crate::CheckoutTrashBacklog,
) -> Option<TrashDrain> {
    let previous = previous?;
    // Entries newly held back left the deletable count too; they are not
    // the deleter's work. (A floor: one released meanwhile hides one.)
    let held_back = current.held_back().saturating_sub(previous.held_back());
    let entries = previous
        .deletable
        .saturating_add(current.confirmed_this_pass)
        .saturating_sub(current.deletable)
        .saturating_sub(held_back);
    let oldest_moved = match (
        previous.oldest_deletable_created_ms,
        current.oldest_deletable_created_ms,
    ) {
        (Some(before), Some(now)) => now > before,
        (Some(_), None) => true,
        _ => false,
    };
    Some(TrashDrain {
        entries,
        held_back,
        // The oldest entry may have moved only because it was held back.
        draining: entries > 0 || (oldest_moved && held_back == 0),
    })
}

/// Whether a pass reclaimed, confirmed or rebound anything, counting what
/// the paced deleter removed from the trash since the previous pass.
pub(super) fn pass_reclaimed(
    report: &crate::ArtifactSweepReport,
    drain: Option<TrashDrain>,
) -> bool {
    report.directories_reclaimed > 0
        || report.entries_reclaimed > 0
        || report.observed_logical_file_bytes > 0
        || report.preparation_cache_bytes_reclaimed > 0
        || report.checkout_trash.confirmed_this_pass > 0
        || report.checkout_trash.rebound_this_pass > 0
        || drain.is_some_and(|drain| drain.draining)
        || report
            .auto_cleanup
            .as_ref()
            .is_some_and(|cleanup| !cleanup.removed.is_empty())
}

/// The one cause that explains a pass that reclaimed nothing: a stalled
/// deleter first (actionable), then the lane that actually blocked, then
/// trash rows no command can help. `None` when nothing reclaimable was in
/// view, or a trash backlog had no previous observation to compare with.
pub(super) fn reclaimed_nothing_because(
    report: &crate::ArtifactSweepReport,
    drain: Option<TrashDrain>,
) -> Option<&'static str> {
    let trash = &report.checkout_trash;
    if trash.deletable > 0 && drain.is_some_and(|drain| !drain.draining) {
        Some("trash_not_draining")
    } else if report.artifact_lane == crate::ArtifactSweepLane::GcLockHeld {
        Some("artifact_lane_yielded_to_worker")
    } else if report.artifact_lane == crate::ArtifactSweepLane::Disabled {
        Some("artifact_lane_disabled")
    } else if report.artifact_lane == crate::ArtifactSweepLane::PausedByStrictCleanup {
        Some("artifact_lane_paused_by_strict_cleanup")
    } else if !report.complete {
        Some("artifact_lane_budget_spent")
    } else if trash.stale_pending > 0 {
        // Kept by the proofs (identity changed, session in use, trash not
        // readable as recorded): nothing to run, so never advised.
        Some("trash_entries_kept_by_proofs")
    } else if trash.identity_changed > 0 {
        // Confirmed entries present with another identity: never deleted;
        // `broker status` names them (`cleanup.trash-identity-changed`), and
        // no sweep or drain can act on them, so never advised here.
        Some("trash_entries_identity_changed")
    } else if trash.pending > 0 {
        Some("trash_entries_awaiting_mover")
    } else {
        None
    }
}
