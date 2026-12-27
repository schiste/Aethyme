//! Which sessions have merged or unmerged pull requests.

use super::*;

type AuditedPullRequestLink = (i64, String, i64, Option<String>, Option<i64>, Option<i64>);

impl BrokerStore {
    /// Recorded links only; an empty result does not prove no PR exists.
    pub(crate) fn audit_pull_request_links(
        &self,
    ) -> Result<Vec<AuditedPullRequestLink>, BrokerError> {
        let mut stmt = self.conn.prepare(
            "SELECT l.session_id, l.repository, l.pr_number, o.state, o.observed_at, m.merged_at
             FROM pull_request_session_links l
             LEFT JOIN pull_request_observations o ON o.repository = l.repository AND o.pr_number = l.pr_number
             LEFT JOIN pull_request_milestones m ON m.repository = l.repository AND m.pr_number = l.pr_number
             ORDER BY l.session_id, l.repository, l.pr_number",
        )?;
        let rows = stmt.query_map([], |row| {
            Ok((
                row.get(0)?,
                row.get(1)?,
                row.get(2)?,
                row.get(3)?,
                row.get(4)?,
                row.get(5)?,
            ))
        })?;
        Ok(rows.collect::<Result<Vec<_>, _>>()?)
    }

    /// A recorded unresolved PR link must prevent early session retirement.
    /// Missing observations are not evidence of a merged pull request.
    pub(crate) fn session_has_unmerged_pull_request_link(
        &self,
        session_id: i64,
    ) -> Result<bool, BrokerError> {
        self.conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM pull_request_session_links l
             LEFT JOIN pull_request_milestones m ON m.repository = l.repository AND m.pr_number = l.pr_number
             WHERE l.session_id = ?1 AND m.merged_at IS NULL)",
            [session_id], |row| row.get(0),
        ).map_err(Into::into)
    }

    /// Whether the cached pull-request listing records a merged pull request
    /// linked to the session. Read from the milestones the PR watch keeps, so
    /// asking costs no provider call; it only steers the landing search, and
    /// never stands in for the Git landing proof.
    pub(crate) fn session_has_merged_pull_request_link(
        &self,
        session_id: i64,
    ) -> Result<bool, BrokerError> {
        self.conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM pull_request_session_links l
                 JOIN pull_request_milestones m
                   ON m.repository = l.repository AND m.pr_number = l.pr_number
                 WHERE l.session_id = ?1 AND m.merged_at IS NOT NULL)",
                [session_id],
                |row| row.get(0),
            )
            .map_err(Into::into)
    }

    /// Open sessions linked to a pull request the cached provider data
    /// records as merged, oldest first. Ordering evidence only: the landed
    /// lane still proves each one.
    pub(crate) fn open_sessions_with_merged_pull_request(&self) -> Result<Vec<i64>, BrokerError> {
        let mut stmt = self.conn.prepare(
            "SELECT DISTINCT l.session_id FROM pull_request_session_links l
             JOIN pull_request_milestones m
               ON m.repository = l.repository AND m.pr_number = l.pr_number
             JOIN sessions s ON s.id = l.session_id
             WHERE m.merged_at IS NOT NULL AND s.cleanup_state = 'open'
             ORDER BY l.session_id",
        )?;
        let rows = stmt.query_map([], |row| row.get::<_, i64>(0))?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(BrokerError::from)
    }
}
