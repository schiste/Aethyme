//! Where an engine-dispatched command's time went.
//!
//! `explore`, `graph`, `task`, `query`, `facts` and `analyze` run in the
//! engine crate, which the broker depends on and not the reverse, so the
//! broker's span recorder is out of reach here. A span opened with [`span`]
//! adds its lifetime to a thread-local list instead; the router drains the
//! list with [`take`] and folds it into the command's `command-metrics.jsonl`
//! row. Spans are totals per name, not a partition, and only the thread that
//! opened them is counted.

pub mod coverage;
pub(crate) mod stored;

use std::cell::RefCell;
use std::time::{Duration, Instant};

thread_local! {
    static RECORDED: RefCell<Vec<(&'static str, Duration)>> = const { RefCell::new(Vec::new()) };
}

/// Adds its lifetime to the named span when dropped.
pub struct Span {
    name: &'static str,
    started: Instant,
}

impl Drop for Span {
    fn drop(&mut self) {
        let elapsed = self.started.elapsed();
        RECORDED.with(|recorded| recorded.borrow_mut().push((self.name, elapsed)));
    }
}

/// Time the enclosing scope as `name`. Name the operation, never an
/// argument: no paths, requests or repository names.
pub fn span(name: &'static str) -> Span {
    Span {
        name,
        started: Instant::now(),
    }
}

/// Drain this thread's recorded spans, oldest first.
pub fn take() -> Vec<(&'static str, Duration)> {
    RECORDED.with(|recorded| std::mem::take(&mut *recorded.borrow_mut()))
}

/// Snapshot the local counter without draining the command recorder.
pub(crate) fn completed_count() -> usize {
    RECORDED.with(|recorded| recorded.borrow().len())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spans_are_drained_once_in_order() {
        take();
        {
            let _outer = span("outer");
            drop(span("inner"));
        }
        let names: Vec<_> = take().into_iter().map(|(name, _)| name).collect();
        assert_eq!(names, ["inner", "outer"]);
        assert!(take().is_empty());
    }
}
