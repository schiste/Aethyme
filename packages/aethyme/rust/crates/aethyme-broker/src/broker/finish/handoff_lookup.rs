//! Reading the durable finish handoff back.

use super::*;

impl Broker {
    /// Retrieve the latest durable finish handoff for one session.
    pub fn latest_handoff_for_session(
        &self,
        session_id: i64,
    ) -> Result<SessionHandoffReport, BrokerOpError> {
        self.store.session(session_id)?;
        let event = self
            .store
            .latest_session_finished_event(session_id)?
            .ok_or(BrokerOpError::HandoffNotFoundForSession { session_id })?;
        Self::handoff_report(event)
    }

    /// Retrieve the newest durable finish handoff across every session
    /// registered for exactly this worktree path.
    pub fn latest_handoff_for_worktree(
        &self,
        worktree: &Path,
    ) -> Result<SessionHandoffReport, BrokerOpError> {
        let worktree = worktree.to_string_lossy().into_owned();
        let event = self
            .store
            .latest_worktree_finished_event(&worktree)?
            .ok_or_else(|| BrokerOpError::HandoffNotFoundForWorktree {
                worktree: worktree.clone(),
            })?;
        Self::handoff_report(event)
    }
}
