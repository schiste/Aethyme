//! Read sessions and closed spawned sessions.

use super::*;

impl BrokerStore {
    pub fn session(&self, id: i64) -> Result<Session, BrokerError> {
        self.conn
            .query_row(
                &format!("{SESSION_SELECT} WHERE id = ?1"),
                [id],
                session_from_row,
            )
            .optional()?
            .ok_or(BrokerError::SessionNotFound(id))?
    }

    /// The status of every session among `ids`, as [`Self::session`] reports
    /// it (a closed or cleaned cleanup state wins over the stored status), in
    /// one query per `SESSION_STATUS_CHUNK` ids instead of one per session.
    /// An id that names no session is absent from the map. Any row that does
    /// not parse fails the whole read, so a caller that falls back to
    /// [`Self::session`] per id sees exactly the per-id answers.
    pub(crate) fn session_statuses(
        &self,
        ids: &[i64],
    ) -> Result<BTreeMap<i64, SessionStatus>, BrokerError> {
        let mut statuses = BTreeMap::new();
        for chunk in ids.chunks(SESSION_STATUS_CHUNK) {
            let placeholders = vec!["?"; chunk.len()].join(", ");
            let mut stmt = self.conn.prepare(&format!(
                "SELECT id, status, cleanup_state FROM sessions WHERE id IN ({placeholders})"
            ))?;
            let rows = stmt.query_map(rusqlite::params_from_iter(chunk.iter()), |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                ))
            })?;
            for row in rows {
                let (id, stored_status, cleanup_state) = row?;
                let status = match SessionCleanupState::parse(&cleanup_state)? {
                    SessionCleanupState::Closed => SessionStatus::Closed,
                    SessionCleanupState::Cleaned => SessionStatus::Cleaned,
                    SessionCleanupState::Open => SessionStatus::parse(&stored_status)?,
                };
                statuses.insert(id, status);
            }
        }
        Ok(statuses)
    }

    /// The non-cleaned session registered for exactly this worktree
    /// path, if any — what `adopt` consults to give a useful answer
    /// instead of a bare constraint violation.
    /// Closed spawned sessions whose checkout has not been recorded as removed,
    /// after `after_id`, oldest first, at most `limit`.
    pub(crate) fn closed_spawned_sessions_after(
        &self,
        after_id: i64,
        limit: usize,
    ) -> Result<Vec<Session>, BrokerError> {
        let mut stmt = self.conn.prepare(&format!(
            "{SESSION_SELECT} WHERE origin = 'spawned' AND cleanup_state = 'closed'
               AND id > ?1 ORDER BY id LIMIT ?2"
        ))?;
        let rows = stmt.query_map(
            params![after_id, i64::try_from(limit).unwrap_or(i64::MAX)],
            session_from_row,
        )?;
        let mut sessions = Vec::new();
        for row in rows {
            sessions.push(row??);
        }
        Ok(sessions)
    }

    /// Spawned sessions recorded as cleaned, after `after_id`, oldest first,
    /// at most `limit`: the leftover-folder lap's pages (most have no folder
    /// left; the caller checks).
    pub(crate) fn cleaned_spawned_sessions_after(
        &self,
        after_id: i64,
        limit: usize,
    ) -> Result<Vec<Session>, BrokerError> {
        let mut stmt = self.conn.prepare(&format!(
            // `+`: walk by id. The cleanup-state index would read and sort
            // every cleaned session again for each page.
            "{SESSION_SELECT} WHERE origin = 'spawned' AND +cleanup_state = 'cleaned'
               AND id > ?1 ORDER BY id LIMIT ?2"
        ))?;
        let rows = stmt.query_map(
            params![after_id, i64::try_from(limit).unwrap_or(i64::MAX)],
            session_from_row,
        )?;
        let mut sessions = Vec::new();
        for row in rows {
            sessions.push(row??);
        }
        Ok(sessions)
    }
}
