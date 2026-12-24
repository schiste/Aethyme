//! Command outcomes, reuse and merges of sessions.

use super::*;

impl BrokerStore {
    /// Open sessions that own a guarded command whose outcome was never
    /// observed (`outcome_unknown`). Such a receipt keeps its session open
    /// whatever its age (`session_has_unresolved_operations_excluding`).
    pub(crate) fn open_sessions_with_unknown_command_outcome(
        &self,
    ) -> Result<std::collections::BTreeSet<i64>, BrokerError> {
        let mut stmt = self.conn.prepare(
            "SELECT s.id FROM sessions s
             WHERE s.cleanup_state = 'open' AND EXISTS(
                 SELECT 1 FROM guarded_exec_receipts r
                 WHERE r.session_id = s.id AND r.phase = 'outcome_unknown')",
        )?;
        let rows = stmt.query_map([], |row| row.get::<_, i64>(0))?;
        rows.collect::<Result<std::collections::BTreeSet<_>, _>>()
            .map_err(BrokerError::from)
    }

    /// Open adopted sessions whose checkout path and branch are those of an
    /// earlier session the broker spawned: a follow-up task started with
    /// `start --reuse` on a checkout the broker created, after its first
    /// session was closed.
    pub(crate) fn open_adopted_sessions_on_spawned_checkouts(
        &self,
    ) -> Result<std::collections::BTreeSet<i64>, BrokerError> {
        let mut stmt = self.conn.prepare(
            "SELECT DISTINCT a.id FROM sessions a
             JOIN sessions s
               ON s.worktree_path = a.worktree_path AND s.branch = a.branch
              AND s.origin = 'spawned' AND s.id < a.id
             WHERE a.origin = 'adopted' AND a.cleanup_state = 'open'",
        )?;
        let rows = stmt.query_map([], |row| row.get::<_, i64>(0))?;
        rows.collect::<Result<std::collections::BTreeSet<_>, _>>()
            .map_err(BrokerError::from)
    }

    /// When the session last received a follow-up task (`start --reuse`),
    /// from its latest `session.reused` event.
    pub(crate) fn session_last_reused_at(
        &self,
        session_id: i64,
    ) -> Result<Option<i64>, BrokerError> {
        self.conn
            .query_row(
                "SELECT MAX(ts) FROM events WHERE session_id = ?1 AND kind = ?2",
                params![session_id, crate::events::SESSION_REUSED],
                |row| row.get::<_, Option<i64>>(0),
            )
            .map_err(BrokerError::from)
    }

    /// Every pull request recorded for one session, as
    /// `(repository, number, merged_at)`, ordered by repository and number.
    /// `merged_at` is `None` for an open or closed-unmerged pull request and
    /// for one whose milestone is not cached; none of those is a merge.
    pub(crate) fn session_pull_request_merges(
        &self,
        session_id: i64,
    ) -> Result<Vec<(String, i64, Option<i64>)>, BrokerError> {
        let mut stmt = self.conn.prepare(
            "SELECT l.repository, l.pr_number, m.merged_at
             FROM pull_request_session_links l
             LEFT JOIN pull_request_milestones m
               ON m.repository = l.repository AND m.pr_number = l.pr_number
             WHERE l.session_id = ?1
             ORDER BY l.repository, l.pr_number",
        )?;
        let rows = stmt.query_map([session_id], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, i64>(1)?,
                row.get::<_, Option<i64>>(2)?,
            ))
        })?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(BrokerError::from)
    }
}
