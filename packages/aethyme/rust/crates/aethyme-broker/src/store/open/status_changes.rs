//! Set a session's status.

use super::*;

impl BrokerStore {
    /// Transition a session's status; emits `session.<status>` in the same
    /// transaction. `exit_code` is recorded for `Exited`.
    pub fn set_session_status(
        &mut self,
        id: i64,
        status: SessionStatus,
        exit_code: Option<i64>,
    ) -> Result<(), BrokerError> {
        self.set_session_status_with_cleanup_request(id, status, exit_code, None, false)
    }

    /// Transition a session and, when requested by the terminal caller,
    /// record its delayed automatic-cleanup obligation in the same database
    /// transaction. The caller supplies the policy grace duration; the due
    /// timestamp is derived from the close timestamp written here.
    pub(crate) fn set_session_status_with_cleanup_request(
        &mut self,
        id: i64,
        status: SessionStatus,
        exit_code: Option<i64>,
        cleanup_grace_hours: Option<u32>,
        compact_checkout: bool,
    ) -> Result<(), BrokerError> {
        self.set_session_status_with_cleanup_and_duplicate(
            id,
            status,
            exit_code,
            cleanup_grace_hours,
            compact_checkout,
            None,
        )
    }

    pub(crate) fn set_session_status_with_cleanup_and_duplicate(
        &mut self,
        id: i64,
        status: SessionStatus,
        exit_code: Option<i64>,
        cleanup_grace_hours: Option<u32>,
        compact_checkout: bool,
        duplicate_of: Option<i64>,
    ) -> Result<(), BrokerError> {
        let now = now_ms();
        let tx = self.conn.transaction()?;
        if status == SessionStatus::Closed {
            let existing: Option<(String, String, Option<i64>)> = tx
                .query_row(
                    "SELECT cleanup_state, origin, closed_at FROM sessions WHERE id = ?1",
                    [id],
                    |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
                )
                .optional()?;
            let Some((cleanup_state, origin, closed_at)) = existing else {
                return Err(BrokerError::SessionNotFound(id));
            };
            if cleanup_state == "cleaned" {
                tx.commit()?;
                return Ok(());
            }
            // An explicit repeated close repairs a missing outbox row without
            // moving the original close timestamp or emitting duplicate
            // lifecycle events. The outbox upsert itself is idempotent.
            if cleanup_state == "closed" {
                if origin == SessionOrigin::Spawned.as_str()
                    && let (Some(grace_hours), Some(closed_at)) = (cleanup_grace_hours, closed_at)
                {
                    crate::store::cleanup_cohort::enqueue_checkout_cleanup_in_tx(
                        &tx,
                        id,
                        closed_at,
                        grace_hours,
                        compact_checkout,
                    )?;
                }
                tx.commit()?;
                return Ok(());
            }
        }
        // `closed_at` records the first close and is never moved: cleanup
        // after a state-only close, or a second close, must not overwrite it.
        // Retention and the closed-worktree grace period are measured from
        // it, and overwriting it once stamped 97 sessions' close times with
        // the minute a bulk cleanup ran.
        let (stored_status, cleanup_state, closed_at, cleanup_completed_at) = match status {
            SessionStatus::Closed => ("cleaned", "closed", Some(now), None),
            SessionStatus::Cleaned => ("cleaned", "cleaned", Some(now), Some(now)),
            _ => (status.as_str(), "open", None, None),
        };
        let changed = tx.execute(
            "UPDATE sessions SET status = ?2, exit_code = COALESCE(?3, exit_code),
                                 updated_at = ?4, cleanup_state = ?5,
                                 closed_at = COALESCE(closed_at, ?6),
                                 cleanup_completed_at = ?7
             WHERE id = ?1",
            params![
                id,
                stored_status,
                exit_code,
                now,
                cleanup_state,
                closed_at,
                cleanup_completed_at
            ],
        )?;
        if changed == 0 {
            return Err(BrokerError::SessionNotFound(id));
        }
        // A closed session has no more working time ahead of it, so its open
        // period of attention ends now. Left open, it would keep accruing
        // nothing while `session_activity_totals` reported an interval that
        // never resolves.
        if matches!(status, SessionStatus::Closed | SessionStatus::Cleaned) {
            close_open_activity_in_tx(&tx, id, now)?;
        }
        // `cleaned` is terminal (reuse_session excludes it), so the
        // session's leases can never matter again — drop them in the same
        // transaction. Without this every cleaned session leaves its last
        // implicit-lease snapshot behind forever (722 orphaned rows for
        // ~25 sessions observed in the 2026-07-17 dogfood database).
        if status.is_closed() {
            record_lease_releases_in_tx(&tx, id, None, None, now, "session_closed", true)?;
            delete_session_base_observation(&tx, id)?;
            release_checkpoint_pin_in_tx(&tx, id, now)?;
            tx.execute("DELETE FROM leases WHERE session_id = ?1", [id])?;
            tx.execute(
                "DELETE FROM session_foreign_files WHERE session_id = ?1",
                [id],
            )?;
        }
        insert_event(
            &tx,
            now,
            &format!("session.{}", status.as_str()),
            Some(id),
            exit_code
                .map(crate::events::session_exit_payload)
                .as_deref(),
        )?;
        if status == SessionStatus::Closed
            && let Some(peer) = duplicate_of
        {
            insert_event(
                &tx,
                now,
                crate::events::DUPLICATE_WORK_AVOIDED,
                Some(id),
                Some(&serde_json::json!({"other_session_id": peer}).to_string()),
            )?;
        }
        if status == SessionStatus::Closed
            && let Some(grace_hours) = cleanup_grace_hours
        {
            let (origin, closed_at): (String, i64) = tx.query_row(
                "SELECT origin, closed_at FROM sessions WHERE id = ?1",
                [id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )?;
            if origin == SessionOrigin::Spawned.as_str() {
                crate::store::cleanup_cohort::enqueue_checkout_cleanup_in_tx(
                    &tx,
                    id,
                    closed_at,
                    grace_hours,
                    compact_checkout,
                )?;
            }
        }
        tx.commit()?;
        Ok(())
    }
}
