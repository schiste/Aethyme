//! Running every gate of a session.

use super::*;

impl Broker {
    /// Run every configured gate against the checkout containing `dir`,
    /// in cost order with no diff selection (`gates run --all`) — the CI
    /// entrypoint, making gates.toml the single definition of "verified"
    /// for CI and broker alike. No session attribution: results are still
    /// recorded and tree-hash cached, so a broker run on the same tree
    /// reuses them (and vice versa).
    pub fn run_all_gates(
        &mut self,
        dir: &Path,
    ) -> Result<Vec<crate::gates::GateRunOutcome>, BrokerOpError> {
        self.run_all_gates_with_policy(dir, crate::gates::CachePolicy::Use)
    }

    /// Run every configured gate with an explicit cache lookup policy.
    pub fn run_all_gates_with_policy(
        &mut self,
        dir: &Path,
        cache_policy: crate::gates::CachePolicy,
    ) -> Result<Vec<crate::gates::GateRunOutcome>, BrokerOpError> {
        self.run_checkout_gates_with_policy(dir, cache_policy, true)
    }

    /// Test/non-CLI entrypoint for [`Self::run_all_gates`] with injectable
    /// progress reporting.
    pub fn run_all_gates_with_progress(
        &mut self,
        dir: &Path,
        progress: &dyn crate::gates::GateProgressSink,
    ) -> Result<Vec<crate::gates::GateRunOutcome>, BrokerOpError> {
        self.run_all_gates_with_policy_and_progress(dir, crate::gates::CachePolicy::Use, progress)
    }

    /// Run all gates with explicit cache policy and progress reporting.
    pub fn run_all_gates_with_policy_and_progress(
        &mut self,
        dir: &Path,
        cache_policy: crate::gates::CachePolicy,
        progress: &dyn crate::gates::GateProgressSink,
    ) -> Result<Vec<crate::gates::GateRunOutcome>, BrokerOpError> {
        let checkout = GitRepo::discover(dir)?;
        self.record_graph_integrity(&checkout, None)?;
        let config_root = checkout.root().to_path_buf();
        self.warn_base_failure_incidents();
        let gates = self.load_and_sync_gates_from(&config_root)?;
        let storage = self.storage_context().gate_storage_locations();
        crate::gates::run_all_with_progress_in(
            &mut self.store,
            &self.main_root,
            &checkout,
            &gates,
            None,
            cache_policy,
            progress,
            storage,
        )
    }
}
