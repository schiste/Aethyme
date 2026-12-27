//! Marking the queue entries of a landed session.

use super::*;

impl Broker {
    /// Make this session's `verified` queue rows terminal once its work has
    /// landed on the default branch, so retention can prune them. Only rows
    /// whose head `head` contains and whose every commit the landing
    /// accounts for are marked: a row whose change the session later
    /// reverted did not land. Returns the ids marked.
    pub(crate) fn mark_landed_queue_entries(
        &mut self,
        session_id: i64,
        head: &str,
        landing: &DefaultBranchLanding,
    ) -> Result<Vec<i64>, BrokerOpError> {
        let _span = crate::phase_telemetry::span("mark_landed_queue_entries");
        let mut marked = Vec::new();
        for entry in self.store.verified_merge_queue_for_session(session_id)? {
            if entry.head_commit != head
                && (!self.repo.is_ancestor(&entry.head_commit, head)
                    || !self.landing_covers(landing, &entry.head_commit)?)
            {
                continue;
            }
            let mut details = entry
                .details_json
                .as_deref()
                .and_then(|details| serde_json::from_str::<serde_json::Value>(details).ok())
                .filter(serde_json::Value::is_object)
                .unwrap_or_else(|| serde_json::json!({}));
            details["externally_landed"] = true.into();
            details["classification"] = "already_landed".into();
            details["upstream_ref"] = landing.reference.clone().into();
            details["upstream_landing"] = landing.landed_by.clone().into();
            if self
                .store
                .mark_verified_merge_externally_landed(entry.id, &details.to_string())?
            {
                marked.push(entry.id);
            }
        }
        Ok(marked)
    }
}
