//! Claim leases.

use super::*;

impl BrokerStore {
    // ── leases ────────────────────────────────────────────────────────

    /// Replace a session's implicit (diff-derived) leases with `paths`.
    /// Explicit leases are untouched.
    pub fn set_implicit_leases(
        &mut self,
        session_id: i64,
        paths: &[String],
    ) -> Result<(), BrokerError> {
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        replace_implicit_leases_in_tx(&tx, session_id, paths, now_ms())?;
        tx.commit()?;
        Ok(())
    }

    /// Replace multiple sessions' inferred leases atomically in one write transaction.
    pub(crate) fn set_implicit_leases_batch(
        &mut self,
        sessions: &[(i64, Vec<String>)],
    ) -> Result<(), BrokerError> {
        if sessions.is_empty() {
            return Ok(());
        }
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let now = now_ms();
        for (session_id, paths) in sessions {
            replace_implicit_leases_in_tx(&tx, *session_id, paths, now)?;
        }
        tx.commit()?;
        Ok(())
    }

    /// Claim an explicit lease. `ttl_ms = None` means no expiry.
    pub fn claim_lease(
        &mut self,
        session_id: i64,
        path: &str,
        ttl_ms: Option<i64>,
    ) -> Result<Lease, BrokerError> {
        let now = now_ms();
        let expires_at = ttl_ms.map(|ttl| now + ttl);
        let tx = self.conn.transaction()?;
        tx.execute(
            "INSERT INTO leases (session_id, path, kind, created_at, expires_at)
             VALUES (?1, ?2, 'explicit', ?3, ?4)
             ON CONFLICT (session_id, path, kind)
             DO UPDATE SET created_at = excluded.created_at,
                           expires_at = excluded.expires_at,
                           released_at = NULL",
            params![session_id, path, now, expires_at],
        )?;
        insert_event(
            &tx,
            now,
            crate::events::LEASE_CLAIMED,
            Some(session_id),
            Some(&crate::events::lease_path_payload(path)),
        )?;
        tx.commit()?;
        let lease = self.conn.query_row(
            &format!("{LEASE_SELECT} WHERE session_id = ?1 AND path = ?2 AND kind = 'explicit'"),
            params![session_id, path],
            lease_from_row,
        )??;
        Ok(lease)
    }

    /// Release `session_id`'s leases on exactly `path` for `reason`, audited
    /// like a finish release (lease id and generation on the record). Rows
    /// stay, marked released. Returns the released lease ids.
    pub fn release_lease_for(
        &mut self,
        session_id: i64,
        path: &str,
        reason: &str,
    ) -> Result<Vec<i64>, BrokerError> {
        let now = now_ms();
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let ids =
            record_lease_releases_in_tx(&tx, session_id, Some(path), None, now, reason, true)?;
        tx.execute(
            "UPDATE leases SET released_at = ?3
             WHERE session_id = ?1 AND path = ?2 AND released_at IS NULL",
            params![session_id, path, now],
        )?;
        tx.commit()?;
        Ok(ids)
    }
}
