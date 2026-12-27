//! Bounds of one retirement pass: pins, pages, pruning and lock reaping.

use super::*;

/// Pins checked for containment per run, at most.
#[cfg(not(test))]
pub(super) const RETIRED_PIN_CHECKS_PER_RUN: usize = 64;

#[cfg(test)]
pub(super) const RETIRED_PIN_CHECKS_PER_RUN: usize = 2;

/// Commits named by one checkout's HEAD reflog, per-worktree refs and
/// bisect state that are checked for pinning, at most; more keeps it.
pub(super) const RETIRE_PIN_CANDIDATES_MAX: usize = 2_000;

/// The largest recovery archive retirement writes on its own.
pub(crate) const RETIRE_ARCHIVE_MAX_BYTES: u64 = 512 * 1024 * 1024;

/// Closed sessions read per page.
pub(super) const RETIRE_PAGE: usize = 64;

/// Remembered superseded sessions at most; the lowest ids go first.
pub(super) const RETIRE_SUPERSEDED_MAX: usize = 16_384;

/// The longest a retirement run spends expiring retired-commit pins.
pub(super) const RETIRE_PIN_PRUNE_BUDGET: std::time::Duration = std::time::Duration::from_secs(20);

/// Expiring retired-commit pins runs at most this often (ms).
pub(super) const RETIRE_PIN_PRUNE_INTERVAL_MS: i64 = 30 * 60 * 1_000;

/// Reaping idle per-repository lane lock files runs at most this often (ms).
const LANE_LOCK_REAP_INTERVAL_MS: i64 = 60 * 60 * 1_000;

/// A lane lock file is reaped once unused this long (the 24 h litter rule).
pub(super) const LANE_LOCK_REAP_MIN_AGE: std::time::Duration =
    std::time::Duration::from_secs(24 * 60 * 60);

/// Old lane lock files one reap pass opens at most.
pub(super) const LANE_LOCK_REAP_MAX_ATTEMPTS: usize = 500;

/// Closed checkouts on disk at or above which the closed lap gets
/// [`RETIRE_LAP_BACKLOG_MIN_SHARE`] instead of [`RETIRE_LAP_MIN_SHARE`].
pub(super) const RETIRE_LAP_BACKLOG_AT: usize = 50;

/// Room for one inspection with its whole allowance and the steps around it
/// (45 s before the 60 s allowance: 0.8.143's three cut inspections each had
/// the whole lap and still ran out).
pub(super) const RETIRE_LAP_BACKLOG_MIN_SHARE: std::time::Duration =
    std::time::Duration::from_secs(75);

/// Whether reaping idle lane lock files is due: never done, or done at least
/// [`LANE_LOCK_REAP_INTERVAL_MS`] ago (a clock that went back counts as due).
pub(super) fn lane_lock_reap_due(last_ms: Option<i64>, now_ms: i64) -> bool {
    last_ms.is_none_or(|last| now_ms < last || now_ms - last >= LANE_LOCK_REAP_INTERVAL_MS)
}

/// Whether expiring retired-commit pins is due: never done, or done at least
/// [`RETIRE_PIN_PRUNE_INTERVAL_MS`] ago (a clock that went back counts as
/// due).
pub(super) fn retire_pin_prune_due(last_ms: Option<i64>, now_ms: i64) -> bool {
    last_ms.is_none_or(|last| now_ms < last || now_ms - last >= RETIRE_PIN_PRUNE_INTERVAL_MS)
}

/// The closed lap's floor: larger while many closed checkouts wait (still
/// bounded by the lane's deadline).
pub(super) fn closed_lap_floor(closed_folders: usize) -> std::time::Duration {
    if closed_folders >= RETIRE_LAP_BACKLOG_AT {
        RETIRE_LAP_BACKLOG_MIN_SHARE
    } else {
        RETIRE_LAP_MIN_SHARE
    }
}
