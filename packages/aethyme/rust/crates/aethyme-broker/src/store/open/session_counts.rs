//! Counts and history of spawned and closed sessions.

use super::*;

impl BrokerStore {
    /// Spawned sessions recorded as cleaned at or after `since_ms` (their
    /// cleaned time, else their close time, else their last update), at most
    /// `limit`: the sessions whose tombstones are still young.
    pub(crate) fn cleaned_spawned_sessions_since(
        &self,
        since_ms: i64,
        limit: usize,
    ) -> Result<Vec<Session>, BrokerError> {
        let mut stmt = self.conn.prepare(&format!(
            "{SESSION_SELECT} WHERE origin = 'spawned' AND cleanup_state = 'cleaned'
               AND COALESCE(cleanup_completed_at, closed_at, updated_at) >= ?1
               ORDER BY id LIMIT ?2"
        ))?;
        let rows = stmt.query_map(
            params![since_ms, i64::try_from(limit).unwrap_or(i64::MAX)],
            session_from_row,
        )?;
        let mut sessions = Vec::new();
        for row in rows {
            sessions.push(row??);
        }
        Ok(sessions)
    }

    /// Sessions created at or after `since_ms`.
    pub(crate) fn count_sessions_created_since(&self, since_ms: i64) -> Result<usize, BrokerError> {
        let count: i64 = self.conn.query_row(
            "SELECT COUNT(*) FROM sessions WHERE created_at >= ?1",
            params![since_ms],
            |row| row.get(0),
        )?;
        Ok(usize::try_from(count).unwrap_or(0))
    }

    /// Spawned sessions that are no longer open (closed or cleaned), oldest
    /// close first, at most `limit`: the strip pass's candidates, whose
    /// checkout folders may still exist.
    pub(crate) fn closed_spawned_sessions_oldest_closed_first(
        &self,
        limit: usize,
    ) -> Result<Vec<Session>, BrokerError> {
        let mut stmt = self.conn.prepare(&format!(
            "{SESSION_SELECT} WHERE origin = 'spawned' AND cleanup_state IN ('closed', 'cleaned')
               ORDER BY COALESCE(closed_at, updated_at), id LIMIT ?1"
        ))?;
        let rows = stmt.query_map(
            params![i64::try_from(limit).unwrap_or(i64::MAX)],
            session_from_row,
        )?;
        let mut sessions = Vec::new();
        for row in rows {
            sessions.push(row??);
        }
        Ok(sessions)
    }

    /// Sessions whose close was recorded at or after `since_ms`.
    pub(crate) fn count_sessions_closed_since(&self, since_ms: i64) -> Result<usize, BrokerError> {
        let count: i64 = self.conn.query_row(
            "SELECT COUNT(*) FROM sessions WHERE closed_at IS NOT NULL AND closed_at >= ?1",
            params![since_ms],
            |row| row.get(0),
        )?;
        Ok(usize::try_from(count).unwrap_or(0))
    }
}
