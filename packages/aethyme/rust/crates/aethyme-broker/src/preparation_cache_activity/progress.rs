//! Recording progress of the current operation.

use super::*;

/// The open operation's progress so far.
pub(crate) fn observe(items_done: u64, bytes_observed: Option<u64>) {
    with_reporter(|reporter| {
        if let Some(open) = reporter.open.as_mut() {
            open.record.items_done = items_done;
            if bytes_observed.is_some() {
                open.record.bytes_observed = bytes_observed;
            }
        }
    });
}

/// How the open operation ended (see [`PreparationCacheOperationSummary::outcome`]).
pub(crate) fn set_outcome(outcome: &'static str) {
    with_reporter(|reporter| {
        if let Some(open) = reporter.open.as_mut() {
            open.outcome = Some(outcome);
        }
    });
}

/// The most recent operation of this kind, open or closed, as a summary.
pub(crate) fn last_operation(
    operation: PreparationCacheOperation,
) -> Option<PreparationCacheOperationSummary> {
    with_reporter(|reporter| {
        if let Some(open) = reporter
            .open
            .as_ref()
            .filter(|open| open.record.operation == operation)
        {
            return Some(open.summary());
        }
        reporter
            .summaries
            .iter()
            .rev()
            .find(|summary| summary.operation == operation)
            .cloned()
    })
    .flatten()
}

/// Print and rewrite the record when the interval has passed. Cheap enough
/// to call before every filesystem mutation.
pub(crate) fn tick() {
    with_reporter(|reporter| reporter.tick(Instant::now()));
}
