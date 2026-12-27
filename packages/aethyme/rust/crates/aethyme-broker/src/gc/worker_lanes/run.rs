//! The worker run.

use super::*;

impl Broker {
    /// Execute the detached worker's bounded artifact and requested cleanup
    /// lanes. The artifact loop itself remains cache-only. Each lane retains
    /// its own request when a pass is incomplete and backs off after repeated
    /// no-progress passes so open files or concurrent writers cannot keep the
    /// background process alive forever. Checkout candidate discovery currently
    /// scans the full cohort before checking the pass deadline, so the reserved
    /// tranche is cooperative and can overrun on a large cohort; the durable
    /// cursor bounds proof progress after discovery, not discovery time.
    ///
    /// The shared preparation cache measurement reads and never deletes, so
    /// it runs last, after `release_worker_lock` has released this
    /// repository's worker lock: a long walk must not hold back the next
    /// deletion run. A second worker started meanwhile finds the request
    /// marked running and does not walk.
    pub(crate) fn run_artifact_sweep_recovery_worker(
        &mut self,
        release_worker_lock: impl FnOnce(),
    ) -> Result<(), BrokerOpError> {
        // For `broker status`: which `[cleanup]` source this run resolved.
        crate::cleanup_config::record_active(self.store_ref(), self.main_root());
        let _git_scope = crate::phase_telemetry::git_caller("maintenance");
        let worker_started = Instant::now();
        self.record_unattended_pass_triggers();
        let pass_start_fingerprint = self.pass_pacing_fingerprint();
        // The trash catch-up lane starts with the worker, as a process of
        // its own: the volume is usually idle early in a run, which is when
        // deletion is fast, and the other lanes take minutes. A separate
        // process because this worker's disk I/O is throttled (see
        // `lower_artifact_worker_priority`) and a thread cannot lift itself
        // out of a throttled process.
        let lane_started = self.start_checkout_trash_catchup_lane(worker_started, "worker_start");
        // Closed checkouts waiting: the retirement lane process judges them
        // continuously at normal disk priority, instead of this worker's
        // closed lap sharing its throttled 180 s window.
        {
            let _span = crate::phase_telemetry::span("artifact_worker_lane_launch");
            self.start_checkout_retirement_lane();
        }
        let result = self.run_artifact_sweep_recovery_worker_lanes();
        // Recorded before the lock goes back (a worker admitted at once finds
        // it) and before the measurement walk, which can last minutes and
        // would otherwise move the recorded end time past its own work.
        {
            let _span = crate::phase_telemetry::span("artifact_worker_pass_end_record");
            self.record_unattended_pass_end(pass_start_fingerprint);
        }
        release_worker_lock();
        if !lane_started {
            // Entries the lanes moved into the trash during this run.
            self.start_checkout_trash_catchup_lane(worker_started, "worker_end");
        }
        self.run_preparation_cache_measurement_worker_lane();
        // Recorded on every exit, including a busy host deleter, so status
        // shows why a run removed nothing; after the measurement, so its
        // pacer pauses are in the summary and the run's metric row.
        self.persist_unattended_pacing_summary();
        result
    }
}
