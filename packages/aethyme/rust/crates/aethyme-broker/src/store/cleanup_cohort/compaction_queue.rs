//! The due compaction queue.

use super::*;

/// The shortest and longest wait before a failed compaction is tried again.
const FAILED_COMPACTION_RETRY_MIN_MS: i64 = 10 * 60_000;
const FAILED_COMPACTION_RETRY_MAX_MS: i64 = 24 * 3_600_000;

impl BrokerStore {
    pub(crate) fn due_checkout_cleanup_compactions(
        &self,
        now_ms: i64,
        limit: usize,
    ) -> Result<Vec<i64>, BrokerError> {
        let mut stmt = self.conn.prepare(
            "SELECT r.session_id FROM closed_checkout_cleanup_requests r
             JOIN sessions s ON s.id = r.session_id
             WHERE r.compact_requested_at_ms IS NOT NULL
               AND r.compact_completed_at_ms IS NULL
               AND COALESCE(r.compact_retry_after_ms, r.compact_requested_at_ms) <= ?1
               AND s.origin = 'spawned'
               AND s.status IN ('closed', 'cleaned')
               AND s.cleanup_state = 'closed'
               AND EXISTS (
                   SELECT 1 FROM spawned_worktree_instances w WHERE w.session_id = s.id
               )
             ORDER BY COALESCE(r.compact_retry_after_ms, r.compact_requested_at_ms), r.session_id
             LIMIT ?2",
        )?;
        let rows = stmt.query_map(params![now_ms, limit.clamp(1, 128) as i64], |row| {
            row.get::<_, i64>(0)
        })?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(BrokerError::from)
    }

    pub(crate) fn defer_checkout_cleanup_compactions(
        &mut self,
        session_ids: &[i64],
        retry_after_ms: i64,
        now_ms: i64,
    ) -> Result<usize, BrokerError> {
        let mut updated = 0usize;
        for session_id in session_ids {
            updated += self.conn.execute(
                "UPDATE closed_checkout_cleanup_requests
                 SET compact_retry_after_ms = ?2, last_progress_at_ms = ?3
                 WHERE session_id = ?1 AND compact_requested_at_ms IS NOT NULL
                   AND compact_completed_at_ms IS NULL",
                params![session_id, retry_after_ms, now_ms],
            )?;
        }
        Ok(updated)
    }

    /// Put off compactions that were tried and did not happen, each for a
    /// quarter of its request's age within the bounds above. A cause that has
    /// lasted for weeks is not asked about every ten minutes, and a new
    /// request still is.
    pub(crate) fn back_off_failed_checkout_compactions(
        &mut self,
        session_ids: &[i64],
        now_ms: i64,
    ) -> Result<usize, BrokerError> {
        let mut updated = 0usize;
        for session_id in session_ids {
            updated += self.conn.execute(
                "UPDATE closed_checkout_cleanup_requests
                 SET compact_retry_after_ms =
                         ?2 + MIN(MAX((?2 - compact_requested_at_ms) / 4, ?3), ?4),
                     last_progress_at_ms = ?2
                 WHERE session_id = ?1 AND compact_requested_at_ms IS NOT NULL
                   AND compact_completed_at_ms IS NULL",
                params![
                    session_id,
                    now_ms,
                    FAILED_COMPACTION_RETRY_MIN_MS,
                    FAILED_COMPACTION_RETRY_MAX_MS
                ],
            )?;
        }
        if updated > 0 {
            crate::phase_telemetry::add(
                "checkout_compaction_backed_off",
                std::time::Duration::ZERO,
            );
        }
        Ok(updated)
    }

    /// A verified cleanup operation removed the checkout and the caller has
    /// recorded its terminal session transition. Both the full checkout and
    /// compact obligations are then satisfied, so neither lane should
    /// schedule a later no-op wake. The terminal-state predicate prevents a
    /// delayed removal result from completing a newer reactivated obligation.
    pub(crate) fn complete_checkout_cleanup_requests_after_removal(
        &mut self,
        session_ids: &[i64],
        now_ms: i64,
    ) -> Result<usize, BrokerError> {
        let mut updated = 0usize;
        for session_id in session_ids {
            updated += self.conn.execute(
                "UPDATE closed_checkout_cleanup_requests
                 SET completed_at_ms = COALESCE(completed_at_ms, ?2),
                     compact_completed_at_ms = COALESCE(compact_completed_at_ms, ?2),
                     compact_retry_after_ms = NULL,
                     last_progress_at_ms = ?2
                 WHERE session_id = ?1
                   AND EXISTS (
                       SELECT 1 FROM sessions s
                       WHERE s.id = ?1 AND s.status = 'cleaned'
                         AND s.cleanup_state = 'cleaned'
                   )",
                params![session_id, now_ms],
            )?;
        }
        Ok(updated)
    }
}
