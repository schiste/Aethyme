//! When cleanup and compaction next become due.
//!
//! `CROSS JOIN` keeps the requests outermost: left to choose, SQLite walked
//! every closed and cleaned session to find the few pending requests.

use super::*;

impl BrokerStore {
    /// Whether the cleanup request of a closed spawned checkout became due
    /// (its grace ended) after `after_ms` and no later than `now_ms`: a
    /// checkout that may have become removable since the worker's last
    /// steady removal slice, so the next one need not wait out its idle
    /// back-off.
    pub(crate) fn checkout_cleanup_became_due_between(
        &self,
        after_ms: i64,
        now_ms: i64,
    ) -> Result<bool, BrokerError> {
        Ok(self.conn.query_row(
            "SELECT EXISTS(
                 SELECT 1 FROM closed_checkout_cleanup_requests r
                 CROSS JOIN sessions s ON s.id = r.session_id
                 WHERE r.completed_at_ms IS NULL
                   AND r.not_before_ms > ?1 AND r.not_before_ms <= ?2
                   AND s.origin = 'spawned' AND s.cleanup_state = 'closed'
             )",
            params![after_ms, now_ms],
            |row| row.get::<_, bool>(0),
        )?)
    }

    pub(crate) fn next_pending_checkout_cleanup_at(&self) -> Result<Option<i64>, BrokerError> {
        self.next_pending_checkout_cleanup_at_with_compaction(false)
    }

    pub(crate) fn next_pending_checkout_cleanup_at_with_compaction(
        &self,
        include_compaction: bool,
    ) -> Result<Option<i64>, BrokerError> {
        self.conn
            .query_row(
                "SELECT MIN(next_at) FROM (
                     SELECT CASE
                         WHEN s.status = 'cleaned' AND s.cleanup_state = 'cleaned'
                         THEN CASE
                             WHEN r.last_progress_at_ms <= r.requested_at_ms
                             THEN r.requested_at_ms
                             ELSE r.last_progress_at_ms + ?2
                         END
                         ELSE r.not_before_ms
                     END AS next_at
                     FROM closed_checkout_cleanup_requests r
                     CROSS JOIN sessions s ON s.id = r.session_id
                     WHERE r.completed_at_ms IS NULL
                       AND s.origin = 'spawned'
                       AND s.status IN ('closed', 'cleaned')
                       AND s.cleanup_state IN ('closed', 'cleaned')
                     UNION ALL
                     SELECT CASE
                         WHEN s.status = 'cleaned' AND s.cleanup_state = 'cleaned'
                         THEN CASE
                             WHEN r.last_progress_at_ms <= r.requested_at_ms
                             THEN r.requested_at_ms
                             ELSE r.last_progress_at_ms + ?2
                         END
                         ELSE COALESCE(r.compact_retry_after_ms, r.compact_requested_at_ms)
                     END AS next_at
                     FROM closed_checkout_cleanup_requests r
                     CROSS JOIN sessions s ON s.id = r.session_id
                     WHERE ?1
                       AND r.compact_requested_at_ms IS NOT NULL
                       AND r.compact_completed_at_ms IS NULL
                       AND s.origin = 'spawned'
                       AND s.status IN ('closed', 'cleaned')
                       AND s.cleanup_state IN ('closed', 'cleaned')
                       AND EXISTS (
                           SELECT 1 FROM spawned_worktree_instances w
                           WHERE w.session_id = s.id
                       )
                 )",
                params![include_compaction, CHECKOUT_CLEANUP_RECONCILE_COOLDOWN_MS],
                |row| row.get(0),
            )
            .map_err(BrokerError::from)
    }

    pub(crate) fn next_pending_checkout_compaction_at(&self) -> Result<Option<i64>, BrokerError> {
        self.conn
            .query_row(
                "SELECT MIN(CASE
                     WHEN s.status = 'cleaned' AND s.cleanup_state = 'cleaned'
                     THEN CASE
                         WHEN r.last_progress_at_ms <= r.requested_at_ms
                         THEN r.requested_at_ms
                         ELSE r.last_progress_at_ms + ?1
                     END
                     ELSE COALESCE(r.compact_retry_after_ms, r.compact_requested_at_ms)
                 END)
                 FROM closed_checkout_cleanup_requests r
                 CROSS JOIN sessions s ON s.id = r.session_id
                 WHERE r.compact_requested_at_ms IS NOT NULL
                   AND r.compact_completed_at_ms IS NULL
                   AND s.origin = 'spawned'
                   AND s.status IN ('closed', 'cleaned')
                   AND s.cleanup_state IN ('closed', 'cleaned')
                   AND EXISTS (
                       SELECT 1 FROM spawned_worktree_instances w
                       WHERE w.session_id = s.id
                   )",
                [CHECKOUT_CLEANUP_RECONCILE_COOLDOWN_MS],
                |row| row.get(0),
            )
            .map_err(BrokerError::from)
    }
}
