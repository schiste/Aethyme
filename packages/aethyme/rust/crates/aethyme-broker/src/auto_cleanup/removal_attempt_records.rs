//! Recording attempts to remove a checkout.

use super::*;

impl Broker {
    /// Record, before Git starts deleting, that automatic removal began on
    /// `worktree` for `owner_session_id` at `head`.
    pub(crate) fn record_removal_attempt(
        &self,
        worktree: &Path,
        owner_session_id: i64,
        head: &str,
    ) -> Result<(), BrokerOpError> {
        let attempt = RemovalAttempt {
            owner_session_id,
            head: head.to_string(),
            at_ms: now_ms(),
        };
        let text = serde_json::to_string(&attempt).expect("serializing the attempt is infallible");
        self.store_ref()
            .meta_set(&removal_attempt_key(worktree), &text)?;
        Ok(())
    }

    pub(super) fn clear_removal_attempt(&self, worktree: &Path) {
        crate::warn_unrecorded(
            "clear a finished checkout removal record",
            self.store_ref()
                .meta_set(&removal_attempt_key(worktree), ""),
        );
    }

    /// Whether any automatic removal attempt is recorded for `worktree`,
    /// whatever its owner or HEAD; an unreadable record counts as one. The
    /// keep memo never remembers or reuses an unmarked-deletions keep while
    /// one is, since a record can make the deletions resumable.
    pub(super) fn removal_attempt_any(&self, worktree: &Path) -> bool {
        match self.store_ref().meta_get(&removal_attempt_key(worktree)) {
            Ok(Some(text)) => !text.is_empty(),
            Ok(None) => false,
            Err(_) => true,
        }
    }

    /// Whether automatic removal recorded starting on `worktree` for this
    /// owner at this HEAD. A checkout someone later re-created at the same
    /// path has another owner session.
    pub(super) fn removal_attempt_recorded(
        &self,
        worktree: &Path,
        owner_session_id: i64,
        head: &str,
    ) -> bool {
        self.store_ref()
            .meta_get(&removal_attempt_key(worktree))
            .ok()
            .flatten()
            .and_then(|text| serde_json::from_str::<RemovalAttempt>(&text).ok())
            .is_some_and(|attempt| {
                attempt.owner_session_id == owner_session_id && attempt.head == head
            })
    }
}
