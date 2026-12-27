//! The sessions that own a pull request.

use super::*;

impl BrokerStore {
    /// The head commits recorded for the session's merged pull requests: what
    /// merged, for asking whether a branch tip is contained in it.
    pub(crate) fn merged_pull_request_heads(
        &self,
        session_id: i64,
    ) -> Result<Vec<String>, BrokerError> {
        let mut stmt = self.conn.prepare(
            "SELECT o.head_commit
             FROM pull_request_session_links l
             JOIN pull_request_milestones m
               ON m.repository = l.repository AND m.pr_number = l.pr_number
             JOIN pull_request_observations o
               ON o.repository = l.repository AND o.pr_number = l.pr_number
             WHERE l.session_id = ?1 AND m.merged_at IS NOT NULL
             ORDER BY l.repository, l.pr_number",
        )?;
        let rows = stmt.query_map([session_id], |row| row.get::<_, String>(0))?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(BrokerError::from)
    }

    /// Sessions linked to one pull request.
    pub fn pull_request_sessions(
        &self,
        repository: &str,
        pr_number: i64,
    ) -> Result<Vec<i64>, BrokerError> {
        let mut stmt = self.conn.prepare(
            "SELECT session_id FROM pull_request_session_links
             WHERE repository = ?1 AND pr_number = ?2 ORDER BY session_id",
        )?;
        let rows = stmt.query_map(params![repository, pr_number], |row| row.get(0))?;
        Ok(rows.collect::<Result<Vec<_>, _>>()?)
    }

    /// Bounded, indexed ownership evidence for cached PR status advice.
    /// The extra row lets the caller reject incomplete owner sets.
    pub(crate) fn pull_request_owner_cleanup_states(
        &self,
        repository: &str,
        pr_number: i64,
    ) -> Result<Vec<(i64, Option<SessionCleanupState>)>, BrokerError> {
        let mut stmt = self.conn.prepare(
            "SELECT l.session_id, s.cleanup_state
             FROM pull_request_session_links l LEFT JOIN sessions s ON s.id = l.session_id
             WHERE l.repository = ?1 AND l.pr_number = ?2
             ORDER BY l.session_id LIMIT 101",
        )?;
        let rows = stmt.query_map(params![repository, pr_number], |row| {
            Ok((row.get::<_, i64>(0)?, row.get::<_, Option<String>>(1)?))
        })?;
        rows.collect::<Result<Vec<_>, _>>()?
            .into_iter()
            .map(|(id, state)| {
                Ok((
                    id,
                    state
                        .as_deref()
                        .map(SessionCleanupState::parse)
                        .transpose()?,
                ))
            })
            .collect()
    }
}
