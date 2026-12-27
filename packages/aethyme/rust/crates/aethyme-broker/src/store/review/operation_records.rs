//! Create and update coordinated operations.

use super::*;

impl BrokerStore {
    // ── coordinated operations ───────────────────────────────────────

    pub fn create_coordinated_operation(
        &mut self,
        operation: &NewCoordinatedOperation,
    ) -> Result<CoordinatedOperation, BrokerError> {
        let agent_provenance_json =
            crate::session_holder::operation_agent_provenance(self, operation.session_id)?
                .to_string();
        let now = now_ms();
        let tx = self.conn.transaction()?;
        tx.execute(
            "INSERT INTO coordinated_operations (
                 session_id, provider, repository, scope, effect, status,
                 authorization_reason, command_json, pid, created_at, updated_at,
                 host_operation_id, identity_provenance, agent_provenance_json
             ) VALUES (?1, ?2, ?3, ?4, ?5, 'prepared', ?6, ?7, ?8, ?9, ?9,
                       ?10, ?11, ?12)",
            params![
                operation.session_id,
                operation.provider.as_str(),
                operation.repository,
                operation.scope,
                operation.effect.as_str(),
                operation.authorization_reason,
                operation.command_json,
                operation.pid,
                now,
                operation.host_operation_id,
                operation.identity_provenance.as_str(),
                agent_provenance_json,
            ],
        )?;
        let id = tx.last_insert_rowid();
        let payload = crate::events::operation_payload(
            id,
            operation.provider,
            &operation.repository,
            &operation.scope,
            operation.effect,
            OperationStatus::Prepared,
            None,
        );
        insert_event(
            &tx,
            now,
            "operation.prepared",
            Some(operation.session_id),
            Some(&payload),
        )?;
        tx.commit()?;
        self.coordinated_operation(id)?
            .ok_or(BrokerError::CoordinatedOperationNotFound(id))
    }

    /// Attach durable queue-wait evidence while an operation is still
    /// prepared. The status guard makes a late diagnostic harmless if the
    /// operation acquired the lock between the observation and this update.
    pub fn annotate_prepared_operation(
        &mut self,
        id: i64,
        details_json: &str,
    ) -> Result<(), BrokerError> {
        self.conn.execute(
            "UPDATE coordinated_operations
             SET details_json = ?2, updated_at = ?3
             WHERE id = ?1 AND status = 'prepared'",
            params![id, details_json, now_ms()],
        )?;
        Ok(())
    }

    /// Refresh the liveness portion of a running operation without replacing
    /// the rest of its journal. Heartbeats are deliberately best-effort and
    /// guarded by the running status: a late heartbeat must never resurrect
    /// or overwrite the terminal outcome recorded by the operation owner.
    pub fn update_coordinated_operation_liveness(
        &mut self,
        id: i64,
        liveness: &serde_json::Value,
    ) -> Result<(), BrokerError> {
        let Some(operation) = self.coordinated_operation(id)? else {
            return Ok(());
        };
        if operation.status != OperationStatus::Running {
            return Ok(());
        }
        let mut details = operation
            .details_json
            .as_deref()
            .and_then(|details| serde_json::from_str::<serde_json::Value>(details).ok())
            .filter(serde_json::Value::is_object)
            .unwrap_or_else(|| serde_json::json!({}));
        details["operation_liveness"] = liveness.clone();
        self.conn.execute(
            "UPDATE coordinated_operations
             SET details_json = ?2, updated_at = ?3
             WHERE id = ?1 AND status = 'running'",
            params![id, details.to_string(), now_ms()],
        )?;
        Ok(())
    }

    pub fn coordinated_operation(
        &self,
        id: i64,
    ) -> Result<Option<CoordinatedOperation>, BrokerError> {
        self.conn
            .query_row(
                "SELECT id, session_id, provider, repository, scope, effect,
                        status, authorization_reason, command_json, pid,
                        exit_code, details_json,
                        created_at, updated_at, finished_at,
                        host_operation_id, identity_provenance, agent_provenance_json
                 FROM coordinated_operations WHERE id = ?1",
                [id],
                coordinated_operation_from_row,
            )
            .optional()?
            .transpose()
    }
}
