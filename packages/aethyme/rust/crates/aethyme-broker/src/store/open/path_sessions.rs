//! Sessions recorded at a worktree path.

use super::*;

impl BrokerStore {
    /// Whether an open session other than `session_id` names `worktree_path`.
    pub(crate) fn other_open_session_at_path(
        &self,
        session_id: i64,
        worktree_path: &str,
    ) -> Result<bool, BrokerError> {
        self.conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM sessions
                 WHERE worktree_path = ?1 AND id <> ?2 AND cleanup_state = 'open')",
                params![worktree_path, session_id],
                |row| row.get(0),
            )
            .map_err(Into::into)
    }

    /// Whether any session row, cleaned ones included, records one of
    /// `worktree_paths`. Uses `sessions_by_worktree_path` (v65).
    pub(crate) fn any_session_records_worktree(
        &self,
        worktree_paths: &[&str],
    ) -> Result<bool, BrokerError> {
        for path in worktree_paths {
            let found = self
                .conn
                .query_row(
                    "SELECT 1 FROM sessions WHERE worktree_path = ?1 LIMIT 1",
                    params![path],
                    |_| Ok(()),
                )
                .optional()?;
            if found.is_some() {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// Every session recorded for `worktree_path`, whatever its state,
    /// oldest first. Uses `sessions_by_worktree_path` (v65).
    pub(crate) fn sessions_at_worktree_path(
        &self,
        worktree_path: &str,
    ) -> Result<Vec<Session>, BrokerError> {
        let mut stmt = self.conn.prepare(&format!(
            "{SESSION_SELECT} WHERE worktree_path = ?1 ORDER BY id"
        ))?;
        let rows = stmt.query_map(params![worktree_path], session_from_row)?;
        let mut sessions = Vec::new();
        for row in rows {
            sessions.push(row??);
        }
        Ok(sessions)
    }

    /// The latest session recorded for `worktree_path`, whatever its state.
    pub(crate) fn latest_session_for_worktree_any_state(
        &self,
        worktree_path: &str,
    ) -> Result<Option<Session>, BrokerError> {
        self.conn
            .query_row(
                &format!("{SESSION_SELECT} WHERE worktree_path = ?1 ORDER BY id DESC LIMIT 1"),
                params![worktree_path],
                session_from_row,
            )
            .optional()?
            .transpose()
    }
}
