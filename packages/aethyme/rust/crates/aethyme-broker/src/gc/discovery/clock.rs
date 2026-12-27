//! Timestamps and size estimates.

use super::*;

pub(in super::super) fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis() as i64)
        .unwrap_or(0)
}

pub(crate) fn cutoff(now: i64, days: u32) -> i64 {
    now.saturating_sub(i64::from(days).saturating_mul(MILLIS_PER_DAY))
}

/// Floor an exact timestamp to midnight UTC, so every age-based decision in a
/// new plan remains stable for the rest of that UTC day. This is deliberately
/// separate from `evaluated_at`, which remains the actual observation time.
pub(crate) fn utc_day_floor_ms(timestamp_ms: i64) -> i64 {
    timestamp_ms
        .div_euclid(MILLIS_PER_DAY)
        .saturating_mul(MILLIS_PER_DAY)
}

pub(in super::super) fn sum_inode_estimates(
    values: impl IntoIterator<Item = Option<u64>>,
) -> Option<u64> {
    values.into_iter().try_fold(0_u64, |total, estimate| {
        estimate.map(|inodes| total.saturating_add(inodes))
    })
}
