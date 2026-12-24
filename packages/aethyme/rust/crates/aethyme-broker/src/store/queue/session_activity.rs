//! Record and total session activity.

use super::*;

impl BrokerStore {
    // ── lifecycle telemetry ───────────────────────────────────────────

    /// Record one activity signal for a session, opening or extending a period
    /// of attention.
    ///
    /// A signal within [`crate::insights::IDLE_GAP_MS`] of the previous one
    /// extends the open interval; a signal after the gap closes that interval
    /// at the last signal seen and opens a new one. Splitting on the gap is
    /// what makes active time different from wall-clock: without it, an
    /// overnight pause is indistinguishable from a long uninterrupted stretch
    /// of work and both come out the same length.
    ///
    /// Returns the id of the interval the signal landed in.
    pub fn record_session_activity(
        &mut self,
        session_id: i64,
        at_ms: i64,
    ) -> Result<i64, BrokerError> {
        let now = now_ms();
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let session_state: Option<(String, String)> = tx
            .query_row(
                "SELECT status, cleanup_state FROM sessions WHERE id = ?1",
                [session_id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        let Some((status, cleanup_state)) = session_state else {
            return Err(BrokerError::SessionNotFound(session_id));
        };
        if cleanup_state != "open" || status == "cleaned" {
            return Err(BrokerError::SessionNotOpen(session_id));
        }
        let open: Option<(i64, i64)> = tx
            .query_row(
                "SELECT id, last_signal_at FROM session_activity
                 WHERE session_id = ?1 AND ended_at IS NULL",
                params![session_id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;

        let id = match open {
            // Backwards clock, or a signal that predates the open interval:
            // extend the existing one rather than writing a negative gap.
            Some((id, last_signal_at))
                if at_ms.saturating_sub(last_signal_at) <= crate::insights::IDLE_GAP_MS =>
            {
                tx.execute(
                    "UPDATE session_activity
                     SET last_signal_at = MAX(last_signal_at, ?2), signals = signals + 1
                     WHERE id = ?1",
                    params![id, at_ms],
                )?;
                id
            }
            Some((id, last_signal_at)) => {
                // The gap closed the period: end it at the last signal rather
                // than at this one, so the interval measures the attention that
                // was actually recorded and not the silence that followed.
                tx.execute(
                    "UPDATE session_activity SET ended_at = ?2 WHERE id = ?1",
                    params![id, last_signal_at],
                )?;
                tx.execute(
                    "INSERT INTO session_activity (session_id, started_at, last_signal_at, source)
                     VALUES (?1, ?2, ?2, 'host_hook')",
                    params![session_id, at_ms],
                )?;
                tx.last_insert_rowid()
            }
            None => {
                tx.execute(
                    "INSERT INTO session_activity (session_id, started_at, last_signal_at, source)
                     VALUES (?1, ?2, ?2, 'host_hook')",
                    params![session_id, at_ms],
                )?;
                tx.last_insert_rowid()
            }
        };
        // A session's activity and its liveness are the same fact; keeping
        // them in one transaction is what stops `last_activity_at` from
        // disagreeing with the history it summarizes.
        tx.execute(
            "UPDATE sessions SET last_activity_at = MAX(last_activity_at, ?2),
                                 updated_at = MAX(updated_at + 1, ?3)
             WHERE id = ?1",
            params![session_id, at_ms, now],
        )?;
        tx.commit()?;
        Ok(id)
    }

    /// Close whatever period of attention a session currently has open.
    ///
    /// Called when a session closes, so its final interval does not stay open
    /// forever and read as an unbounded duration. Sessions are never back-
    /// filled: an open interval on a closed session would otherwise be
    /// indistinguishable from one whose session is merely idle.
    pub fn close_session_activity(
        &mut self,
        session_id: i64,
        at_ms: i64,
    ) -> Result<usize, BrokerError> {
        close_open_activity_in_tx(&self.conn, session_id, at_ms)
    }

    pub fn session_activity_totals(&self) -> Result<BTreeMap<i64, (i64, u64)>, BrokerError> {
        self.activity_until(i64::MAX)
    }
}
