//! Test entry points to one slice.

use super::*;

impl Broker {
    /// One bounded closed-checkout removal slice of the detached worker.
    /// With registered checkouts at three quarters of the limit it runs
    /// with [`CapacitySliceLimits`] as given (trigger `pressure`); otherwise
    /// it is the steady removal of landed checkouts (trigger `steady`): the
    /// priority lane and a short stretch of the lap, within the steady
    /// allowance, and the same proofs. The worker already runs at
    /// background priority. The slice first takes a host-wide judging
    /// permit (ending with a short retry when all are taken); it takes the
    /// host's single-deleter slot only right before Git removes a checkout
    /// (`host_deleter_busy` when another worker keeps it through the
    /// bounded wait) and gives it back after that removal's charge. Before each pass it yields to a foreground
    /// command waiting for the GC lock and checks pressure on the unattended
    /// pacer: memory pressure is waited out and stops the slice when it
    /// outlasts the pacer's pause budget (`memory_backoff`); load (or Linux
    /// I/O pressure) is waited for at most `LOAD_GATE_WAIT`, after which the
    /// pass runs anyway and the slice makes at most
    /// `ARTIFACT_WORKER_LOAD_THROTTLED_REMOVALS` removal (`load_throttled`),
    /// with the next slice at the normal cadence but no sooner than
    /// `ARTIFACT_WORKER_LOAD_THROTTLE_GAP_MS`. Each pass removes at most one
    /// checkout; selection, and revalidation between its steps, honor
    /// `ARTIFACT_WORKER_CAPACITY_REMOVAL_PASS_BUDGET`, while a revalidation
    /// step already running (lease and gate checks, the cleanliness walk)
    /// and Git's removal of the one checkout a pass started run to the end.
    /// After each removal the slice waits out what Git deleted on the pacer
    /// with no GC lock or lifecycle claim held. Between passes it keeps the
    /// GC lock free long enough for a waiting command's poll, and at least
    /// as long as the last pass held it when Git deleted in that pass.
    /// Returns the slice's combined report, `None` when no removal pass ran.
    #[cfg(test)]
    pub(crate) fn run_capacity_removal_slice(
        &mut self,
        worker_started: Instant,
    ) -> Result<Option<crate::AutoCleanupReport>, BrokerOpError> {
        self.run_capacity_removal_slice_with(worker_started, CapacitySliceLimits::WORKER)
    }

    /// The capacity removal slice described on `run_capacity_removal_slice`,
    /// with explicit limits (the worker passes [`CapacitySliceLimits::WORKER`]
    /// within its run allowance).
    #[cfg(test)]
    pub(crate) fn run_capacity_removal_slice_with(
        &mut self,
        worker_started: Instant,
        limits: CapacitySliceLimits,
    ) -> Result<Option<crate::AutoCleanupReport>, BrokerOpError> {
        self.run_capacity_removal_slice_inner(worker_started, limits, false)
            .map(|(report, _)| report)
    }

    pub(in super::super) fn run_cleanup_after_cache_lane(
        &mut self,
        cache_lane_result: Result<(), BrokerOpError>,
        cleanup_lane: impl FnOnce(&mut Self) -> Result<(), BrokerOpError>,
    ) -> Result<(), BrokerOpError> {
        match cache_lane_result {
            Ok(()) => {}
            Err(error) if matches!(error, BrokerOpError::Store(_)) => return Err(error),
            Err(error) => {
                self.defer_artifact_sweep_worker(&format!("cache_lane_failed: {error}"))?
            }
        }
        cleanup_lane(self)
    }
}
