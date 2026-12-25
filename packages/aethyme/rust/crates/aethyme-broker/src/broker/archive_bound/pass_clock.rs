//! The clock a bound pass reads.

#[cfg(test)]
use super::*;

pub(super) fn pass_now_ms() -> i64 {
    crate::clock::epoch_ms().saturating_add(clock_skew_ms())
}

#[cfg(test)]
fn clock_skew_ms() -> i64 {
    CLOCK_SKEW_MS_FOR_TEST.with(std::cell::Cell::get)
}

#[cfg(not(test))]
fn clock_skew_ms() -> i64 {
    0
}
