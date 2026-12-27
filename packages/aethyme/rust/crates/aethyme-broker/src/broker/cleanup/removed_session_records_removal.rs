//! Marking the sessions of a removed checkout cleaned.

use super::*;

impl Broker {
    /// Record a checkout removal only after the physical checkout was proven
    /// absent. Retirement callers pass the complete closed cohort; other
    /// callers settle only the row they just removed. Raw alias symlinks may
    /// remain dangling, and additional cohort branch refs are left intact.
    pub(in super::super) fn mark_removed_checkout_sessions_cleaned(
        &mut self,
        session_ids: &[i64],
        owner_id: i64,
    ) -> Result<(), BrokerOpError> {
        let mut ids = session_ids.to_vec();
        ids.sort_unstable();
        ids.dedup();
        for id in &ids {
            let current = self.store.session(*id)?;
            if current.status == SessionStatus::Cleaned
                && current.cleanup_state == crate::SessionCleanupState::Cleaned
            {
                continue;
            }
            if !current.status.is_closed()
                || current.cleanup_state != crate::SessionCleanupState::Closed
            {
                return Err(BrokerOpError::DirtyWorktree {
                    id: owner_id,
                    reason: format!(
                        "closed checkout cohort member {id} changed before cleanup could be recorded"
                    ),
                });
            }
            self.store
                .set_session_status(*id, SessionStatus::Cleaned, None)?;
        }
        self.store
            .complete_checkout_cleanup_requests_after_removal(
                &ids,
                crate::collaboration_gc::now_ms(),
            )?;
        Ok(())
    }
}
