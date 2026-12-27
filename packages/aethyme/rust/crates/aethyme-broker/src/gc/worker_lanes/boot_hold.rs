//! Holding heavy work after a boot.

use super::*;

/// Whether `interval` ms have passed since `at`. A time in the future (the
/// clock stepped back) counts as elapsed, so it never holds a retry or a
/// re-verification off for longer than the interval.
pub(in super::super) fn interval_elapsed(at: i64, now: i64, interval: i64) -> bool {
    at > now || now.saturating_sub(at) >= interval
}

pub(in super::super) fn cleanup_cohort_full_lap_interval_ms() -> i64 {
    i64::try_from(CLEANUP_COHORT_FULL_LAP_INTERVAL.as_millis()).unwrap_or(i64::MAX)
}

/// The detached worker's heavy lanes are not due this soon after boot.
pub(in super::super) const ARTIFACT_WORKER_POST_BOOT_HOLD: Duration = Duration::from_secs(10 * 60);

/// Shortens [`ARTIFACT_WORKER_POST_BOOT_HOLD`] to this many milliseconds; it
/// can never lengthen it. `0` turns the hold off.
pub(in super::super) const ARTIFACT_WORKER_POST_BOOT_HOLD_ENV: &str =
    "AETHYME_ARTIFACT_WORKER_POST_BOOT_HOLD_MS";

#[cfg(test)]
thread_local! {
    /// Test seam: the host uptime the post-boot hold sees. Unset, tests see
    /// no uptime and so no hold, whenever the test machine booted.
    pub(in super::super) static POST_BOOT_UPTIME_FOR_TEST: std::cell::Cell<Option<Duration>> =
        const { std::cell::Cell::new(None) };
}

/// The post-boot hold: the default, or shorter when `value` (the
/// environment override) names fewer milliseconds.
pub(in super::super) fn artifact_worker_post_boot_hold(value: Option<&str>) -> Duration {
    value
        .and_then(|value| value.trim().parse::<u64>().ok())
        .map(Duration::from_millis)
        .map_or(ARTIFACT_WORKER_POST_BOOT_HOLD, |hold| {
            hold.min(ARTIFACT_WORKER_POST_BOOT_HOLD)
        })
}

/// What is left of `hold` after `uptime`; `None` when the hold is over or
/// the uptime is unknown (an unsupported platform skips the hold).
pub(in super::super) fn post_boot_hold_remaining(
    uptime: Option<Duration>,
    hold: Duration,
) -> Option<Duration> {
    hold.checked_sub(uptime?)
        .filter(|remaining| !remaining.is_zero())
}
