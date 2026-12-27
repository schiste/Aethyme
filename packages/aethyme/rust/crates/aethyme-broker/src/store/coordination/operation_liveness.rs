//! Liveness evidence for running operations.

use super::*;

impl BrokerStore {
    /// The session's coordinated writes still marked `running` that have not
    /// been updated since `updated_before`: candidates for an owner that
    /// died. Read-only; the caller proves the process gone.
    pub(crate) fn running_operations_quiet_before(
        &self,
        session_id: i64,
        updated_before: i64,
    ) -> Result<Vec<CoordinatedOperation>, BrokerError> {
        let mut stmt = self.conn.prepare(
            "SELECT id, session_id, provider, repository, scope, effect,
                    status, authorization_reason, command_json, pid,
                    exit_code, details_json,
                    created_at, updated_at, finished_at,
                    host_operation_id, identity_provenance, agent_provenance_json
             FROM coordinated_operations
             WHERE session_id = ?1 AND effect <> 'read'
               AND status = 'running' AND finished_at IS NULL
               AND updated_at < ?2
             ORDER BY id",
        )?;
        let rows = stmt.query_map(
            params![session_id, updated_before],
            coordinated_operation_from_row,
        )?;
        let mut operations = Vec::new();
        for row in rows {
            operations.push(row??);
        }
        Ok(operations)
    }

    /// Whether `operation.orphaned_running` was already recorded for it.
    pub(crate) fn operation_orphaned_event_recorded(
        &self,
        session_id: i64,
        operation_id: i64,
    ) -> Result<bool, BrokerError> {
        self.conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM events
                     WHERE kind = ?1 AND session_id = ?2
                       AND json_extract(payload_json, '$.operation_id') = ?3)",
                params![
                    crate::events::OPERATION_ORPHANED_RUNNING,
                    session_id,
                    operation_id
                ],
                |row| row.get(0),
            )
            .map_err(BrokerError::from)
    }

    /// Persist the child-owner witness without resurrecting a concurrently
    /// reconciled operation or overwriting heartbeat/progress fields.
    pub(crate) fn record_fetch_observation(
        &mut self,
        id: i64,
        journal: &str,
    ) -> Result<bool, BrokerError> {
        let changed = self.conn.execute(
            "UPDATE coordinated_operations SET details_json = json_set(COALESCE(details_json, '{}'),
                 '$.fetch_reconciliation', json(?2)), updated_at = ?3
             WHERE id = ?1 AND status = 'running'",
            params![id, journal, now_ms()],
        )?;
        Ok(changed == 1)
    }

    /// Persist the identity of the process carrying out a running operation
    /// (pid, process group and start token), without resurrecting a
    /// concurrently reconciled operation or overwriting other fields.
    pub(crate) fn record_provider_process(
        &mut self,
        id: i64,
        identity: &str,
    ) -> Result<bool, BrokerError> {
        let changed = self.conn.execute(
            "UPDATE coordinated_operations SET details_json = json_set(COALESCE(details_json, '{}'),
                 '$.provider_process', json(?2)), updated_at = ?3
             WHERE id = ?1 AND status = 'running'",
            params![id, identity, now_ms()],
        )?;
        Ok(changed == 1)
    }
}
