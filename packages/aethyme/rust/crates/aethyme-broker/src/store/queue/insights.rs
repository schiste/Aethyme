//! Rows behind the insight reports.

use super::*;

impl BrokerStore {
    /// Session rows for the insights funnel, newest first.
    ///
    /// A deliberately narrow projection rather than [`Session`]: the funnel
    /// needs identity, origin, and two timestamps, and pulling task text, work
    /// paths, commands, log paths, and agent identities into a reporting query
    /// would put every one of those fields one refactor away from a serialized
    /// report. `agent_identity` in particular is not selected — see
    /// [`crate::insights`].
    ///
    /// `in_flight` is derived rather than stored: a session is in flight when
    /// it is live and has queue work that has not reached a terminal status.
    pub fn insight_session_rows(&self) -> Result<Vec<crate::InsightSessionRow>, BrokerError> {
        let mut stmt = self.conn.prepare(
            "SELECT s.id, s.origin, s.created_at, s.closed_at,
                    s.cleanup_state = 'open' AND s.closed_at IS NULL
                    AND EXISTS(SELECT 1 FROM merge_queue q
                           WHERE q.session_id = s.id
                             AND q.status IN ('submitted','simulating','verified')) AS in_flight
             FROM sessions s
             ORDER BY s.created_at DESC",
        )?;
        // The origin string is parsed through the same `parse` the rest of the
        // store uses, and an unrecognized value is an error rather than a
        // default: a CHECK constraint makes it unreachable, and silently
        // reporting an adopted session as spawned would be a wrong answer
        // instead of a loud one.
        let rows = stmt.query_map([], |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, i64>(2)?,
                row.get::<_, Option<i64>>(3)?,
                row.get::<_, i64>(4)? != 0,
            ))
        })?;
        let mut sessions = Vec::new();
        for row in rows {
            let (session_id, origin, created_at, closed_at, in_flight) = row?;
            sessions.push(crate::InsightSessionRow {
                session_id,
                origin: SessionOrigin::parse(&origin)?,
                created_at,
                closed_at,
                in_flight,
            });
        }
        Ok(sessions)
    }

    pub fn insight_gate_rows(
        &self,
        since_ms: i64,
    ) -> Result<Vec<crate::InsightGateRow>, BrokerError> {
        self.insight_gate_rows_until(since_ms, i64::MAX)
    }

    pub fn insight_operation_counts(&self, since_ms: i64) -> Result<(u64, u64, u64), BrokerError> {
        self.insight_operation_counts_until(since_ms, i64::MAX)
    }

    /// Every recorded pull request milestone, with its linked sessions.
    pub fn pull_request_milestones(&self) -> Result<Vec<PullRequestMilestoneRow>, BrokerError> {
        let mut stmt = self.conn.prepare(
            "SELECT repository, pr_number, opened_at, merged_at
             FROM pull_request_milestones
             ORDER BY COALESCE(merged_at, opened_at, first_seen_at)",
        )?;
        let rows = stmt.query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, i64>(1)?,
                row.get::<_, Option<i64>>(2)?,
                row.get::<_, Option<i64>>(3)?,
            ))
        })?;
        Ok(rows.collect::<Result<Vec<_>, _>>()?)
    }
}
