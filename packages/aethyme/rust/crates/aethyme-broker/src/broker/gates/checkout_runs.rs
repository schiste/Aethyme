//! Gate runs for a checkout or a push, and cancelling obsolete ones.

use super::*;

impl Broker {
    /// Cancel this session's in-flight gate runs whose tree differs from
    /// the worktree's current state (also done automatically at the start
    /// of [`Self::run_gates`]). Returns the cancelled gate names.
    pub fn cancel_obsolete_gate_runs(
        &mut self,
        session_id: i64,
    ) -> Result<Vec<String>, BrokerOpError> {
        let session = self.store.session(session_id)?;
        let checkout = GitRepo::discover(Path::new(&session.worktree_path))?;
        let tree = checkout.working_tree_hash_at("session_gate_tree_hash")?;
        Ok(crate::gates::cancel_obsolete_runs(
            &mut self.store,
            &self.main_root,
            session_id,
            &tree,
        )?)
    }

    pub(super) fn run_checkout_gates_with_policy(
        &mut self,
        dir: &Path,
        cache_policy: crate::gates::CachePolicy,
        include_explicit: bool,
    ) -> Result<Vec<crate::gates::GateRunOutcome>, BrokerOpError> {
        let checkout = GitRepo::discover(dir)?;
        self.record_graph_integrity(&checkout, None)?;
        let config_root = checkout.root().to_path_buf();
        self.warn_base_failure_incidents();
        let mut gates = self.load_and_sync_gates_from(&config_root)?;
        if !include_explicit {
            gates.retain(|gate| !gate.explicit_only);
        }
        let storage = self.storage_context().gate_storage_locations();
        crate::gates::run_all_in(
            &mut self.store,
            &self.main_root,
            &checkout,
            &gates,
            None,
            cache_policy,
            storage,
        )
    }

    /// Validate Git's exact outgoing tip, then run the repository's automatic
    /// gate set. The repository owns the hook; the broker owns truthful
    /// planning, gate execution, and any declared host-resource leases.
    pub fn run_pre_push_gates(
        &mut self,
        dir: &Path,
        remote: &str,
        hook_input: &str,
        cache_policy: crate::gates::CachePolicy,
    ) -> Result<crate::gates::PrePushReport, BrokerOpError> {
        let checkout = GitRepo::discover(dir)?;
        let plan = crate::gates::plan_pre_push(&checkout, remote, hook_input)?;
        let gate_outcomes = if plan.pushed_sha.is_some() {
            self.run_checkout_gates_with_policy(dir, cache_policy, false)?
        } else {
            Vec::new()
        };
        Ok(crate::gates::PrePushReport {
            plan,
            gate_outcomes,
        })
    }
}
