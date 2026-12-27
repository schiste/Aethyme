//! Insert and read session stacks.

use super::*;

pub(super) const STACK_SELECT: &str = "SELECT session_id, parent_session_id, parent_branch, parent_tip, \
     base_branch, parent_state, last_parent_tip, parent_pr_number, parent_merged_head, \
     parent_merge_commit, retargeted_at, created_at, updated_at FROM session_stacks";

pub(super) fn stack_from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<SessionStack> {
    let state: String = row.get(5)?;
    Ok(SessionStack {
        session_id: row.get(0)?,
        parent_session_id: row.get(1)?,
        parent_branch: row.get(2)?,
        parent_tip: row.get(3)?,
        base_branch: row.get(4)?,
        // The column's CHECK admits only known states; anything else is read
        // as `open`, the state in which nothing is retargeted automatically.
        parent_state: ParentState::parse(&state).unwrap_or(ParentState::Open),
        last_parent_tip: row.get(6)?,
        parent_pr_number: row.get(7)?,
        parent_merged_head: row.get(8)?,
        parent_merge_commit: row.get(9)?,
        retargeted_at: row.get(10)?,
        created_at: row.get(11)?,
        updated_at: row.get(12)?,
    })
}

impl BrokerStore {
    /// Record that `session_id` was started on top of `parent_session_id`.
    pub(crate) fn insert_session_stack(
        &mut self,
        session_id: i64,
        parent_session_id: i64,
        parent_branch: &str,
        parent_tip: &str,
    ) -> Result<SessionStack, BrokerError> {
        let now = crate::clock::epoch_ms();
        self.conn.execute(
            "INSERT INTO session_stacks (session_id, parent_session_id, parent_branch,
                 parent_tip, base_branch, parent_state, last_parent_tip, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?3, 'open', ?4, ?5, ?5)",
            params![
                session_id,
                parent_session_id,
                parent_branch,
                parent_tip,
                now
            ],
        )?;
        self.session_stack(session_id)?
            .ok_or(BrokerError::SessionNotFound(session_id))
    }

    /// The stack record of one session, if it was started on top of another.
    pub(crate) fn session_stack(
        &self,
        session_id: i64,
    ) -> Result<Option<SessionStack>, BrokerError> {
        Ok(self
            .conn
            .query_row(
                &format!("{STACK_SELECT} WHERE session_id = ?1"),
                [session_id],
                stack_from_row,
            )
            .optional()?)
    }
}
