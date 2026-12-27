//! Resolve a worktree's session and set its task.

use super::*;

impl BrokerStore {
    pub fn session_for_worktree(
        &self,
        worktree_path: &str,
    ) -> Result<Option<Session>, BrokerError> {
        self.conn
            .query_row(
                &format!(
                    "{SESSION_SELECT} WHERE worktree_path = ?1 AND status != 'cleaned'
                     ORDER BY id DESC LIMIT 1"
                ),
                params![worktree_path],
                session_from_row,
            )
            .optional()?
            .transpose()
    }

    /// The most recent session closed with its worktree kept at
    /// `worktree_path`, the predecessor a re-adoption succeeds (issue #294).
    pub fn closed_session_for_worktree(
        &self,
        worktree_path: &str,
    ) -> Result<Option<Session>, BrokerError> {
        self.conn
            .query_row(
                &format!(
                    "{SESSION_SELECT} WHERE worktree_path = ?1 AND cleanup_state = 'closed'
                     ORDER BY id DESC LIMIT 1"
                ),
                params![worktree_path],
                session_from_row,
            )
            .optional()?
            .transpose()
    }

    /// Change an open session's task text and nothing else: unlike reuse, the
    /// diff base and ownership stay. Returns the task it replaced. Writing the
    /// same text again records nothing.
    pub fn set_session_task(&mut self, id: i64, task: &str) -> Result<Option<String>, BrokerError> {
        let now = now_ms();
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let previous: Option<String> = tx
            .query_row(
                "SELECT task FROM sessions WHERE id = ?1 AND status != 'cleaned'",
                [id],
                |row| row.get(0),
            )
            .optional()?
            .ok_or(BrokerError::SessionNotFound(id))?;
        if previous.as_deref() == Some(task) {
            return Ok(previous);
        }
        tx.execute(
            "UPDATE sessions SET task = ?2, last_activity_at = ?3,
                                 updated_at = MAX(updated_at + 1, ?3)
             WHERE id = ?1",
            params![id, task, now],
        )?;
        insert_event(
            &tx,
            now,
            crate::events::SESSION_TASK_UPDATED,
            Some(id),
            Some(&crate::events::session_task_updated_payload(
                previous.as_deref(),
                task,
            )),
        )?;
        tx.commit()?;
        Ok(previous)
    }

    /// The task this session began with, when it was updated since. A reuse
    /// with a follow-up task begins a new one, so earlier updates are ignored.
    pub fn original_session_task(&self, id: i64) -> Result<Option<String>, BrokerError> {
        Ok(self
            .conn
            .query_row(
                "SELECT json_extract(payload_json, '$.previous') FROM events
                 WHERE session_id = ?1 AND kind = ?2
                   AND id > COALESCE((SELECT MAX(id) FROM events
                                      WHERE session_id = ?1 AND kind = ?3
                                        AND json_extract(payload_json, '$.task') IS NOT NULL), 0)
                 ORDER BY id LIMIT 1",
                params![
                    id,
                    crate::events::SESSION_TASK_UPDATED,
                    crate::events::SESSION_REUSED
                ],
                |row| row.get::<_, Option<String>>(0),
            )
            .optional()?
            .flatten())
    }
}
