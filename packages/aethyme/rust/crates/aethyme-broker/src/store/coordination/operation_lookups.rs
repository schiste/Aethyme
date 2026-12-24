//! Find coordinated operations by session and host.

use super::*;

impl BrokerStore {
    /// Most recent coordinated operations for a report, newest first.
    /// When a session is selected, unrelated operations stay out of the
    /// snapshot rather than broadening its diagnostic scope.
    pub(crate) fn recent_coordinated_operations(
        &self,
        limit: i64,
        session_id: Option<i64>,
    ) -> Result<Vec<CoordinatedOperation>, BrokerError> {
        let mut stmt = self.conn.prepare(
            "SELECT id, session_id, provider, repository, scope, effect,
                    status, authorization_reason, command_json, pid,
                    exit_code, details_json,
                    created_at, updated_at, finished_at,
                    host_operation_id, identity_provenance, agent_provenance_json
             FROM coordinated_operations
             WHERE (?2 IS NULL OR session_id = ?2)
             ORDER BY id DESC LIMIT ?1",
        )?;
        let rows = stmt.query_map(params![limit, session_id], coordinated_operation_from_row)?;
        let mut operations = Vec::new();
        for row in rows {
            operations.push(row??);
        }
        Ok(operations)
    }

    /// `details_json` of this session's succeeded Git writes to `repository`
    /// whose journal mentions `oid`, newest first. `broker push` reads the
    /// exact push plan out of them to prove a remote tip is this session's
    /// own push. The unary pluses keep the planner on the per-session index,
    /// so the read stays proportional to one session's operations.
    pub(crate) fn session_git_write_details_mentioning(
        &self,
        session_id: i64,
        repository: &str,
        oid: &str,
    ) -> Result<Vec<String>, BrokerError> {
        let mut stmt = self.conn.prepare(
            "SELECT details_json FROM coordinated_operations
             WHERE session_id = ?1
               AND +repository = ?2
               AND provider = 'git'
               AND +status = 'succeeded'
               AND effect <> 'read'
               AND details_json IS NOT NULL
               AND instr(details_json, ?3) > 0
             ORDER BY id DESC",
        )?;
        let rows = stmt.query_map(params![session_id, repository, oid], |row| {
            row.get::<_, String>(0)
        })?;
        let mut details = Vec::new();
        for row in rows {
            details.push(row?);
        }
        Ok(details)
    }

    /// The host operation is only known once the lock is held, but the record is
    /// created before queueing, so the link is attached rather than inserted.
    pub fn attach_host_operation(
        &mut self,
        id: i64,
        host_operation_id: &str,
    ) -> Result<(), BrokerError> {
        self.conn.execute(
            "UPDATE coordinated_operations SET host_operation_id = ?2, updated_at = ?3
             WHERE id = ?1",
            params![id, host_operation_id, now_ms()],
        )?;
        Ok(())
    }

    /// Unresolved write operations across every repository, oldest first.
    ///
    /// `unresolved_coordinated_operations` answers "what holds this one
    /// repository's lock", which is the question the lock itself asks. Status
    /// needs the other question -- "is anything queued anywhere" -- because a
    /// blocked caller cannot report on itself: it is parked inside a command
    /// that never returns, and the one wait notice it printed went to stderr
    /// before the hang (issue #147).
    pub fn pending_coordinated_operations(&self) -> Result<Vec<CoordinatedOperation>, BrokerError> {
        let mut stmt = self.conn.prepare(
            "SELECT id, session_id, provider, repository, scope, effect,
                    status, authorization_reason, command_json, pid,
                    exit_code, details_json,
                    created_at, updated_at, finished_at,
                    host_operation_id, identity_provenance, agent_provenance_json
             FROM coordinated_operations
             WHERE effect <> 'read'
               AND status IN ('prepared', 'running', 'outcome_unknown')
             ORDER BY id",
        )?;
        let rows = stmt.query_map([], coordinated_operation_from_row)?;
        let mut operations = Vec::new();
        for row in rows {
            operations.push(row??);
        }
        Ok(operations)
    }
}
