//! Running removal slices.

use super::*;

impl Broker {
    /// [`Self::run_capacity_removal_slice_with`] for the worker: a failure
    /// other than the database's is recorded in the worker status and never
    /// stops the run's other lanes. Returns the slice's summary, `None` when
    /// no slice ran or it failed.
    pub(in super::super) fn run_capacity_removal_slice_isolated(
        &mut self,
        worker_started: Instant,
        limits: CapacitySliceLimits,
        continuation: bool,
    ) -> Result<Option<CapacitySliceSummary>, BrokerOpError> {
        match self.run_capacity_removal_slice_inner(worker_started, limits, continuation) {
            Ok((_, summary)) => Ok(summary),
            Err(error) if matches!(error, BrokerOpError::Store(_)) => Err(error),
            Err(error) => {
                crate::phase_telemetry::add(
                    "artifact_worker_capacity_removal_failed",
                    Duration::ZERO,
                );
                self.write_artifact_sweep_worker_status(&format!(
                    "capacity_removal_failed: {error}"
                ))?;
                Ok(None)
            }
        }
    }

    /// The worker run's checkout removal slices, within `allowance` of the
    /// run: one slice, then more back to back while each stops with the
    /// steady lap unfinished and nothing blocking
    /// ([`steady_slice_may_continue`]) and at least two minimum slices of
    /// the allowance remain. Each slice's budget is the rest of the
    /// allowance at most; between slices the GC lock stays free for a
    /// waiting command's poll. Returns the time the slices used.
    pub(crate) fn run_capacity_removal_slices(
        &mut self,
        worker_started: Instant,
        allowance: Duration,
        limits: CapacitySliceLimits,
    ) -> Result<Duration, BrokerOpError> {
        let started = Instant::now();
        let mut continuation = false;
        loop {
            let left = allowance.saturating_sub(started.elapsed());
            let slice_limits = CapacitySliceLimits {
                budget: limits.budget.min(left),
                ..limits
            };
            let summary = self.run_capacity_removal_slice_isolated(
                worker_started,
                slice_limits,
                continuation,
            )?;
            let left = allowance.saturating_sub(started.elapsed());
            let run_left = ARTIFACT_SWEEP_WORKER_MAX_DURATION
                .saturating_sub(worker_started.elapsed())
                .saturating_sub(SESSION_RETIREMENT_WORKER_RESERVE);
            let room = ARTIFACT_WORKER_CAPACITY_REMOVAL_MIN_SLICE.saturating_mul(2);
            if !summary.is_some_and(|summary| steady_slice_may_continue(&summary))
                || left < room
                || run_left < room
            {
                break;
            }
            crate::phase_telemetry::add(
                "artifact_worker_capacity_removal_continued",
                Duration::ZERO,
            );
            std::thread::sleep(ARTIFACT_WORKER_GC_LOCK_YIELD);
            #[cfg(test)]
            if HARD_RETRY_BETWEEN_SLICES.with(std::cell::Cell::get) {
                self.defer_steady_removal(ARTIFACT_WORKER_CAPACITY_REMOVAL_LOCK_BUSY_RETRY_MS)?;
            }
            continuation = true;
        }
        Ok(started.elapsed())
    }
}
