//! Register a session.

use super::*;

impl BrokerStore {
    // ── sessions ──────────────────────────────────────────────────────

    /// Register a session (adopt an existing worktree, or record a spawn).
    /// Also emits a `session.registered` event in the same transaction.
    pub fn register_session(&mut self, new: &NewSession) -> Result<Session, BrokerError> {
        self.register_session_with_leases(new, &[])
    }

    /// Register a session and materialize its planned explicit leases in one
    /// immediate transaction. Another session's overlapping lease never
    /// refuses a planned lease; the broker reports it instead.
    pub fn register_session_with_leases(
        &mut self,
        new: &NewSession,
        planned_paths: &[String],
    ) -> Result<Session, BrokerError> {
        self.register_session_with_context_and_leases(
            new,
            &SessionContext::default(),
            planned_paths,
        )
    }

    pub fn register_session_with_context_and_leases(
        &mut self,
        new: &NewSession,
        context: &SessionContext,
        planned_paths: &[String],
    ) -> Result<Session, BrokerError> {
        self.register_session_with_optional_spawn_witness(new, context, planned_paths, None, None)
    }

    pub(crate) fn register_session_with_context_and_leases_and_base_observation(
        &mut self,
        new: &NewSession,
        context: &SessionContext,
        planned_paths: &[String],
        base_observation: &crate::broker::SessionBaseObservation,
    ) -> Result<Session, BrokerError> {
        self.register_session_with_optional_spawn_witness(
            new,
            context,
            planned_paths,
            None,
            Some(base_observation),
        )
    }
}
