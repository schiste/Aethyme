//! The time budget for preparing a lease claim.

use super::*;

pub(super) fn lease_claim_preparation_budget_ms_from(value: Option<&str>) -> u64 {
    value
        .and_then(|value| value.trim().parse::<u64>().ok())
        .filter(|budget| *budget > 0)
        .map_or(DEFAULT_LEASE_CLAIM_PREPARATION_BUDGET_MS, |budget| {
            budget.min(DEFAULT_LEASE_CLAIM_PREPARATION_BUDGET_MS)
        })
}

pub(super) fn lease_claim_preparation_budget_ms() -> u64 {
    lease_claim_preparation_budget_ms_from(
        std::env::var(LEASE_CLAIM_PREPARATION_BUDGET_ENV)
            .ok()
            .as_deref(),
    )
}

impl LeaseClaimPreparation {
    pub(super) fn start(budget_ms: u64) -> Self {
        Self {
            deadline: std::time::Instant::now() + std::time::Duration::from_millis(budget_ms),
            budget_ms,
            git_timeout_generation: crate::git::git_timeout_generation(),
        }
    }

    pub(super) fn check(&self) -> Result<(), BrokerOpError> {
        if std::time::Instant::now() >= self.deadline
            || crate::git::git_timeout_generation() != self.git_timeout_generation
        {
            return Err(BrokerOpError::LeaseClaimPreparationTimedOut {
                budget_ms: self.budget_ms,
            });
        }
        Ok(())
    }
}
