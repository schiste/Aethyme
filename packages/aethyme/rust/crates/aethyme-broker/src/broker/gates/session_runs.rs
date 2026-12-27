//! Running the selected gates of a session.

use super::*;

impl Broker {
    /// Run the affected gates for a session's worktree: cheap-first,
    /// tree-hash cached, cancelling this session's obsolete in-flight
    /// runs first. Stops at the first failure.
    pub fn run_gates(
        &mut self,
        session_id: i64,
    ) -> Result<Vec<crate::gates::GateRunOutcome>, BrokerOpError> {
        self.run_gates_with_policy(session_id, crate::gates::CachePolicy::Use)
    }

    /// Run affected session gates with an explicit cache lookup policy.
    pub fn run_gates_with_policy(
        &mut self,
        session_id: i64,
        cache_policy: crate::gates::CachePolicy,
    ) -> Result<Vec<crate::gates::GateRunOutcome>, BrokerOpError> {
        let (checkout, gates, changed) = self.gate_inputs(session_id)?;
        let storage = self.storage_context().gate_storage_locations();
        crate::gates::run_affected_in(
            &mut self.store,
            &self.main_root,
            &checkout,
            &gates,
            &changed,
            Some(session_id),
            cache_policy,
            storage,
        )
    }

    /// Test/non-CLI entrypoint for gate runs with injectable progress
    /// reporting. The default [`Self::run_gates`] sink writes to stderr.
    pub fn run_gates_with_progress(
        &mut self,
        session_id: i64,
        progress: &dyn crate::gates::GateProgressSink,
    ) -> Result<Vec<crate::gates::GateRunOutcome>, BrokerOpError> {
        self.run_gates_with_policy_and_progress(
            session_id,
            crate::gates::CachePolicy::Use,
            progress,
        )
    }

    /// Run affected session gates with explicit cache policy and progress.
    pub fn run_gates_with_policy_and_progress(
        &mut self,
        session_id: i64,
        cache_policy: crate::gates::CachePolicy,
        progress: &dyn crate::gates::GateProgressSink,
    ) -> Result<Vec<crate::gates::GateRunOutcome>, BrokerOpError> {
        let _span = crate::phase_telemetry::span("gates_run");
        let (checkout, gates, changed) = self.gate_inputs(session_id)?;
        let storage = self.storage_context().gate_storage_locations();
        crate::gates::run_affected_with_progress_in(
            &mut self.store,
            &self.main_root,
            &checkout,
            &gates,
            &changed,
            Some(session_id),
            crate::gates::GateExecutionContext {
                comparison_base: None,
                cache_policy,
                progress,
            },
            storage,
        )
    }
}
