//! Back-off, caps and process-use budgets of remembered keeps.

use super::*;

/// A remembered keep is judged again after this long, by attempt: 1 h, then
/// 6 h, then every 24 h. A changed HEAD or index is judged at once.
pub(super) const RETIRE_KEEP_BACKOFF_MS: [i64; 3] = [3_600_000, 6 * 3_600_000, 24 * 3_600_000];

/// A checkout refused only because another process held the JJ workspace lock
/// is judged again after this long, however often it happened: the lock is
/// held for seconds, and the escalating back-off above left such a checkout
/// waiting up to a day.
pub(super) const WORKSPACE_LOCK_BUSY_BACKOFF_MS: i64 = 5 * 60 * 1_000;

/// Remembered keeps at most; the oldest go first.
pub(super) const RETIRE_KEEPS_MAX: usize = 4_096;

/// The longest one process-use observation may take: the run's single one,
/// or the fresh one a caller outside the lane takes before a rename.
pub(super) const RETIRE_PROCESS_USE_BUDGET: std::time::Duration =
    std::time::Duration::from_secs(10);

/// How long the one retry of a run's open-file observation may let `lsof`
/// run, after the first ran out of its 10 s.
pub(super) const RETIRE_PROCESS_USE_RETRY_LIMIT: std::time::Duration =
    std::time::Duration::from_secs(30);

/// Why an open-file observation came back incomplete, judged from how long
/// it took, not from its words.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ProcessUseFailure {
    /// It used (nearly) its whole budget: `lsof` ran out of time.
    TimedOut,
    /// It ended well within its budget: the listing was refused or failed
    /// outright (a sandboxed process, a missing `lsof`).
    Refused,
}

/// [`ProcessUseFailure`] of an incomplete observation that took `elapsed`
/// of `budget`: timed out from 90 % of the budget on.
pub(crate) fn process_use_failure(
    elapsed: std::time::Duration,
    budget: std::time::Duration,
) -> ProcessUseFailure {
    if elapsed >= budget.mul_f64(0.9) {
        ProcessUseFailure::TimedOut
    } else {
        ProcessUseFailure::Refused
    }
}

/// Keep details are cut to this many bytes.
pub(super) const RETIRE_KEEP_DETAIL_MAX: usize = 400;

/// Inline retirement after an automatic close runs only with at least this
/// much of the caller's deadline left, and uses at most this much.
pub(super) const RETIRE_INLINE_MIN_BUDGET: std::time::Duration = std::time::Duration::from_secs(15);

pub(super) const RETIRE_INLINE_BUDGET: std::time::Duration = std::time::Duration::from_secs(10);
