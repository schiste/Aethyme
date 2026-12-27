//! Announcing the operation that is starting.

use super::*;

/// The cache lease was granted now.
pub(crate) fn lease_acquired() {
    with_reporter(|reporter| {
        reporter.lease_acquired = Some(Instant::now());
        reporter.lease_acquired_at_ms = Some(now_ms());
        if let Some(open) = reporter.open.as_mut() {
            open.record.lease_acquired_at_ms = reporter.lease_acquired_at_ms;
        }
    });
}

/// Start `operation`, closing the one before. An announced operation prints
/// one line per interval while it runs; an unannounced one (a wait, or a
/// repository step, which prints its own output) only keeps the record.
pub(crate) fn enter(operation: PreparationCacheOperation, detail: Option<String>, announce: bool) {
    with_reporter(|reporter| reporter.enter(operation, detail, announce));
}

/// Print the open operation's line now and announce it from here on: for
/// work known to be long as soon as it is found, such as draining a retired
/// store, so the first line does not wait for the interval.
pub(crate) fn announce_now() {
    with_reporter(|reporter| {
        if let Some(open) = reporter.open.as_mut() {
            open.announce = true;
            reporter.emit(Instant::now(), true);
        }
    });
}

/// What the open operation expects to process.
pub(crate) fn set_total(total: u64, lower_bound: bool) {
    with_reporter(|reporter| {
        if let Some(open) = reporter.open.as_mut() {
            open.record.items_total = Some(total);
            open.record.items_total_is_lower_bound = lower_bound;
        }
    });
}
