//! Release leases.

use super::*;

impl BrokerStore {
    /// Release every unreleased lease kind held by `session_id` on `path`.
    /// This path-wide helper is retained for internal lifecycle operations.
    pub fn release_lease(&mut self, session_id: i64, path: &str) -> Result<(), BrokerError> {
        let now = now_ms();
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        record_lease_releases_in_tx(
            &tx,
            session_id,
            Some(path),
            None,
            now,
            "lease_released",
            true,
        )?;
        tx.execute(
            "UPDATE leases SET released_at = ?3
             WHERE session_id = ?1 AND path = ?2 AND released_at IS NULL",
            params![session_id, path, now],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Release every unreleased implicit (diff-derived) lease of the closed
    /// session `session_id`, recording each release with `reason`; explicit
    /// claims are left as they are. Returns how many were released. A
    /// closed session edits nothing, so its diff-derived leases describe no
    /// intent (`finish` releases them in the transaction that closes it).
    pub(crate) fn release_implicit_leases_of_closed_session(
        &mut self,
        session_id: i64,
        reason: &str,
    ) -> Result<usize, BrokerError> {
        let now = now_ms();
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let closed: bool = tx.query_row(
            "SELECT cleanup_state != 'open' FROM sessions WHERE id = ?1",
            params![session_id],
            |row| row.get(0),
        )?;
        if !closed {
            return Ok(0);
        }
        let ids = record_lease_releases_in_tx(
            &tx,
            session_id,
            None,
            Some("implicit"),
            now,
            reason,
            true,
        )?;
        tx.execute(
            "UPDATE leases SET released_at = ?2
             WHERE session_id = ?1 AND kind = 'implicit' AND released_at IS NULL",
            params![session_id, now],
        )?;
        tx.commit()?;
        Ok(ids.len())
    }

    /// Release every unreleased lease of the closed session `session_id`,
    /// implicit and explicit, recording each release with `reason`. The
    /// retirement deadline uses it: a closed session edits nothing, so a
    /// claim it still holds three days after the close only keeps its
    /// checkout on disk. Returns how many were released.
    pub(crate) fn release_all_leases_of_closed_session(
        &mut self,
        session_id: i64,
        reason: &str,
    ) -> Result<usize, BrokerError> {
        let now = now_ms();
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let closed: bool = tx.query_row(
            "SELECT cleanup_state != 'open' FROM sessions WHERE id = ?1",
            params![session_id],
            |row| row.get(0),
        )?;
        if !closed {
            return Ok(0);
        }
        let ids = record_lease_releases_in_tx(&tx, session_id, None, None, now, reason, true)?;
        tx.execute(
            "UPDATE leases SET released_at = ?2
             WHERE session_id = ?1 AND released_at IS NULL",
            params![session_id, now],
        )?;
        tx.commit()?;
        Ok(ids.len())
    }

    /// Release only `session_id`'s explicit claim on exactly `path`.
    /// Implicit diff-derived lease rows are left unchanged.
    pub(crate) fn release_explicit_lease(
        &mut self,
        session_id: i64,
        path: &str,
    ) -> Result<(), BrokerError> {
        let now = now_ms();
        let tx = self.conn.transaction()?;
        tx.execute(
            "UPDATE leases SET released_at = ?3
             WHERE session_id = ?1 AND path = ?2
               AND kind = 'explicit' AND released_at IS NULL",
            params![session_id, path, now],
        )?;
        insert_event(
            &tx,
            now,
            crate::events::LEASE_RELEASED,
            Some(session_id),
            Some(&crate::events::lease_path_payload(path)),
        )?;
        tx.commit()?;
        Ok(())
    }
}
