//! Move a coordinated operation between states.

use super::*;

impl BrokerStore {
    pub fn transition_coordinated_operation(
        &mut self,
        id: i64,
        status: OperationStatus,
        exit_code: Option<i64>,
        details_json: Option<&str>,
    ) -> Result<CoordinatedOperation, BrokerError> {
        let operation = self
            .coordinated_operation(id)?
            .ok_or(BrokerError::CoordinatedOperationNotFound(id))?;
        // Completion evidence must survive timeout and crash transitions whose
        // new details contain only a reason. Preserve this protocol key only;
        // unrelated previous output is deliberately not carried forward.
        let mut details =
            details_json.and_then(|value| serde_json::from_str::<serde_json::Value>(value).ok());
        // A push's exact plan is what lets a later write settle its unknown
        // outcome from the remote, so it survives the same way.
        let previous = operation
            .details_json
            .as_deref()
            .and_then(|value| serde_json::from_str::<serde_json::Value>(value).ok());
        // So does the provider's process identity, which a settlement must
        // prove gone before it may call the push failed.
        for key in [
            "fetch_reconciliation",
            "push_reconciliation",
            "provider_process",
        ] {
            if let Some(proof) = previous.as_ref().and_then(|value| value.get(key).cloned()) {
                let destination = details.get_or_insert_with(|| serde_json::json!({}));
                if let Some(object) = destination.as_object_mut() {
                    object.entry(key).or_insert(proof);
                }
            }
        }
        let preserved_details = details.map(|value| value.to_string());
        let details_json = preserved_details.as_deref().or(details_json);
        let now = now_ms();
        let finished_at = matches!(
            status,
            OperationStatus::Succeeded
                | OperationStatus::Failed
                | OperationStatus::OutcomeUnknown
                | OperationStatus::ReconciledSucceeded
                | OperationStatus::ReconciledFailed
        )
        .then_some(now);
        let tx = self.conn.transaction()?;
        tx.execute(
            "UPDATE coordinated_operations
             SET status = ?2, exit_code = ?3, details_json = ?4,
                 updated_at = ?5, finished_at = ?6
             WHERE id = ?1",
            params![
                id,
                status.as_str(),
                exit_code,
                details_json,
                now,
                finished_at,
            ],
        )?;
        let payload = crate::events::operation_payload(
            id,
            operation.provider,
            &operation.repository,
            &operation.scope,
            operation.effect,
            status,
            exit_code,
        );
        insert_event(
            &tx,
            now,
            &format!("operation.{}", status.as_str()),
            Some(operation.session_id),
            Some(&payload),
        )?;
        tx.commit()?;
        self.coordinated_operation(id)?
            .ok_or(BrokerError::CoordinatedOperationNotFound(id))
    }

    /// Move a prepared operation to `running` and give this run a random
    /// `run_nonce` (schema v64), in one immediate transaction with its
    /// `operation.running` event. The nonce binds an outcome journal to this
    /// one run: a journal can only ever settle the row it was written for,
    /// never a later operation that reuses the id after a database reset.
    pub(crate) fn start_coordinated_operation_run(
        &mut self,
        id: i64,
        details_json: &str,
    ) -> Result<(CoordinatedOperation, String), BrokerError> {
        let operation = self
            .coordinated_operation(id)?
            .ok_or(BrokerError::CoordinatedOperationNotFound(id))?;
        let now = now_ms();
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        tx.execute(
            "UPDATE coordinated_operations
             SET status = 'running', details_json = ?2, updated_at = ?3,
                 run_nonce = lower(hex(randomblob(16)))
             WHERE id = ?1",
            params![id, details_json, now],
        )?;
        let nonce: String = tx.query_row(
            "SELECT run_nonce FROM coordinated_operations WHERE id = ?1",
            [id],
            |row| row.get(0),
        )?;
        let payload = crate::events::operation_payload(
            id,
            operation.provider,
            &operation.repository,
            &operation.scope,
            operation.effect,
            OperationStatus::Running,
            None,
        );
        insert_event(
            &tx,
            now,
            "operation.running",
            Some(operation.session_id),
            Some(&payload),
        )?;
        tx.commit()?;
        let operation = self
            .coordinated_operation(id)?
            .ok_or(BrokerError::CoordinatedOperationNotFound(id))?;
        Ok((operation, nonce))
    }

    /// The run nonce of an operation; `None` for a row an older binary ran.
    pub(crate) fn coordinated_operation_run_nonce(
        &self,
        id: i64,
    ) -> Result<Option<String>, BrokerError> {
        Ok(self
            .conn
            .query_row(
                "SELECT run_nonce FROM coordinated_operations WHERE id = ?1",
                [id],
                |row| row.get::<_, Option<String>>(0),
            )
            .optional()?
            .flatten())
    }
}
