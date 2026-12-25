//! When to retry a blocked slice.

use super::*;

/// The retry after a slice pressure kept from selection: ten minutes for
/// memory, a minute for load alone.
pub(in super::super) fn pressure_blocked_retry_ms(blocked_by: SliceBlockedBy) -> i64 {
    match blocked_by {
        SliceBlockedBy::Memory => ARTIFACT_WORKER_CAPACITY_REMOVAL_PRESSURE_RETRY_MS,
        SliceBlockedBy::Load => ARTIFACT_WORKER_LOAD_BLOCKED_RETRY_MS,
    }
}

/// Consecutive slices that ran out of time before selection, or whose
/// inventory stayed unavailable without progress.
pub(in super::super) const ARTIFACT_WORKER_CAPACITY_REMOVAL_OUT_OF_TIME_STREAK_KEY: &str =
    "gc.artifact_sweep.capacity_removal_out_of_time_streak";

/// The wait after the `streak`-th consecutive slice that never reached
/// selection: 1, 2, 4, 8 minutes, then the ten-minute back-off.
pub(in super::super) fn out_of_time_retry_ms(streak: u32) -> i64 {
    let doublings = streak.saturating_sub(1).min(4);
    (ARTIFACT_WORKER_CAPACITY_REMOVAL_LAP_RETRY_MS << doublings)
        .min(ARTIFACT_WORKER_CAPACITY_REMOVAL_RETRY_MS)
}

/// Removals one slice makes at most, each followed by its pacer charge. The
/// slice budget bounds it first (about four 22,000-entry checkouts in 120 s
/// at the default rate); the cap bounds a slice of small checkouts.
pub(in super::super) const ARTIFACT_WORKER_CAPACITY_REMOVALS_PER_SLICE: usize = 12;

pub(in super::super) const ARTIFACT_WORKER_CAPACITY_REMOVAL_RETRY_AFTER_KEY: &str =
    "gc.artifact_sweep.capacity_removal_retry_after_ms";
