//! Read and defer pending cleanup requests.

use super::*;

impl BrokerStore {
    pub(crate) fn pending_checkout_cleanup_request(
        &self,
        session_id: i64,
    ) -> Result<Option<CheckoutCleanupRequest>, BrokerError> {
        self.conn
            .query_row(
                "SELECT requested_at_ms, not_before_ms, completed_at_ms,
                                compact_requested_at_ms, compact_retry_after_ms,
                                compact_completed_at_ms
                 FROM closed_checkout_cleanup_requests WHERE session_id = ?1",
                [session_id],
                |row| {
                    Ok(CheckoutCleanupRequest {
                        requested_at_ms: row.get(0)?,
                        not_before_ms: row.get(1)?,
                        completed_at_ms: row.get(2)?,
                        compact_requested_at_ms: row.get(3)?,
                        compact_retry_after_ms: row.get(4)?,
                        compact_completed_at_ms: row.get(5)?,
                    })
                },
            )
            .optional()
            .map_err(BrokerError::from)
    }

    /// Find a bounded page of already-terminal sessions whose physical
    /// checkout removal may have committed just before the outbox settlement
    /// crashed. The caller must verify the recorded path is absent before
    /// completing either obligation.
    pub(crate) fn pending_terminal_checkout_cleanup_ids(
        &self,
        now_ms: i64,
        after_session_id: i64,
        limit: usize,
    ) -> Result<Vec<i64>, BrokerError> {
        let mut statement = self.conn.prepare(
            "SELECT r.session_id
             FROM closed_checkout_cleanup_requests r
             JOIN sessions s ON s.id = r.session_id
             WHERE r.session_id > ?1
               AND s.status = 'cleaned' AND s.cleanup_state = 'cleaned'
               AND (r.completed_at_ms IS NULL OR
                    (r.compact_requested_at_ms IS NOT NULL
                     AND r.compact_completed_at_ms IS NULL))
               AND CASE
                   WHEN r.last_progress_at_ms <= r.requested_at_ms
                   THEN r.requested_at_ms
                   ELSE r.last_progress_at_ms + ?2
               END <= ?3
             ORDER BY r.session_id LIMIT ?4",
        )?;
        let rows = statement.query_map(
            params![
                after_session_id,
                CHECKOUT_CLEANUP_RECONCILE_COOLDOWN_MS,
                now_ms,
                limit.clamp(1, 128) as i64
            ],
            |row| row.get::<_, i64>(0),
        )?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(BrokerError::from)
    }

    /// Avoid immediately retrying an inconsistent terminal record whose
    /// checkout path still exists or could not be inspected. This does not
    /// settle an obligation or change its original grace timestamp.
    pub(crate) fn defer_terminal_checkout_cleanup_reconciliation(
        &mut self,
        session_ids: &[i64],
        attempted_at_ms: i64,
    ) -> Result<usize, BrokerError> {
        let mut updated = 0usize;
        for session_id in session_ids {
            updated += self.conn.execute(
                "UPDATE closed_checkout_cleanup_requests
                 SET last_progress_at_ms = MAX(?2, requested_at_ms + 1)
                 WHERE session_id = ?1
                   AND (completed_at_ms IS NULL OR
                        (compact_requested_at_ms IS NOT NULL
                         AND compact_completed_at_ms IS NULL))
                   AND EXISTS (
                       SELECT 1 FROM sessions s
                       WHERE s.id = ?1 AND s.status = 'cleaned'
                         AND s.cleanup_state = 'cleaned'
                   )",
                params![session_id, attempted_at_ms],
            )?;
        }
        Ok(updated)
    }

    /// Whether any spawned session is closed with its checkout not yet
    /// removed (`cleanup_state = 'closed'`; a closed session's `status` is
    /// already `cleaned`): the cheap positive signal the worker's steady checkout
    /// removal needs before it is due. One query of the sessions table;
    /// reads no checkout.
    pub(crate) fn closed_spawned_checkout_pending(&self) -> Result<bool, BrokerError> {
        Ok(self.conn.query_row(
            "SELECT EXISTS(
                 SELECT 1 FROM sessions
                 WHERE origin = 'spawned' AND cleanup_state = 'closed'
             )",
            [],
            |row| row.get::<_, bool>(0),
        )?)
    }
}
