//! A single foreground tick's provider work budget. No timers or background work.

use crate::{
    GithubCliPullRequestWatchProvider, GithubCliRepositoryWatchProvider, PullRequestSnapshot,
    PullRequestWatchError, PullRequestWatchProvider, PullRequestWatchRequest,
    RepositoryPullRequest, RepositoryWatchProvider,
};
use serde::Serialize;
use std::cell::Cell;
use std::time::{Duration, Instant};

mod claims;

const TICK_DEADLINE: Duration = Duration::from_secs(30);

const CALL_DEADLINE: Duration = Duration::from_secs(3);

const CALLS_PER_PHASE: usize = 4;

#[derive(Clone, Copy)]
pub(crate) enum Phase {
    PullRequests,
    Repositories,
}

pub(crate) struct WatchTickBudget {
    started: Instant,
    pr_calls: Cell<usize>,
    repository_calls: Cell<usize>,
    refusals: Cell<usize>,
}

#[derive(Serialize)]
pub(crate) struct Report {
    pub schema_version: u32,
    pub calls: usize,
    pub max_calls: usize,
    pub max_calls_per_phase: usize,
    pub deadline_ms: u64,
    pub deferred_calls: usize,
}

impl WatchTickBudget {
    pub(crate) fn new() -> Self {
        Self {
            started: Instant::now(),
            pr_calls: Cell::new(0),
            repository_calls: Cell::new(0),
            refusals: Cell::new(0),
        }
    }

    pub(crate) fn provider(&self, phase: Phase) -> BudgetedProvider<'_> {
        BudgetedProvider {
            budget: self,
            phase,
        }
    }
}

pub(crate) struct BudgetedProvider<'a> {
    budget: &'a WatchTickBudget,
    phase: Phase,
}

impl PullRequestWatchProvider for BudgetedProvider<'_> {
    fn inspect(
        &self,
        request: &PullRequestWatchRequest,
    ) -> Result<PullRequestSnapshot, PullRequestWatchError> {
        let deadline = self.budget.claim(self.phase)?;
        GithubCliPullRequestWatchProvider::inspect_with_deadline(request, deadline)
    }
}

impl RepositoryWatchProvider for BudgetedProvider<'_> {
    fn list_open(
        &self,
        repository: &str,
        limit: usize,
    ) -> Result<Vec<RepositoryPullRequest>, PullRequestWatchError> {
        let deadline = self.budget.claim(self.phase)?;
        GithubCliRepositoryWatchProvider::list_with_deadline(repository, limit, deadline)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_phase_has_reserved_capacity_and_refusal_never_charges_a_call() {
        let budget = WatchTickBudget::new();
        for _ in 0..CALLS_PER_PHASE {
            assert_eq!(
                budget
                    .claim_at(Phase::PullRequests, Duration::ZERO)
                    .unwrap(),
                CALL_DEADLINE
            );
        }
        assert!(matches!(
            budget.claim_at(Phase::PullRequests, Duration::ZERO),
            Err(PullRequestWatchError::TickBudgetExhausted)
        ));
        // A busy PR inventory cannot consume the repository phase's allowance.
        for _ in 0..CALLS_PER_PHASE {
            assert!(budget.claim_at(Phase::Repositories, Duration::ZERO).is_ok());
        }
        assert!(
            budget
                .claim_at(Phase::Repositories, Duration::ZERO)
                .is_err()
        );
        let report = budget.report();
        assert_eq!(report.calls, 8);
        assert_eq!(report.deferred_calls, 2);
    }

    #[test]
    fn shared_deadline_clamps_the_final_call_and_blocks_both_phases() {
        let budget = WatchTickBudget::new();
        assert_eq!(
            budget
                .claim_at(Phase::PullRequests, Duration::from_millis(29_950))
                .unwrap(),
            Duration::from_millis(50)
        );
        for phase in [Phase::PullRequests, Phase::Repositories] {
            assert!(matches!(
                budget.claim_at(phase, TICK_DEADLINE),
                Err(PullRequestWatchError::TickBudgetExhausted)
            ));
        }
        assert_eq!(budget.report().calls, 1);
    }
}
