//! The admission deadline of an operation.

use super::*;

/// The wall-clock bound on everything an admission does before it holds the
/// repository lane.
///
/// `--queue-timeout` reads as a bound on the command returning, and that is how
/// callers use it. It bounded only the `flock`, while the preparation in front
/// of that lock -- remote resolution, a pre-push dry run that contacts the
/// network -- carried no deadline at all. A wedged remote therefore hung both
/// `--queue-timeout 60` and `--no-wait` (#219).
///
/// The budget is shared, not per-stage: whatever preparation spends is taken
/// out of what the lock may wait. Otherwise a 60 second request could still
/// park for 120.
#[derive(Debug, Clone, Copy)]
pub(super) struct AdmissionDeadline {
    pub(super) started: std::time::Instant,
    pub(super) at: Option<std::time::Instant>,
    pub(super) budget: Option<std::time::Duration>,
}

impl AdmissionDeadline {
    pub(super) fn start(queue_wait: QueueWait) -> Self {
        let budget = match queue_wait {
            // Waiting forever is a deliberate choice; honour it rather than
            // inventing a bound the caller did not ask for.
            QueueWait::Forever => None,
            QueueWait::Refuse => Some(NO_WAIT_ADMISSION_BUDGET),
            QueueWait::Seconds(seconds) => Some(std::time::Duration::from_secs(seconds)),
        };
        Self::start_with_budget(budget)
    }

    /// A deadline of exactly `budget` from now; `None` is unbounded.
    pub(super) fn start_with_budget(budget: Option<std::time::Duration>) -> Self {
        let started = std::time::Instant::now();
        Self {
            started,
            at: budget.map(|budget| started + budget),
            budget,
        }
    }

    /// Bound a read its caller left unbounded. A read never queues for the
    /// lock, so "wait forever" could only mean "wait forever on the provider"
    /// (#555). Writes keep exactly the wait their caller chose. Long reads
    /// skip only the automatic default; caller-selected bounds still apply.
    pub(super) fn bounded_for(
        self,
        effect: OperationEffect,
        long_running: bool,
        provider: OperationProvider,
    ) -> Self {
        if effect != OperationEffect::Read || long_running || self.budget.is_some() {
            return self;
        }
        let budget = read_operation_budget(provider);
        Self {
            started: self.started,
            at: Some(self.started + budget),
            budget: Some(budget),
        }
    }

    pub(super) fn elapsed_ms(&self) -> u64 {
        u64::try_from(self.started.elapsed().as_millis()).unwrap_or(u64::MAX)
    }
}
