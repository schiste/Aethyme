//! Resuming a journal left by an interrupted apply.

use super::*;

impl Broker {
    /// Continue only a GC plan that an operator already authorized, then run
    /// the autonomous artifact sweep.
    ///
    /// Startup resumes only a durable GC plan that an operator already
    /// authorized. Its bounded autonomous sweep may reclaim rebuildable
    /// artifacts and remove a closed checkout only when the existing policy
    /// and ownership proofs pass; it does not create cleanup authority.
    pub(crate) fn resume_gc_maintenance(&mut self) -> Result<Option<GcApplyReport>, BrokerOpError> {
        let continuation_worker = std::env::var_os(ARTIFACT_SWEEP_WORKER_ENV).is_some();
        if continuation_worker {
            // This process must not resume an operator-authorized GC journal.
            // It enters only the explicit artifact or whole-checkout request
            // lane after Broker::open returns.
            return Ok(None);
        }
        // Rotation publishes a durable witness before it changes the shared
        // cache store, then requests the detached worker. A crash between
        // those operations must not leave the retired store undiscoverable
        // until another preparation writer runs. This bounded, read-only
        // probe uses the Broker-captured cache root and only requests the
        // existing cache-only continuation; it is never deletion authority.
        {
            let _span = crate::phase_telemetry::span("open_gc_rotation_debt");
            crate::warn_unrecorded(
                "record preparation-cache rotation recovery request",
                self.request_recovery_for_rotation_debt(),
            );
        }
        let policy = {
            let _span = crate::phase_telemetry::span("open_gc_retention_policy");
            load_retention_policy(self.main_root())?
        };
        let resumed = self.resume_startup_gc_journal(Some(policy.startup_budget_ms))?;
        // A pending journal that backoff skipped leaves its remaining
        // candidates on disk while the sweep below runs. That is the state a
        // budget-limited resume already leaves: the sweep takes the GC lock
        // and re-proves every directory it removes, and each journal step
        // re-proves its own candidate when it runs, treating one that is
        // already gone as done.
        // The sweep only reclaims rebuildable caches, and this runs inside
        // broker open: its failure must not stop every command.
        {
            let _span = crate::phase_telemetry::span("open_gc_inline_sweep");
            crate::warn_unrecorded(
                "run bounded inline artifact sweep",
                self.sweep_artifacts_on_open(&policy),
            );
        }
        // Inline admission stays capped at 250 ms. The detached worker
        // continues cache recovery from its own request and whole-checkout
        // cleanup only from its separate deferral request.
        {
            let _span = crate::phase_telemetry::span("open_gc_worker_admission");
            crate::warn_unrecorded(
                "start artifact sweep continuation worker",
                self.admit_worker_after_open(),
            );
        }
        Ok(resumed)
    }

    /// Resume a confirmed GC journal without probing preparation-cache debt,
    /// sweeping artifacts, or admitting the detached maintenance worker.
    /// Explicit cleanup resolve uses this open-time path because it must keep
    /// normal writable-open recovery while avoiding unrelated cleanup work.
    pub(crate) fn resume_confirmed_gc_journal_only(
        &mut self,
    ) -> Result<Option<GcApplyReport>, BrokerOpError> {
        if std::env::var_os(ARTIFACT_SWEEP_WORKER_ENV).is_some() {
            // Worker processes have their own scoped continuation lane and
            // must not resume operator-authorized whole-repository journals.
            return Ok(None);
        }
        self.resume_startup_gc_journal(None)
    }

    pub(in super::super) fn resume_startup_gc_journal(
        &mut self,
        startup_budget_ms: Option<u64>,
    ) -> Result<Option<GcApplyReport>, BrokerOpError> {
        let _span = crate::phase_telemetry::span("open_gc_confirmed_journal");
        let journal_path = self.main_root().join(".aethyme/gc-journal.json");
        let Some(journal) = load_journal(&journal_path)? else {
            crate::warn_unrecorded(
                "clear the remembered GC journal resume failure",
                self.forget_gc_resume_failure(),
            );
            return Ok(None);
        };
        let budget_ms = match startup_budget_ms {
            Some(budget_ms) => budget_ms,
            None => {
                let _span = crate::phase_telemetry::span("open_gc_retention_policy");
                load_retention_policy(self.main_root())?.startup_budget_ms
            }
        };
        self.apply_confirmed_gc_journal(journal, budget_ms)
    }

    /// Clear a remembered resume failure once it can no longer apply: the
    /// journal finished, or `gc abandon` (which opens a read-only snapshot
    /// and cannot write meta) archived it. One meta read per writable open
    /// without a journal; a write only when a record is present.
    pub(in super::super) fn forget_gc_resume_failure(&mut self) -> Result<(), BrokerOpError> {
        let record = self.store().meta_get(resume_backoff::FAILURE_KEY)?;
        if record.is_some_and(|value| !value.is_empty()) {
            self.store().meta_set(resume_backoff::FAILURE_KEY, "")?;
        }
        Ok(())
    }
}
