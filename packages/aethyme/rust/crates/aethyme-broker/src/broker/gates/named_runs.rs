//! Running one named gate.

use super::*;

impl Broker {
    /// Run one configured gate for a session, regardless of whether its
    /// path triggers match the current diff. This is the targeted rerun lane
    /// after a gate failure; resource ownership still uses matching changed
    /// paths when they are available.
    pub fn run_named_gate_with_policy(
        &mut self,
        session_id: i64,
        gate_name: &str,
        cache_policy: crate::gates::CachePolicy,
    ) -> Result<Vec<crate::gates::GateRunOutcome>, BrokerOpError> {
        let (checkout, gates, changed) = self.gate_inputs(session_id)?;
        let storage = self.storage_context().gate_storage_locations();
        crate::gates::run_named_in(
            &mut self.store,
            &self.main_root,
            &checkout,
            &gates,
            &changed,
            gate_name,
            Some(session_id),
            cache_policy,
            storage,
        )
    }

    /// Run one configured gate against the checkout containing `dir`.
    pub fn run_named_gate_for_checkout_with_policy(
        &mut self,
        dir: &Path,
        gate_name: &str,
        cache_policy: crate::gates::CachePolicy,
    ) -> Result<Vec<crate::gates::GateRunOutcome>, BrokerOpError> {
        let checkout = GitRepo::discover(dir)?;
        self.record_graph_integrity(&checkout, None)?;
        let config_root = checkout.root().to_path_buf();
        self.warn_base_failure_incidents();
        let gates = self.load_and_sync_gates_from(&config_root)?;
        let storage = self.storage_context().gate_storage_locations();
        crate::gates::run_named_in(
            &mut self.store,
            &self.main_root,
            &checkout,
            &gates,
            &[],
            gate_name,
            None,
            cache_policy,
            storage,
        )
    }
}
