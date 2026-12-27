//! Where a catalogue read went. The store sits below the crates that record
//! spans, so it keeps fixed-name totals for its caller to collect.
use std::cell::RefCell;
use std::time::{Duration, Instant};

thread_local! {
    static SPENT: RefCell<Vec<(&'static str, Duration)>> = const { RefCell::new(Vec::new()) };
}

/// Run `work`, adding its time to the total for `name`.
pub(super) fn timed<T>(name: &'static str, work: impl FnOnce() -> T) -> T {
    let started = Instant::now();
    let out = work();
    let elapsed = started.elapsed();
    SPENT.with_borrow_mut(|spent| match spent.iter_mut().find(|(n, _)| *n == name) {
        Some((_, total)) => *total += elapsed,
        None => spent.push((name, elapsed)),
    });
    out
}

/// Drain this thread's totals.
pub fn take_timings() -> Vec<(&'static str, Duration)> {
    SPENT.take()
}
