//! What a finished session left behind.

use super::*;

impl BrokerStore {
    /// Latest durable intent for an explicit finish cleanup. Older events
    /// remain readable, but their missing recovery proof cannot authorize
    /// resuming a worktree whose contents have already changed.
    pub fn latest_session_finish_cleanup_started_event(
        &self,
        id: i64,
    ) -> Result<Option<Event>, BrokerError> {
        self.conn
            .query_row(
                "SELECT id, schema_version, ts, kind, session_id, payload_json
                 FROM events
                 WHERE session_id = ?1 AND kind = ?2
                 ORDER BY id DESC LIMIT 1",
                params![id, crate::events::SESSION_FINISH_CLEANUP_STARTED],
                event_from_row,
            )
            .optional()
            .map_err(BrokerError::from)
    }

    pub fn record_finished_handoff(
        &mut self,
        id: i64,
        handoff_payload: &str,
    ) -> Result<(), BrokerError> {
        let now = now_ms();
        let tx = self.conn.transaction()?;
        let exists: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM sessions WHERE id = ?1)",
            [id],
            |row| row.get(0),
        )?;
        if !exists {
            return Err(BrokerError::SessionNotFound(id));
        }
        insert_event(
            &tx,
            now,
            crate::events::SESSION_FINISHED,
            Some(id),
            Some(handoff_payload),
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Replace the adoption-time foreign-file snapshot for a session.
    /// These are files that were already untracked when the session began,
    /// so later submit/exec checks can distinguish "mine" from inherited
    /// worktree clutter.
    pub fn set_session_foreign_files(
        &mut self,
        session_id: i64,
        paths: &[String],
    ) -> Result<(), BrokerError> {
        let now = now_ms();
        let tx = self.conn.transaction()?;
        tx.execute(
            "DELETE FROM session_foreign_files WHERE session_id = ?1",
            [session_id],
        )?;
        {
            let mut stmt = tx.prepare(
                "INSERT INTO session_foreign_files (session_id, path, created_at)
                 VALUES (?1, ?2, ?3)",
            )?;
            for path in paths {
                stmt.execute(params![session_id, path, now])?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    /// Adoption-time untracked paths recorded for one session.
    pub fn session_foreign_files(&self, session_id: i64) -> Result<Vec<String>, BrokerError> {
        let mut stmt = self.conn.prepare(
            "SELECT path FROM session_foreign_files
             WHERE session_id = ?1
             ORDER BY path",
        )?;
        let rows = stmt.query_map([session_id], |row| row.get::<_, String>(0))?;
        let mut paths = Vec::new();
        for row in rows {
            paths.push(row?);
        }
        Ok(paths)
    }
}
