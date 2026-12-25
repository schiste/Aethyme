//! Whether a stored measurement still answers a budget check.

use super::*;

impl MeasurementOutcome {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::WithinBudget => "within_budget",
            Self::OverBudget => "over_budget",
            Self::WithinMargin => "within_margin",
        }
    }
}

impl SharedCacheMeasurement {
    pub(super) fn age_ms(&self, now: i64) -> i64 {
        now.saturating_sub(self.completed_at_ms)
    }

    pub(super) fn fresh(&self, now: i64) -> bool {
        (0..self.trusted_for_ms.max(MIN_TRUST_MS)).contains(&self.age_ms(now))
    }

    /// Whether this record answers the budget question for `budget`: complete
    /// and at or under it, or confirmed over it plus the margin.
    pub(super) fn decides(&self, budget: u64) -> bool {
        match self.outcome {
            MeasurementOutcome::WithinBudget => self.complete && self.bytes <= budget,
            MeasurementOutcome::OverBudget => {
                self.over_budget_confirmed && self.bytes > over_budget_threshold(budget)
            }
            MeasurementOutcome::WithinMargin => false,
        }
    }
}
