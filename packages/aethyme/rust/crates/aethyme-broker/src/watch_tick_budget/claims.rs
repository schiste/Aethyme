//! Claiming provider calls within a tick and reporting them.

use super::*;

impl WatchTickBudget {
    pub(super) fn claim(&self, phase: Phase) -> Result<Duration, PullRequestWatchError> {
        self.claim_at(phase, self.started.elapsed())
    }

    pub(super) fn claim_at(
        &self,
        phase: Phase,
        elapsed: Duration,
    ) -> Result<Duration, PullRequestWatchError> {
        let calls = match phase {
            Phase::PullRequests => &self.pr_calls,
            Phase::Repositories => &self.repository_calls,
        };
        let remaining = TICK_DEADLINE.saturating_sub(elapsed);
        if calls.get() >= CALLS_PER_PHASE || remaining.is_zero() {
            self.refusals.set(self.refusals.get().saturating_add(1));
            return Err(PullRequestWatchError::TickBudgetExhausted);
        }
        calls.set(calls.get() + 1);
        Ok(CALL_DEADLINE.min(remaining))
    }

    pub(crate) fn report(&self) -> Report {
        Report {
            schema_version: 1,
            calls: self.pr_calls.get() + self.repository_calls.get(),
            max_calls: CALLS_PER_PHASE * 2,
            max_calls_per_phase: CALLS_PER_PHASE,
            deadline_ms: TICK_DEADLINE.as_millis() as u64,
            deferred_calls: self.refusals.get(),
        }
    }
}
