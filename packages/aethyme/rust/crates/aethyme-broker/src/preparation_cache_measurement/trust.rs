//! How long a measurement is trusted, and when one is over budget.

use super::*;

/// The early-stop and rotation threshold of a background decision.
pub(crate) fn over_budget_threshold(budget: u64) -> u64 {
    let margin = u128::from(budget) * u128::from(BACKGROUND_MARGIN_PERCENT) / 100;
    u64::try_from(u128::from(budget) + margin).unwrap_or(u64::MAX)
}

impl SharedCacheMeasurement {
    pub(super) fn same_store(&self, other: &Self) -> bool {
        self.repository == other.repository
            && self.cache_root_key == other.cache_root_key
            && self.root_identity == other.root_identity
            && self.store_identity == other.store_identity
    }
}

/// How long a within-budget result is trusted, and why.
pub(super) fn trust_for(
    previous: Option<&SharedCacheMeasurement>,
    current: &SharedCacheMeasurement,
) -> (i64, &'static str) {
    if current.outcome != MeasurementOutcome::WithinBudget {
        return (MIN_TRUST_MS, "not_within_budget");
    }
    let budget = current.budget_bytes;
    let headroom = budget.saturating_sub(current.bytes);
    if let Some(previous) = previous.filter(|previous| {
        previous.same_store(current)
            && previous.outcome == MeasurementOutcome::WithinBudget
            && previous.complete
            && previous.completed_at_ms < current.completed_at_ms
    }) {
        let elapsed = current.completed_at_ms - previous.completed_at_ms;
        let growth = current.bytes.saturating_sub(previous.bytes);
        if growth == 0 {
            return (MAX_TRUST_MS, "not_growing");
        }
        let until_budget =
            u128::from(headroom) * elapsed.unsigned_abs() as u128 / u128::from(growth);
        let until_budget = i64::try_from(until_budget).unwrap_or(i64::MAX);
        return (
            until_budget.clamp(MIN_TRUST_MS, MAX_TRUST_MS),
            "growth_rate",
        );
    }
    let used = u128::from(current.bytes) * 100;
    if used <= u128::from(budget) * 50 {
        (TRUST_AT_HALF_MS, "at_most_half_of_budget")
    } else if used <= u128::from(budget) * 80 {
        (TRUST_AT_80_PERCENT_MS, "at_most_80_percent_of_budget")
    } else {
        (MIN_TRUST_MS, "above_80_percent_of_budget")
    }
}
