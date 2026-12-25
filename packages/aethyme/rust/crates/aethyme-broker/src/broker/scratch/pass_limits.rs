//! The limits of one scratch pass.

use super::*;

pub(super) fn lap_min_per_pass() -> usize {
    #[cfg(test)]
    if let Some(min) = LAP_MIN_PER_PASS_FOR_TEST.with(std::cell::Cell::get) {
        return min;
    }
    SCRATCH_LAP_MIN_PER_PASS
}

/// Records one pass measures at most (no cap outside tests: the budget
/// bounds it).
pub(super) fn measured_per_pass() -> usize {
    #[cfg(test)]
    if let Some(cap) = MEASURED_PER_PASS_FOR_TEST.with(std::cell::Cell::get) {
        return cap;
    }
    usize::MAX
}

/// A share of the classification with its own cap: never more than the
/// classification budget (so a test that sets that budget to zero sets
/// these too).
pub(super) fn share_budget(cap: Duration) -> Duration {
    classify_budget().min(cap)
}

pub(super) fn moves_per_phase() -> usize {
    #[cfg(test)]
    if let Some(limit) = MOVES_PER_PHASE_FOR_TEST.with(std::cell::Cell::get) {
        return limit;
    }
    MOVES_PER_PHASE
}
