//! Keys and limits of the keep and priority memos.

use super::*;

/// Meta key of the remembered keep verdicts for closed checkouts kept for a
/// reason only a change lifts: ignored leftovers, uncommitted changes,
/// unmarked tracked deletions, commits not contained (see
/// [`fast_judging::keep_memo_entry_holds`]).
pub(crate) const KEEP_MEMO_KEY: &str = "auto_cleanup.keep_memo";

pub(super) const KEEP_MEMO_VERSION: u32 = 1;

/// Remembered verdicts kept at most; the oldest go first.
pub(super) const KEEP_MEMO_MAX_ENTRIES: usize = 4096;

/// A remembered verdict is re-proved at least this often even when nothing
/// it fingerprints changed.
pub(super) const KEEP_MEMO_MAX_AGE_MS: i64 = 7 * 24 * 60 * 60 * 1_000;

/// Ignored roots recorded per kept checkout.
pub(super) const IGNORED_BLOCKER_LIMIT: usize = 16;

/// Meta key of the closed-checkout groups the removal lane last judged ahead
/// of its lap, so a kept one yields to the others before it is judged again.
pub(crate) const PRIORITY_MEMO_KEY: &str = "auto_cleanup.priority_memo";

/// Priority groups one pass judges with the full proofs, taking turns with
/// the lap page.
pub(super) const PRIORITY_GROUPS_PER_PASS: usize = 8;

/// Priority groups one pass reads after the priority memo, so groups the
/// database or the keep memo decides do not use up its judged share.
pub(super) const PRIORITY_QUEUE_LIMIT: usize = 64;

/// Lap groups one steady (no capacity pressure) selection judges at most,
/// after the priority lane, so the lap still reaches old removable
/// checkouts the priority lane never names, at a lower rate than under
/// pressure. Read with the existing cursor; never a full listing.
pub(crate) const STEADY_LAP_GROUPS_PER_PASS: usize = 16;

/// Which closed-checkout lanes one removal selection runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RemovalSelection {
    /// The capacity probe decides: under pressure the priority lane and a
    /// lap that goes on page by page while time remains, otherwise one lap
    /// page.
    Probe,
    /// The background worker without capacity pressure: the priority lane,
    /// then at most [`STEADY_LAP_GROUPS_PER_PASS`] groups of the lap. No
    /// capacity probe runs.
    Steady,
}

/// Priority candidates read per pass before the memo filters them.
pub(super) const PRIORITY_CANDIDATE_LIMIT: usize = 256;

/// A kept or selected priority group is judged again after this long, or at
/// once when its merged state changes.
pub(super) const PRIORITY_REJUDGE_MS: i64 = 30 * 60_000;

/// A deferred priority group (its proofs ran out of time) is judged ahead of
/// the lap again after this long, so it cannot hold every pass.
pub(super) const PRIORITY_DEFER_MS: i64 = 5 * 60_000;

/// Remembered priority verdicts kept at most; the oldest go first.
pub(super) const PRIORITY_MEMO_MAX_ENTRIES: usize = 4096;
