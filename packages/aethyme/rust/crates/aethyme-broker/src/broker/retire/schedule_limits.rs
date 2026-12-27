//! When a run is next due and what it spends on the archive bound and open paths.

use super::*;

/// Next run when nothing is left to do.
pub(super) const RETIRE_IDLE_RECHECK_MS: i64 = 10 * 60 * 1_000;

/// Next run while a lap or the trash is unfinished.
pub(super) const RETIRE_BUSY_RECHECK_MS: i64 = 60 * 1_000;

/// Runs in a row without shrinking before `broker status` says so.
pub(crate) const RETIRE_STALLED_RUNS: u32 = 3;

/// Runs in a row in which the trash grew before `broker status` says so.
pub(crate) const TRASH_GROWING_RUNS_ADVICE_AT: u32 = 3;

/// The least time the recovery-archive bound gets in a retirement run, even
/// when the phases before it used the lane (it runs before the drain).
pub(super) const RETIRE_ARCHIVE_BOUND_RESERVE: std::time::Duration =
    std::time::Duration::from_secs(20);

/// The recovery-archive bound runs at most this often (ms) while its last
/// pass found the archives within the bound: on the busiest repository it
/// used 105 s and 339 s of two runs (listing 2,390 archives on a contended
/// disk) to find them at a third of the bound, with the laps not reached.
pub(super) const RETIRE_ARCHIVE_BOUND_INTERVAL_MS: i64 = 30 * 60 * 1_000;

/// Whether the recovery-archive bound is due this run: none is recorded, or the last pass found the archives
/// over the bound, does not know their total (an archive it neither measured
/// nor had a usable earlier size of, or a failed listing; an absent pool
/// alone waits), removed some and left aged-out archives to remove when its budget ended, is at least
/// [`RETIRE_ARCHIVE_BOUND_INTERVAL_MS`] old, or the clock went back. A
/// `partial` pass that knows the total waits like a complete one: its
/// listing's cursor resumes at the interval.
pub(super) fn archive_bound_due(
    last: Option<super::super::archive_bound::LastArchiveBound>,
    now_ms: i64,
) -> bool {
    last.is_none_or(|last| {
        last.over_bound
            || !(last.total_known || last.only_pool_absent)
            || last.eviction_unfinished
            || now_ms < last.observed_at_ms
            || now_ms - last.observed_at_ms >= RETIRE_ARCHIVE_BOUND_INTERVAL_MS
    })
}

/// How long the open sessions' paths may take to resolve, from the start
/// of a lane of `window`: all of it but the closed lap's floor, and never
/// less than a third. A resolution that runs out keeps nothing, so a fixed
/// third threw away 80 s and 63 s of resolution on the busiest repository
/// (683 open checkouts, 60 s allowed) and left the closed lap unreached.
pub(super) fn open_paths_allowance(
    window: std::time::Duration,
    closed_floor: std::time::Duration,
) -> std::time::Duration {
    window.saturating_sub(closed_floor).max(window / 3)
}

/// Whether the closed lap runs before the strip passes: while at least
/// [`RETIRE_LAP_BACKLOG_AT`] closed checkouts wait. Retiring a closed
/// checkout removes its regenerable directories with it, and on the busiest
/// repository 7 of 334 closed checkouts still had any to strip, while the
/// strip passes used 38 s of the window before the lap.
pub(super) fn closed_lap_first(closed_folders: usize) -> bool {
    closed_folders >= RETIRE_LAP_BACKLOG_AT
}
