//! The host deleter pin and the retirement share.

use super::*;

impl Broker {
    /// Run `lane` with the host deleter slot pinned for its whole length:
    /// the lane deletes through paths that have no per-deletion gate (Git
    /// checkout removal inside session retirement, checkout archives, the
    /// requested checkout cleanup). `None` when another repository's worker
    /// kept the slot through the pin's bounded wait; the caller defers the
    /// lane with its request durable. Taken with no GC lock held, and the
    /// lane takes its GC lock under the pin: the same order as a
    /// whole-checkout removal, whose GC lock is taken before the slot,
    /// never conflicts, because a pin waits only a bounded time and no
    /// worker waits for another repository's GC lock.
    pub(in super::super) fn with_host_deleter_pin<T>(
        &mut self,
        lane: impl FnOnce(&mut Self) -> Result<T, BrokerOpError>,
    ) -> Result<Option<T>, BrokerOpError> {
        let Some(pin) = unattended_pacing::pin_host_deleter_slot() else {
            crate::phase_telemetry::add("artifact_worker_host_slot_pin_busy", Duration::ZERO);
            return Ok(None);
        };
        let result = lane(self);
        drop(pin);
        result.map(Some)
    }

    /// The worker run's retirement share: up to
    /// [`SESSION_RETIREMENT_WORKER_RUN_BUDGET`] and never less than the
    /// reserve ([`worker_retirement_run_budget`]). Closing a session deletes
    /// nothing (the missing-checkout lane only records rows), so the share
    /// takes no host deleter slot: another repository's deleting worker no
    /// longer puts it off.
    pub(in super::super) fn run_worker_retirement_share(
        &mut self,
        request_generation: i64,
        worker_started: Instant,
    ) -> Result<(), BrokerOpError> {
        let remaining = ARTIFACT_SWEEP_WORKER_MAX_DURATION.saturating_sub(worker_started.elapsed());
        let run_budget = worker_retirement_run_budget(remaining);
        crate::phase_telemetry::value("artifact_worker_retirement_share_budget", run_budget);
        if remaining < SESSION_RETIREMENT_WORKER_RESERVE {
            // Removal overran the run: retirement still gets its reserve.
            crate::phase_telemetry::add(
                "artifact_worker_retirement_share_reserve_used",
                Duration::ZERO,
            );
        }
        let started = Instant::now();
        self.run_session_retirement_recovery_worker_loop_isolated(
            request_generation,
            Some(SESSION_RETIREMENT_WORKER_MAX_PASSES),
            Some(run_budget),
        )?;
        crate::phase_telemetry::add("artifact_worker_retirement_share_used", started.elapsed());
        Ok(())
    }
}
