//! Children and open stacks.

use super::*;

impl BrokerStore {
    /// Sessions started on top of `parent_session_id`, oldest first.
    pub(crate) fn session_stack_children(
        &self,
        parent_session_id: i64,
    ) -> Result<Vec<SessionStack>, BrokerError> {
        let mut stmt = self.conn.prepare(&format!(
            "{STACK_SELECT} WHERE parent_session_id = ?1 ORDER BY session_id"
        ))?;
        let rows = stmt.query_map([parent_session_id], stack_from_row)?;
        Ok(rows.collect::<Result<Vec<_>, _>>()?)
    }

    /// Stack records whose child session is not closed, oldest first.
    pub(crate) fn open_session_stacks(&self) -> Result<Vec<SessionStack>, BrokerError> {
        let mut stmt = self.conn.prepare(&format!(
            "{STACK_SELECT} WHERE session_id IN (
                 SELECT id FROM sessions WHERE cleanup_state = 'open')
             ORDER BY session_id"
        ))?;
        let rows = stmt.query_map([], stack_from_row)?;
        Ok(rows.collect::<Result<Vec<_>, _>>()?)
    }

    /// Sessions stacked on, or started from, `branch` that are not cleaned:
    /// the same state filter as "every session cleaned", so a closed child
    /// that can still be restored keeps protecting its parent branch.
    pub(crate) fn open_sessions_stacked_on_branch(
        &self,
        branch: &str,
    ) -> Result<Vec<i64>, BrokerError> {
        let mut stmt = self.conn.prepare(
            "SELECT st.session_id FROM session_stacks st
             JOIN sessions s ON s.id = st.session_id
             WHERE (st.parent_branch = ?1 OR st.base_branch = ?1)
               AND s.cleanup_state <> 'cleaned'
             ORDER BY st.session_id",
        )?;
        let rows = stmt.query_map([branch], |row| row.get(0))?;
        Ok(rows.collect::<Result<Vec<_>, _>>()?)
    }
}
