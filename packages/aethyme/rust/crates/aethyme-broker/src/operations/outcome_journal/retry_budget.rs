//! The retry budget of outcome records.

use super::*;

/// Shorten the retry budget on this thread, for tests that hold the database
/// locked past it. Recording runs on the caller's thread.
#[cfg(test)]
pub(crate) fn set_record_retry_budget_for_test(budget: Option<Duration>) {
    RECORD_RETRY_BUDGET_OVERRIDE.with(|cell| cell.set(budget));
}

pub(super) fn record_retry_budget() -> Duration {
    #[cfg(test)]
    if let Some(budget) = RECORD_RETRY_BUDGET_OVERRIDE.with(std::cell::Cell::get) {
        return budget;
    }
    RECORD_RETRY_BUDGET
}
