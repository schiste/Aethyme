//! Whether the lanes are open, and the cache lane's duration.

use super::*;

#[cfg(test)]
pub(in super::super) fn worker_lane_gates_open_for_test() -> bool {
    WORKER_LANE_GATES_OPEN_FOR_TEST.with(std::cell::Cell::get)
}

#[cfg(not(test))]
pub(in super::super) fn worker_lane_gates_open_for_test() -> bool {
    false
}

/// What remains of the post-boot hold now, if any.
pub(in super::super) fn artifact_worker_post_boot_hold_now() -> Option<Duration> {
    post_boot_hold_remaining(
        host_uptime(),
        artifact_worker_post_boot_hold(
            std::env::var(ARTIFACT_WORKER_POST_BOOT_HOLD_ENV)
                .ok()
                .as_deref(),
        ),
    )
}

pub(in super::super) fn artifact_worker_cache_lane_duration(
    checkout_cleanup_due: bool,
    compact_checkout_due: bool,
    session_retirement_due: bool,
) -> Duration {
    let mut reserve = Duration::ZERO;
    if checkout_cleanup_due {
        reserve = reserve.saturating_add(AUTO_CHECKOUT_CLEANUP_WORKER_RESERVE);
    }
    // Always keep one retirement tranche after the cache lane for requests
    // that arrive while this singleton worker is busy. When retirement is
    // already due, keep a second tranche for the pre-cache pass.
    reserve = reserve.saturating_add(SESSION_RETIREMENT_WORKER_RESERVE);
    if session_retirement_due {
        reserve = reserve.saturating_add(SESSION_RETIREMENT_WORKER_RESERVE);
    }
    if compact_checkout_due {
        reserve = reserve.saturating_add(AUTO_COMPACT_CHECKOUT_WORKER_RESERVE);
    }
    ARTIFACT_SWEEP_WORKER_MAX_DURATION.saturating_sub(reserve)
}
