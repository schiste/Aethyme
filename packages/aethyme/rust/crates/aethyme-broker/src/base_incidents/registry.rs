//! Confirming, resolving, listing and handing off incidents.

use super::*;

impl Broker {
    /// Confirm one exact fetched-base failure and assign its first repair owner.
    /// Concurrent confirmation returns the existing immutable incident instead
    /// of stealing its owner or changing the declared failing tests.
    pub fn confirm_base_failure_incident(
        &mut self,
        owner_session_id: i64,
        failed_run_id: i64,
        test_ids: &[String],
        repair_pr: Option<i64>,
    ) -> Result<BaseFailureIncident, BrokerOpError> {
        let (base, tree) = self.base_failure_current_base()?;
        let proof = self.store_ref().base_incident_gate_proof(failed_run_id)?;
        let (_, gates) = crate::load_gates_at_commit(self.repo_handle(), &base)
            .map_err(|error| invalid(error.to_string()))?;
        if !gates.iter().any(|gate| {
            gate.name == proof.gate_name && gate.definition_hash == proof.definition_hash
        }) {
            return Err(
                invalid("recorded gate definition is not the committed base definition").into(),
            );
        }
        self.store()
            .confirm_base_incident(
                owner_session_id,
                failed_run_id,
                &base,
                &tree,
                test_ids,
                repair_pr,
            )
            .map_err(Into::into)
    }

    /// Resolve only with a newer recorded passing run on the current fetched
    /// default tree, matching the incident's gate, definition and exact profile.
    /// A passing feature candidate does not establish that the base is green.
    pub fn resolve_base_failure_incident(
        &mut self,
        incident_id: i64,
        passing_run_id: i64,
    ) -> Result<BaseFailureIncident, BrokerOpError> {
        let (base, tree) = self.base_failure_current_base()?;
        self.store()
            .resolve_base_incident(incident_id, passing_run_id, &base, &tree)
            .map_err(Into::into)
    }

    /// Bounded registry read; does not inspect historical worktrees or processes.
    pub fn base_failure_incidents(&self) -> Result<Vec<BaseFailureIncident>, BrokerOpError> {
        self.store_ref().base_incidents().map_err(Into::into)
    }

    /// Explicit operator handoff. Compare the expected owner atomically and
    /// record the reason; never infer a transfer from idle or absent liveness.
    pub fn handoff_base_failure_incident(
        &mut self,
        incident_id: i64,
        expected_owner: i64,
        next_owner: i64,
        reason: &str,
    ) -> Result<BaseFailureIncident, BrokerOpError> {
        self.store()
            .handoff_base_incident(incident_id, expected_owner, next_owner, reason)
            .map_err(Into::into)
    }
}
