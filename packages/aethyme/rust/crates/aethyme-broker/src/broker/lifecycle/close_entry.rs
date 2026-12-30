//! Public ways of closing a session.

use super::*;

impl Broker {
    /// Close broker state without removing the worktree. Policy-eligible,
    /// ignored build artifacts may be reclaimed while the checkout is retained.
    pub fn close(&mut self, session_id: i64) -> Result<(), BrokerOpError> {
        let session = self.store.session(session_id)?;
        self.guard_dirty_parked_close(&session, None)?;
        if let Some((head, unpushed_commits)) = self.unpushed_close_check(&session) {
            return Err(BrokerOpError::UnpushedSessionWork {
                session_id,
                branch: session.branch,
                head,
                unpushed_commits,
            });
        }
        self.close_unchecked(session_id)
    }

    /// Discontinue an untouched duplicate task, based on the caller's
    /// explicit confirmation and the broker's current duplicate-work evidence.
    pub(crate) fn close_duplicate_session(
        &mut self,
        session_id: i64,
        other_session_id: i64,
    ) -> Result<(), BrokerOpError> {
        self.close_with_duplicate(session_id, Some(other_session_id))
    }

    /// [`Broker::close`] for a session whose unpushed commits the caller has
    /// decided to leave behind. The decision and its reason are recorded, so
    /// the work is abandoned on the record rather than silently. Refused, with
    /// nothing recorded, while a submission or gate runs for the session.
    pub fn close_abandoning_unpushed(
        &mut self,
        session_id: i64,
        reason: &str,
    ) -> Result<(), BrokerOpError> {
        let session = self.store.session(session_id)?;
        // Held through the close, so no submission starts under it.
        let _submission_claim = self.refuse_abandon_while_work_runs(&session)?;
        let discard = self.guard_dirty_parked_close(&session, Some(reason))?;
        if let Some((head, unpushed_commits)) = self.unpushed_close_check(&session) {
            self.record_abandoned_unpushed(&session, &head, unpushed_commits, reason)?;
        }
        self.close_unchecked(session_id)?;
        self.record_dirty_park_discard(&session, discard)
    }

    pub(in super::super) fn close_unchecked(
        &mut self,
        session_id: i64,
    ) -> Result<(), BrokerOpError> {
        self.close_with_duplicate(session_id, None)
    }
}
