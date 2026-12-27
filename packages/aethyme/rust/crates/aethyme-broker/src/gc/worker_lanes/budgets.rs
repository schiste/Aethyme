//! Time budgets of the cache and checkout lanes.

use super::*;

/// The deadline budget of one cache pass: what is left of the cache lane,
/// at most one slice, so the pass releases the GC lock in time.
pub(in super::super) fn artifact_worker_cache_pass_budget(remaining: Option<Duration>) -> Duration {
    remaining.map_or(ARTIFACT_WORKER_CACHE_PASS_SLICE, |remaining| {
        remaining.min(ARTIFACT_WORKER_CACHE_PASS_SLICE)
    })
}

/// Cache work yields this part of the singleton worker's total budget to an
/// independently requested whole-checkout cleanup pass.
pub(in super::super) const AUTO_CHECKOUT_CLEANUP_WORKER_RESERVE: Duration = Duration::from_secs(60);

/// The detached worker gives an opt-in compact archive its own admission
/// window. Foreground sweeps never archive checkout content.
pub(in super::super) const AUTO_COMPACT_CHECKOUT_WORKER_RESERVE: Duration = Duration::from_secs(90);

/// An archive may start with less than its nominal lane reservation, but it
/// still needs the full cleanup helper minimum after fresh index work.
pub(in super::super) const AUTO_COMPACT_CHECKOUT_WORKER_ADMISSION_MINIMUM: Duration =
    crate::auto_cleanup::AUTO_COMPACTION_MIN_BUDGET;

pub(in super::super) const AUTO_COMPACT_CHECKOUT_RETRY_MS: i64 = 10 * 60_000;

pub(in super::super) const AUTO_COMPACT_BACKFILL_RETRY_MS: i64 = 60_000;

pub(in super::super) const AUTO_COMPACT_CHECKOUT_BATCH_SIZE: usize = 8;

pub(in super::super) const AUTO_COMPACT_BACKFILL_PAGE_SIZE: usize = 32;

/// The compaction lane reuses a complete cleanup cohort index and rewinds a
/// full filesystem re-verification lap at most this often, so path changes
/// SQLite does not see (a retargeted symlink, a remount) are still picked up.
/// Removal never depends on this: it re-audits every alias under the
/// lifecycle claim.
pub(in super::super) const CLEANUP_COHORT_FULL_LAP_INTERVAL: Duration =
    Duration::from_secs(6 * 60 * 60);
