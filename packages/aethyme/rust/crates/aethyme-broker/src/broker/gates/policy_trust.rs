//! Requiring a trusted gate policy before gates run.

use super::*;

impl Broker {
    /// Refuse unless `policy` is trusted for this repository.
    pub(crate) fn require_trusted_policy(
        &mut self,
        policy: &gate_trust::GatePolicy,
        session_id: Option<i64>,
    ) -> Result<(), BrokerOpError> {
        let main_root = self.main_root.clone();
        let host_state_dir = self.storage_context().host_state_dir.clone();
        gate_trust::require_trusted_for_host_state(
            &main_root,
            host_state_dir.as_deref(),
            policy,
            Some(&mut self.store),
            session_id,
        )?;
        Ok(())
    }

    /// Refuse unless the policy committed at `commit` -- the base a submission
    /// lands on, whose gates judge it -- is trusted for this repository.
    pub(crate) fn require_trusted_policy_at_commit(
        &mut self,
        commit: &str,
        session_id: Option<i64>,
    ) -> Result<(), BrokerOpError> {
        let policy = gate_trust::policy_at_commit(&self.repo, commit)?;
        self.require_trusted_policy(&policy, session_id)
    }
}
