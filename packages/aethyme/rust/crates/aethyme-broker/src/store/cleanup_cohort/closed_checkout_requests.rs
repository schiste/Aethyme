//! Request cleanup and compaction of closed checkouts.

use super::*;

impl BrokerStore {
    /// Add compact requests for a bounded set of currently retained Spawned
    /// rows. The caller supplies IDs from the keyset path index; this method
    /// rechecks the authoritative session rows in the same write transaction.
    pub(crate) fn request_closed_spawned_checkout_compactions(
        &mut self,
        session_ids: &[i64],
        grace_hours: u32,
        requested_at_ms: i64,
    ) -> Result<usize, BrokerError> {
        if session_ids.is_empty() {
            return Ok(0);
        }
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let mut scheduled = 0usize;
        for session_id in session_ids.iter().copied().collect::<BTreeSet<_>>() {
            let row = tx
                .query_row(
                    "SELECT origin, status, cleanup_state, closed_at,
                            EXISTS (
                                SELECT 1 FROM spawned_worktree_instances w
                                WHERE w.session_id = sessions.id
                            )
                     FROM sessions WHERE id = ?1",
                    [session_id],
                    |row| {
                        Ok((
                            row.get::<_, String>(0)?,
                            row.get::<_, String>(1)?,
                            row.get::<_, String>(2)?,
                            row.get::<_, Option<i64>>(3)?,
                            row.get::<_, bool>(4)?,
                        ))
                    },
                )
                .optional()?;
            let Some((origin, status, cleanup_state, Some(closed_at_ms), has_witness)) = row else {
                continue;
            };
            if origin != "spawned"
                || !matches!(status.as_str(), "closed" | "cleaned")
                || cleanup_state != "closed"
                || !has_witness
                || latest_session_finish_marked_kept(&tx, session_id)?
            {
                continue;
            }
            let not_before_ms =
                closed_at_ms.saturating_add(i64::from(grace_hours).saturating_mul(3_600_000));
            scheduled += tx.execute(
                "INSERT INTO closed_checkout_cleanup_requests (
                     session_id, requested_at_ms, not_before_ms, completed_at_ms,
                     last_progress_at_ms, compact_requested_at_ms,
                     compact_retry_after_ms, compact_completed_at_ms
                 ) VALUES (?1, ?2, ?3, NULL, ?2, ?2, NULL, NULL)
                 ON CONFLICT(session_id) DO UPDATE SET
                     requested_at_ms = MIN(
                         closed_checkout_cleanup_requests.requested_at_ms,
                         excluded.requested_at_ms
                     ),
                     not_before_ms = MAX(
                         closed_checkout_cleanup_requests.not_before_ms,
                         excluded.not_before_ms
                     ),
                     compact_requested_at_ms = COALESCE(
                         closed_checkout_cleanup_requests.compact_requested_at_ms,
                         excluded.compact_requested_at_ms
                     ),
                     compact_retry_after_ms = CASE
                         WHEN closed_checkout_cleanup_requests.compact_requested_at_ms IS NULL
                         THEN NULL
                         ELSE closed_checkout_cleanup_requests.compact_retry_after_ms
                     END
                 WHERE closed_checkout_cleanup_requests.compact_completed_at_ms IS NULL",
                params![session_id, requested_at_ms, not_before_ms],
            )?;
        }
        tx.commit()?;
        Ok(scheduled)
    }

    /// Backfill durable full-removal obligations for a bounded page of
    /// retained Spawned checkouts. This covers old runtimes that closed a
    /// session before transactional outbox insertion existed. The caller
    /// supplies IDs from the rotating cohort index; this transaction
    /// revalidates origin, terminal state and original close timestamp.
    pub(crate) fn request_closed_spawned_checkout_cleanups(
        &mut self,
        session_ids: &[i64],
        grace_hours: u32,
        requested_at_ms: i64,
    ) -> Result<usize, BrokerError> {
        if session_ids.is_empty() {
            return Ok(0);
        }
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let mut scheduled = 0usize;
        for session_id in session_ids.iter().copied().collect::<BTreeSet<_>>() {
            let row = tx
                .query_row(
                    "SELECT origin, status, cleanup_state, closed_at
                     FROM sessions WHERE id = ?1",
                    [session_id],
                    |row| {
                        Ok((
                            row.get::<_, String>(0)?,
                            row.get::<_, String>(1)?,
                            row.get::<_, String>(2)?,
                            row.get::<_, Option<i64>>(3)?,
                        ))
                    },
                )
                .optional()?;
            let Some((origin, status, cleanup_state, Some(closed_at_ms))) = row else {
                continue;
            };
            if origin != "spawned"
                || !matches!(status.as_str(), "closed" | "cleaned")
                || cleanup_state != "closed"
            {
                continue;
            }
            if latest_session_finish_marked_kept(&tx, session_id)? {
                continue;
            }
            scheduled += enqueue_checkout_cleanup_in_tx_at(
                &tx,
                session_id,
                closed_at_ms,
                requested_at_ms,
                grace_hours,
                false,
            )?;
        }
        tx.commit()?;
        Ok(scheduled)
    }
}
