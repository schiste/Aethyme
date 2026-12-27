//! The public entry points of submit.

use super::*;

impl Broker {
    /// Submit a session's committed head for verification: queue (idempotent
    /// per head), simulate, and gate on the merged tree. Nothing is promoted;
    /// the work lands through the session's pull request. Uncommitted changes
    /// are NOT included — the head commit is the unit of verification.
    pub fn submit(&mut self, session_id: i64) -> Result<SubmitOutcome, BrokerOpError> {
        self.submit_with_policy(session_id, crate::gates::CachePolicy::Use)
    }

    /// Submit only if the session head is still `expected_head` at the point
    /// submit pins it; otherwise refuse with
    /// [`BrokerOpError::CapturedHeadMoved`] before any queue entry exists.
    /// Everything after that point (simulation, gates) works from
    /// the pinned queue entry, so the submitted commit is exactly the one the
    /// caller vouched for (#660).
    pub fn submit_expecting_head(
        &mut self,
        session_id: i64,
        cache_policy: crate::gates::CachePolicy,
        expected_head: &str,
    ) -> Result<SubmitOutcome, BrokerOpError> {
        self.submit_inner(session_id, cache_policy, Some(expected_head), None)
    }

    /// Submit with an explicit policy for merged-tree gate cache lookup.
    pub fn submit_with_policy(
        &mut self,
        session_id: i64,
        cache_policy: crate::gates::CachePolicy,
    ) -> Result<SubmitOutcome, BrokerOpError> {
        self.submit_inner(session_id, cache_policy, None, None)
    }

    pub(crate) fn submit_for_queue(
        &mut self,
        session_id: i64,
        cache_policy: crate::gates::CachePolicy,
        expected_head: Option<&str>,
        coordinator: Option<i64>,
    ) -> Result<SubmitOutcome, BrokerOpError> {
        self.submit_inner(session_id, cache_policy, expected_head, coordinator)
    }
}
