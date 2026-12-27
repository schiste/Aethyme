//! The hook that stops a pass part way through its removals.

#[cfg(test)]
use super::*;

#[cfg(test)]
pub(super) fn eviction_stopped_for_test(evicted: usize) -> bool {
    REMOVALS_LEFT_FOR_TEST.with(|stop| stop.get().is_some_and(|stop| evicted >= stop))
}

#[cfg(not(test))]
pub(super) fn eviction_stopped_for_test(_evicted: usize) -> bool {
    false
}
