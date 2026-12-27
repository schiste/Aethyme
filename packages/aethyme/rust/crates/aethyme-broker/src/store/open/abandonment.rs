//! Abandon a session only if it has not changed.

use super::*;

impl BrokerStore {
    /// A busy writer can only defer an abandonment. Roll back the probe
    /// before inspecting the checkout. The close still needs its own CAS.
    pub(crate) fn abandonment_writer_available(&mut self) -> Result<bool, BrokerError> {
        let timeout_ms: u64 = self
            .conn
            .query_row("PRAGMA busy_timeout", [], |row| row.get(0))?;
        self.conn.busy_timeout(std::time::Duration::ZERO)?;
        let result = match self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
        {
            Ok(tx) => tx.rollback().map(|()| true),
            Err(error)
                if matches!(
                    error.sqlite_error_code(),
                    Some(rusqlite::ErrorCode::DatabaseBusy | rusqlite::ErrorCode::DatabaseLocked)
                ) =>
            {
                Ok(false)
            }
            Err(error) => Err(error),
        };
        // SQLite reports zero for the broker's custom busy handler. Keep
        // a caller's explicit timeout when one replaced that handler.
        let restored = if timeout_ms == 0 {
            crate::db_busy::install_handler(&self.conn, &self.path)
        } else {
            self.conn
                .busy_timeout(std::time::Duration::from_millis(timeout_ms))
        };
        let available = result?;
        restored?;
        Ok(available)
    }

    // Each parameter is a distinct observed authority input to this transactional CAS.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn abandon_session_if_unchanged_with_cleanup_request(
        &mut self,
        expected_session: &Session,
        expected_holder_event_id: Option<i64>,
        expected_active_leases: &[Lease],
        observed_at_ms: i64,
        abandoned_payload: &str,
        cleanup_grace_hours: Option<u32>,
        compact_checkout: bool,
    ) -> Result<bool, BrokerError> {
        // Do not let a held SQLite writer lock stall an unattended maintenance
        // pass while it owns the repository lifecycle claim. This short CAS is
        // attempted once; the caller records a typed deferral and the durable
        // cursor can retry on its next lap.
        self.conn.busy_timeout(std::time::Duration::ZERO)?;
        let transition = (|| {
            let tx = self
                .conn
                .transaction_with_behavior(TransactionBehavior::Immediate)?;
            let Some(current) = tx
                .query_row(
                    &format!("{SESSION_SELECT} WHERE id = ?1"),
                    [expected_session.id],
                    session_from_row,
                )
                .optional()?
                .transpose()?
            else {
                return Ok(false);
            };
            if !session_abandonment_snapshot_matches(expected_session, &current) {
                return Ok(false);
            }

            let current_holder_event_id: Option<i64> = tx.query_row(
                "SELECT MAX(id) FROM events WHERE session_id = ?1 AND kind = ?2",
                params![expected_session.id, crate::events::SESSION_HOLDER_BOUND],
                |row| row.get(0),
            )?;
            if current_holder_event_id != expected_holder_event_id {
                return Ok(false);
            }

            let current_active_leases = {
                let mut stmt = tx.prepare(&format!(
                    "{LEASE_SELECT} WHERE session_id = ?1
                       AND released_at IS NULL
                       AND (expires_at IS NULL OR expires_at > ?2)
                     ORDER BY id"
                ))?;
                let rows =
                    stmt.query_map(params![expected_session.id, observed_at_ms], lease_from_row)?;
                let mut leases = Vec::new();
                for row in rows {
                    leases.push(row??);
                }
                leases
            };
            if current_active_leases != expected_active_leases {
                return Ok(false);
            }

            let closed_at = now_ms();
            let changed = tx.execute(
                "UPDATE sessions
                 SET status = 'cleaned', cleanup_state = 'closed',
                     closed_at = COALESCE(closed_at, ?2),
                     cleanup_completed_at = NULL, updated_at = ?2
                 WHERE id = ?1 AND status = ?3 AND cleanup_state = 'open'
                   AND created_at = ?4 AND updated_at = ?5 AND last_activity_at = ?6
                   AND pid IS ?7 AND worktree_path = ?8",
                params![
                    expected_session.id,
                    closed_at,
                    expected_session.status.as_str(),
                    expected_session.created_at,
                    expected_session.updated_at,
                    expected_session.last_activity_at,
                    expected_session.pid,
                    expected_session.worktree_path,
                ],
            )?;
            if changed != 1 {
                return Ok(false);
            }

            if expected_session.origin == SessionOrigin::Spawned
                && let Some(grace_hours) = cleanup_grace_hours
            {
                crate::store::cleanup_cohort::enqueue_checkout_cleanup_in_tx(
                    &tx,
                    expected_session.id,
                    closed_at,
                    grace_hours,
                    compact_checkout,
                )?;
            }

            insert_event(
                &tx,
                closed_at,
                "session.abandoned",
                Some(expected_session.id),
                Some(abandoned_payload),
            )?;
            close_open_activity_in_tx(&tx, expected_session.id, closed_at)?;
            record_lease_releases_in_tx(
                &tx,
                expected_session.id,
                None,
                None,
                closed_at,
                "session_abandoned",
                true,
            )?;
            delete_session_base_observation(&tx, expected_session.id)?;
            release_checkpoint_pin_in_tx(&tx, expected_session.id, closed_at)?;
            tx.execute(
                "DELETE FROM leases WHERE session_id = ?1",
                [expected_session.id],
            )?;
            tx.execute(
                "DELETE FROM session_foreign_files WHERE session_id = ?1",
                [expected_session.id],
            )?;
            insert_event(
                &tx,
                closed_at,
                "session.cleaned",
                Some(expected_session.id),
                None,
            )?;
            tx.commit()?;
            Ok(true)
        })();
        let transition = match transition {
            Err(BrokerError::Sqlite(error))
                if matches!(
                    error.sqlite_error_code(),
                    Some(rusqlite::ErrorCode::DatabaseBusy | rusqlite::ErrorCode::DatabaseLocked)
                ) =>
            {
                Err(BrokerError::SessionRetirementDatabaseBusy)
            }
            transition => transition,
        };
        crate::db_busy::install_handler(&self.conn, &self.path)?;
        transition
    }
}
