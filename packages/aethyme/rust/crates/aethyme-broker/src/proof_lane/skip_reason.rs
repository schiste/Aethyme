//! Why a changed symbol is not a proof target.

use serde::Serialize;

/// Why a symbol is not a target.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SkipReason {
    NotInRiskScope,
    NotCallable,
    FreshProved,
    FreshRefuted,
    BudgetPr,
    BudgetDayRuns,
    BudgetDayTokens,
    UnavailableUnits,
    RemovedAtHead,
}

impl SkipReason {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::NotInRiskScope => "not_in_risk_scope",
            Self::NotCallable => "not_callable",
            Self::FreshProved => "fresh_proved",
            Self::FreshRefuted => "fresh_refuted",
            Self::BudgetPr => "budget_pr",
            Self::BudgetDayRuns => "budget_day_runs",
            Self::BudgetDayTokens => "budget_day_tokens",
            Self::UnavailableUnits => "unavailable_units",
            Self::RemovedAtHead => "removed_at_head",
        }
    }

    /// The `[proof.budget]` key behind a budget refusal.
    pub fn budget_key(self) -> Option<&'static str> {
        match self {
            Self::BudgetPr => Some("max_targets_per_pr"),
            Self::BudgetDayRuns => Some("max_runs_per_day"),
            Self::BudgetDayTokens => Some("max_tokens_per_day"),
            _ => None,
        }
    }
}
