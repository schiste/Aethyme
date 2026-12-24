//! Page through open sessions.

use super::*;

impl BrokerStore {
    /// The id and checkout path of every open session (active, idle or
    /// stale). Closed and cleaned sessions are stored as `status =
    /// 'cleaned'` and are left out: their checkout is only ever removed,
    /// never put back at its path.
    pub(crate) fn open_session_worktree_paths(&self) -> Result<Vec<(i64, String)>, BrokerError> {
        let mut stmt = self
            .conn
            .prepare("SELECT id, worktree_path FROM sessions WHERE status <> 'cleaned'")?;
        let rows = stmt.query_map([], |row| {
            Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?))
        })?;
        let mut paths = Vec::new();
        for row in rows {
            paths.push(row?);
        }
        Ok(paths)
    }

    /// Recorded liveness only, without loading other sessions or worktrees.
    pub(crate) fn recorded_stale_session_count(
        &self,
        except: Option<i64>,
    ) -> Result<u64, BrokerError> {
        Ok(self.conn.query_row(
            "SELECT COUNT(*) FROM sessions WHERE status = 'stale' AND id IS NOT ?1",
            [except],
            |row| row.get(0),
        )?)
    }

    /// Highest open-session identity for bounded abandonment maintenance.
    /// The fixed high-water mark lets the caller finish a finite lap even as
    /// new sessions are inserted.
    pub(crate) fn open_session_max_id(&self) -> Result<i64, BrokerError> {
        self.conn
            .query_row(
                "SELECT COALESCE(MAX(id), 0) FROM sessions WHERE cleanup_state = 'open'",
                [],
                |row| row.get(0),
            )
            .map_err(BrokerError::from)
    }

    /// Read one bounded open-session page for abandonment maintenance. The
    /// limit is capped so callers cannot accidentally turn this into a full
    /// inventory scan.
    pub(crate) fn open_session_page(
        &self,
        after: i64,
        through: i64,
        limit: usize,
    ) -> Result<Vec<Session>, BrokerError> {
        let mut stmt = self.conn.prepare(&format!(
            "{SESSION_SELECT} WHERE cleanup_state = 'open' AND id > ?1 AND id <= ?2
             ORDER BY id LIMIT ?3"
        ))?;
        let rows = stmt.query_map(
            params![after, through, limit.clamp(1, 128) as i64],
            session_from_row,
        )?;
        let mut sessions = Vec::new();
        for row in rows {
            sessions.push(row??);
        }
        Ok(sessions)
    }
}
