//! Update a stack's parent and base.

use super::*;

impl BrokerStore {
    /// Remember the parent tip a child was last told about.
    pub(crate) fn set_session_stack_parent_tip_seen(
        &mut self,
        session_id: i64,
        tip: &str,
    ) -> Result<(), BrokerError> {
        self.conn.execute(
            "UPDATE session_stacks SET last_parent_tip = ?2, updated_at = ?3
             WHERE session_id = ?1",
            params![session_id, tip, crate::clock::epoch_ms()],
        )?;
        Ok(())
    }

    /// Record what became of the parent's pull request.
    pub(crate) fn set_session_stack_parent_state(
        &mut self,
        session_id: i64,
        state: ParentState,
        pr_number: Option<i64>,
        merged_head: Option<&str>,
        merge_commit: Option<&str>,
    ) -> Result<(), BrokerError> {
        self.conn.execute(
            "UPDATE session_stacks
             SET parent_state = ?2,
                 parent_pr_number = COALESCE(?3, parent_pr_number),
                 parent_merged_head = COALESCE(?4, parent_merged_head),
                 parent_merge_commit = COALESCE(?5, parent_merge_commit),
                 updated_at = ?6
             WHERE session_id = ?1",
            params![
                session_id,
                state.as_str(),
                pr_number,
                merged_head,
                merge_commit,
                crate::clock::epoch_ms()
            ],
        )?;
        Ok(())
    }

    /// Move the branch a child's pull request targets and `sync` follows.
    pub(crate) fn set_session_stack_base(
        &mut self,
        session_id: i64,
        base_branch: &str,
    ) -> Result<(), BrokerError> {
        let now = crate::clock::epoch_ms();
        self.conn.execute(
            "UPDATE session_stacks SET base_branch = ?2, retargeted_at = ?3, updated_at = ?3
             WHERE session_id = ?1",
            params![session_id, base_branch, now],
        )?;
        Ok(())
    }
}
