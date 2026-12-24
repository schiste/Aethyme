//! Checkout rows and cleaned sessions.

use super::*;

impl BrokerStore {
    /// Every session's checkout path and liveness, whatever its state, and
    /// nothing else of its row: the whole-inventory artifact-use reconciler
    /// maps checkout keys back to sessions with it. A cleaned or closed
    /// session reports that state, as [`Session::status`] does.
    pub(crate) fn session_checkout_rows(&self) -> Result<Vec<SessionCheckoutRow>, BrokerError> {
        let mut stmt = self.conn.prepare(
            "SELECT s.id, s.worktree_path, s.status, s.cleanup_state, s.last_activity_at, \
                    w.witness_json \
             FROM sessions s LEFT JOIN spawned_worktree_instances w ON w.session_id = s.id",
        )?;
        let rows = stmt.query_map([], |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, String>(3)?,
                row.get::<_, i64>(4)?,
                row.get::<_, Option<String>>(5)?,
            ))
        })?;
        let mut sessions = Vec::new();
        for row in rows {
            let (_, worktree_path, status, cleanup_state, last_activity_at, witness_json) = row?;
            let witness = witness_json.and_then(|json| {
                serde_json::from_str::<crate::events::SpawnedWorktreeInstanceWitness>(&json).ok()
            });
            let cleanup_state = SessionCleanupState::parse(&cleanup_state)?;
            let status = match cleanup_state {
                SessionCleanupState::Closed => SessionStatus::Closed,
                SessionCleanupState::Cleaned => SessionStatus::Cleaned,
                SessionCleanupState::Open => SessionStatus::parse(&status)?,
            };
            sessions.push(SessionCheckoutRow {
                worktree_path,
                status,
                cleanup_state,
                last_activity_at,
                recorded_device: witness.as_ref().map(|witness| witness.worktree_device),
                recorded_volume_uuid: witness
                    .as_ref()
                    .and_then(|witness| witness.volume_uuids.as_ref())
                    .map(|uuids| uuids.worktree),
            });
        }
        Ok(sessions)
    }

    /// All sessions already closed in broker state, oldest first.
    ///
    /// Cleanup planning uses this separate query so normal live-session
    /// surfaces remain bounded to identities that can still act.
    pub fn cleaned_sessions(&self) -> Result<Vec<Session>, BrokerError> {
        let mut stmt = self.conn.prepare(&format!(
            "{SESSION_SELECT} WHERE status = 'cleaned' ORDER BY id"
        ))?;
        let rows = stmt.query_map([], session_from_row)?;
        let mut sessions = Vec::new();
        for row in rows {
            sessions.push(row??);
        }
        Ok(sessions)
    }

    pub(crate) fn cleaned_session_max_id(&self) -> Result<i64, BrokerError> {
        Ok(self.conn.query_row(
            "SELECT COALESCE(MAX(id), 0) FROM sessions WHERE status = 'cleaned'",
            [],
            |row| row.get(0),
        )?)
    }

    /// Read one bounded keyset page without decoding the rest of the history.
    pub(crate) fn cleaned_session_page(
        &self,
        after: i64,
        through: Option<i64>,
        limit: usize,
    ) -> Result<Vec<Session>, BrokerError> {
        let mut stmt = self.conn.prepare(&format!(
            "{SESSION_SELECT} WHERE status = 'cleaned' AND id > ?1
             AND (?2 IS NULL OR id <= ?2) ORDER BY id LIMIT ?3"
        ))?;
        let rows = stmt.query_map(
            params![after, through, limit.min(32) as i64],
            session_from_row,
        )?;
        let mut sessions = Vec::new();
        for row in rows {
            sessions.push(row??);
        }
        Ok(sessions)
    }
}
