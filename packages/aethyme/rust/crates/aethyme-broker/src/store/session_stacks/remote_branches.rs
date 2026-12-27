//! Candidates and decisions for remote branch cleanup.

use super::*;

/// One decision of the remote session-branch cleanup lane, as recorded.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RemoteBranchDecisionRow<'a> {
    pub session_id: i64,
    pub branch: &'a str,
    /// `deleted`, `absent`, `kept` or `failed`.
    pub outcome: &'a str,
    pub reason: &'a str,
    pub pr_number: Option<i64>,
    pub expected_oid: Option<&'a str>,
}

impl BrokerStore {
    /// Cleaned sessions on `agent/*` branches whose remote branch has no
    /// final decision yet (never decided, kept or failed), least recently
    /// decided first, at most `limit`, one row per branch.
    pub(crate) fn remote_branch_cleanup_candidates(
        &self,
        limit: usize,
    ) -> Result<Vec<(i64, String)>, BrokerError> {
        let mut stmt = self.conn.prepare(
            "SELECT MAX(s.id), s.branch FROM sessions s
             LEFT JOIN remote_branch_cleanup r ON r.session_id = s.id
             WHERE s.cleanup_state = 'cleaned' AND s.branch LIKE 'agent/%'
               AND (r.session_id IS NULL OR r.outcome IN ('kept', 'failed'))
             GROUP BY s.branch
             ORDER BY MIN(COALESCE(r.decided_at, 0)), MAX(s.id)
             LIMIT ?1",
        )?;
        let rows = stmt.query_map([i64::try_from(limit).unwrap_or(i64::MAX)], |row| {
            Ok((row.get(0)?, row.get(1)?))
        })?;
        Ok(rows.collect::<Result<Vec<_>, _>>()?)
    }

    /// How many distinct cleaned `agent/*` branches still await a final
    /// decision: the backlog the cleanup lane works through.
    pub(crate) fn remote_branch_cleanup_backlog(&self) -> Result<u64, BrokerError> {
        let count: i64 = self.conn.query_row(
            "SELECT COUNT(DISTINCT s.branch) FROM sessions s
             LEFT JOIN remote_branch_cleanup r ON r.session_id = s.id
             WHERE s.cleanup_state = 'cleaned' AND s.branch LIKE 'agent/%'
               AND (r.session_id IS NULL OR r.outcome IN ('kept', 'failed'))",
            [],
            |row| row.get(0),
        )?;
        Ok(u64::try_from(count).unwrap_or(0))
    }

    /// Whether every session that ever worked on `branch` is cleaned.
    pub(crate) fn every_session_on_branch_cleaned(
        &self,
        branch: &str,
    ) -> Result<bool, BrokerError> {
        let open: i64 = self.conn.query_row(
            "SELECT COUNT(*) FROM sessions WHERE branch = ?1 AND cleanup_state <> 'cleaned'",
            [branch],
            |row| row.get(0),
        )?;
        Ok(open == 0)
    }

    /// Record one decision, counting attempts per session.
    pub(crate) fn record_remote_branch_decision(
        &mut self,
        decision: &RemoteBranchDecisionRow<'_>,
    ) -> Result<(), BrokerError> {
        self.conn.execute(
            "INSERT INTO remote_branch_cleanup (session_id, branch, outcome, reason, pr_number,
                 expected_oid, attempts, decided_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, 1, ?7)
             ON CONFLICT (session_id) DO UPDATE SET
                 branch = excluded.branch,
                 outcome = excluded.outcome,
                 reason = excluded.reason,
                 pr_number = excluded.pr_number,
                 expected_oid = excluded.expected_oid,
                 attempts = remote_branch_cleanup.attempts + 1,
                 decided_at = excluded.decided_at",
            params![
                decision.session_id,
                decision.branch,
                decision.outcome,
                decision.reason,
                decision.pr_number,
                decision.expected_oid,
                crate::clock::epoch_ms()
            ],
        )?;
        Ok(())
    }
}
