//! Elapsed time and the backoff after a refused strip.

use super::*;

/// The retry delay after `failures` consecutive transient keeps: 5 minutes,
/// doubling, at most 4 hours.
pub(crate) fn strip_backoff_delay_ms(failures: u32) -> i64 {
    let doublings = failures.saturating_sub(1).min(20);
    STRIP_BACKOFF_BASE_MS
        .saturating_mul(1_i64 << doublings)
        .min(STRIP_BACKOFF_MAX_MS)
}

pub(in super::super) fn elapsed_ms(started: Instant) -> u64 {
    u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX)
}
