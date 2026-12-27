//! Finish a session and begin finish cleanup.

use super::*;

impl BrokerStore {
    /// Atomically close a successfully finished session and persist its
    /// redacted structured handoff after snapshotting leases upstream.
    pub fn finish_session(&mut self, id: i64, handoff_payload: &str) -> Result<(), BrokerError> {
        self.finish_session_with_cleanup_request(id, handoff_payload, None, false)
    }

    pub(crate) fn finish_session_with_cleanup_request(
        &mut self,
        id: i64,
        handoff_payload: &str,
        cleanup_grace_hours: Option<u32>,
        compact_checkout: bool,
    ) -> Result<(), BrokerError> {
        let now = now_ms();
        let tx = self.conn.transaction()?;
        let changed = tx.execute(
            "UPDATE sessions
             SET status = 'cleaned', cleanup_state = 'closed', closed_at = ?2,
                 cleanup_completed_at = NULL, updated_at = ?2
             WHERE id = ?1 AND cleanup_state = 'open'",
            params![id, now],
        )?;
        if changed == 0 {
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
            if cleanup_state == "closed"
                && origin == SessionOrigin::Spawned.as_str()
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
            if cleanup_state == "closed" || cleanup_state == "cleaned" {
                tx.commit()?;
                return Ok(());
            }
            return Err(BrokerError::SessionNotOpen(id));
        }
        delete_session_base_observation(&tx, id)?;
        release_checkpoint_pin_in_tx(&tx, id, now)?;
        release_session_leases_in_tx(&tx, id, now, "finish")?;
        tx.execute(
            "DELETE FROM session_foreign_files WHERE session_id = ?1",
            [id],
        )?;
        insert_event(
            &tx,
            now,
            &format!("session.{}", SessionStatus::Closed.as_str()),
            Some(id),
            None,
        )?;
        close_open_activity_in_tx(&tx, id, now)?;
        insert_event(
            &tx,
            now,
            crate::events::SESSION_FINISHED,
            Some(id),
            Some(handoff_payload),
        )?;
        if let Some(grace_hours) = cleanup_grace_hours {
            let origin: String =
                tx.query_row("SELECT origin FROM sessions WHERE id = ?1", [id], |row| {
                    row.get(0)
                })?;
            if origin == SessionOrigin::Spawned.as_str() {
                crate::store::cleanup_cohort::enqueue_checkout_cleanup_in_tx(
                    &tx,
                    id,
                    now,
                    grace_hours,
                    compact_checkout,
                )?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    /// Durably close a session and journal that physical cleanup is about to
    /// begin. The final redacted handoff is appended separately after the Git
    /// outcome is known, so a crash leaves an explicit recoverable boundary.
    pub fn begin_finish_cleanup(
        &mut self,
        id: i64,
        cleanup_payload: &str,
    ) -> Result<(), BrokerError> {
        self.begin_finish_cleanup_with_cleanup_request(id, cleanup_payload, None, false)
    }

    pub(crate) fn begin_finish_cleanup_with_cleanup_request(
        &mut self,
        id: i64,
        cleanup_payload: &str,
        cleanup_grace_hours: Option<u32>,
        compact_checkout: bool,
    ) -> Result<(), BrokerError> {
        let now = now_ms();
        let tx = self.conn.transaction()?;
        let state: Option<String> = tx
            .query_row(
                "SELECT cleanup_state FROM sessions WHERE id = ?1",
                [id],
                |row| row.get(0),
            )
            .optional()?;
        let Some(state) = state else {
            return Err(BrokerError::SessionNotFound(id));
        };
        if state == "cleaned" {
            delete_session_base_observation(&tx, id)?;
            tx.commit()?;
            return Ok(());
        }
        if state == "open" {
            tx.execute(
                "UPDATE sessions
                 SET status = 'cleaned', cleanup_state = 'closed', closed_at = ?2,
                     cleanup_completed_at = NULL, updated_at = ?2
                 WHERE id = ?1",
                params![id, now],
            )?;
            if let Some(grace_hours) = cleanup_grace_hours {
                let origin: String =
                    tx.query_row("SELECT origin FROM sessions WHERE id = ?1", [id], |row| {
                        row.get(0)
                    })?;
                if origin == SessionOrigin::Spawned.as_str() {
                    crate::store::cleanup_cohort::enqueue_checkout_cleanup_in_tx(
                        &tx,
                        id,
                        now,
                        grace_hours,
                        compact_checkout,
                    )?;
                }
            }
            delete_session_base_observation(&tx, id)?;
            release_checkpoint_pin_in_tx(&tx, id, now)?;
            release_session_leases_in_tx(&tx, id, now, "finish")?;
            tx.execute(
                "DELETE FROM session_foreign_files WHERE session_id = ?1",
                [id],
            )?;
            insert_event(&tx, now, "session.closed", Some(id), None)?;
        } else if state == "closed"
            && let Some(grace_hours) = cleanup_grace_hours
        {
            let (origin, closed_at): (String, Option<i64>) = tx.query_row(
                "SELECT origin, closed_at FROM sessions WHERE id = ?1",
                [id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )?;
            if origin == SessionOrigin::Spawned.as_str()
                && let Some(closed_at) = closed_at
            {
                crate::store::cleanup_cohort::enqueue_checkout_cleanup_in_tx(
                    &tx,
                    id,
                    closed_at,
                    grace_hours,
                    compact_checkout,
                )?;
            }
        }
        insert_event(
            &tx,
            now,
            crate::events::SESSION_FINISH_CLEANUP_STARTED,
            Some(id),
            Some(cleanup_payload),
        )?;
        tx.commit()?;
        Ok(())
    }
}
