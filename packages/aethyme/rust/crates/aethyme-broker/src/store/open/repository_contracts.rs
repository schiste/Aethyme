//! Worktree paths, repository contracts and activity.

use super::super::live_session_sql::MISSING_CONTRACT_TAIL;
use super::*;

impl BrokerStore {
    /// Recovery needs all roots, including owners outside the current page.
    pub(crate) fn session_worktree_paths(&self) -> Result<Vec<String>, BrokerError> {
        let mut stmt = self
            .conn
            .prepare("SELECT DISTINCT worktree_path FROM sessions")?;
        let rows = stmt.query_map([], |row| row.get(0))?;
        Ok(rows.collect::<Result<Vec<_>, _>>()?)
    }

    pub(crate) fn sessions_missing_repository_contract(&self) -> Result<Vec<Session>, BrokerError> {
        let mut stmt = self
            .conn
            .prepare(&format!("{SESSION_SELECT} {MISSING_CONTRACT_TAIL}"))?;
        let rows = stmt.query_map([], session_from_row)?;
        let mut sessions = Vec::new();
        for row in rows {
            sessions.push(row??);
        }
        Ok(sessions)
    }

    /// Fill the repository contract for a live pre-v9 session exactly once.
    /// The deployment digest is the presence marker because repository schema
    /// and gate digest are both legitimately nullable.
    pub fn backfill_session_repository_contract(
        &mut self,
        id: i64,
        contract: &crate::RepositoryContract,
    ) -> Result<bool, BrokerError> {
        let changed = self.conn.execute(
            "UPDATE sessions
             SET repository_schema = ?2, deployment_state_digest = ?3,
                 aethyme_version = ?4, gate_definition_digest = ?5,
                 repository_contract_backfilled = 1, updated_at = ?6
             WHERE id = ?1 AND status != 'cleaned' AND deployment_state_digest IS NULL",
            params![
                id,
                contract.repository_schema,
                contract.deployment_state_digest,
                contract.aethyme_version,
                contract.gate_definition_digest,
                now_ms(),
            ],
        )?;
        Ok(changed == 1)
    }

    pub fn touch_session_activity(&mut self, id: i64, at_ms: i64) -> Result<(), BrokerError> {
        let changed = self.conn.execute(
            "UPDATE sessions SET last_activity_at = ?2,
                                 updated_at = MAX(updated_at + 1, ?3)
             WHERE id = ?1 AND cleanup_state = 'open' AND status != 'cleaned'",
            params![id, at_ms, now_ms()],
        )?;
        if changed == 0 {
            let exists: bool = self.conn.query_row(
                "SELECT EXISTS(SELECT 1 FROM sessions WHERE id = ?1)",
                [id],
                |row| row.get(0),
            )?;
            return Err(if exists {
                BrokerError::SessionNotOpen(id)
            } else {
                BrokerError::SessionNotFound(id)
            });
        }
        Ok(())
    }
}
