//! The least time a rescue needs left before it starts.

use super::*;

#[cfg(test)]
thread_local! {
    static MIN_TIME_LEFT_FOR_TEST: std::cell::Cell<Option<Duration>> =
        const { std::cell::Cell::new(None) };
}

/// Override the least pass time left that starts a rescue, on this thread
/// (tests only), so the deferral does not depend on a real clock.
#[cfg(test)]
pub(crate) fn set_min_time_left_for_test(left: Option<Duration>) {
    MIN_TIME_LEFT_FOR_TEST.with(|cell| cell.set(left));
}

#[cfg(test)]
pub(super) fn min_time_left() -> Duration {
    MIN_TIME_LEFT_FOR_TEST.with(|cell| cell.get().unwrap_or(MIN_TIME_LEFT))
}

#[cfg(not(test))]
pub(super) const fn min_time_left() -> Duration {
    MIN_TIME_LEFT
}
