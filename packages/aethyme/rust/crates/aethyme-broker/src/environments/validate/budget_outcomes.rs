//! Checks on budget outcome settings.

use super::Collector;
use crate::environments::spec::EnvironmentsFile;

/// `[budgets.outcomes]`: at least one window, and a failure rate that is a
/// percentage.
pub(super) fn validate_budget_outcomes(c: &mut Collector<'_>, file: &EnvironmentsFile) {
    let Some(outcomes) = &file.budgets.outcomes else {
        return;
    };
    if outcomes.windows == 0 {
        c.push(
            "invalid_budget",
            None,
            None,
            Some("budgets.outcomes.windows"),
            "windows must be at least 1",
            "e.g. [budgets.outcomes] windows = 3",
        );
    }
    if outcomes
        .failure_rate_pct
        .is_some_and(|pct| pct == 0 || pct > 100)
    {
        c.push(
            "invalid_budget",
            None,
            None,
            Some("budgets.outcomes.failure_rate_pct"),
            "failure_rate_pct must be between 1 and 100",
            "e.g. [budgets.outcomes] failure_rate_pct = 50",
        );
    }
    if outcomes.labels.iter().any(|l| l.trim().is_empty()) {
        c.push(
            "invalid_budget",
            None,
            None,
            Some("budgets.outcomes.labels"),
            "labels must be non-empty",
            "e.g. [budgets.outcomes] labels = [\"environments\"]",
        );
    }
}
