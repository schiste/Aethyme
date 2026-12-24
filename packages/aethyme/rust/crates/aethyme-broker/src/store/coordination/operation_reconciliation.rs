//! Reconcile operations whose outcome is unknown.

use super::*;

impl BrokerStore {
    /// Attach inspection evidence only to the exact operation observed before
    /// the remote read. Inspection must never overwrite a concurrent operator
    /// reconciliation or a newer inspection.
    pub(crate) fn record_unknown_operation_inspection(
        &mut self,
        expected: &CoordinatedOperation,
        details_json: &str,
    ) -> Result<Option<CoordinatedOperation>, BrokerError> {
        self.record_unknown_operation_update(expected, details_json, None)
    }

    pub(crate) fn reconcile_observed_operation(
        &mut self,
        expected: &CoordinatedOperation,
        details_json: &str,
        status: OperationStatus,
        exit_code: Option<i64>,
    ) -> Result<Option<CoordinatedOperation>, BrokerError> {
        if !matches!(
            status,
            OperationStatus::ReconciledSucceeded | OperationStatus::ReconciledFailed
        ) {
            return Ok(None);
        }
        self.record_unknown_operation_update(expected, details_json, Some((status, exit_code)))
    }

    fn record_unknown_operation_update(
        &mut self,
        expected: &CoordinatedOperation,
        details_json: &str,
        resolution: Option<(OperationStatus, Option<i64>)>,
    ) -> Result<Option<CoordinatedOperation>, BrokerError> {
        if expected.status != OperationStatus::OutcomeUnknown {
            return Ok(None);
        }
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let read = |tx: &rusqlite::Transaction<'_>| {
            tx.query_row(
                "SELECT id, session_id, provider, repository, scope, effect,
                        status, authorization_reason, command_json, pid,
                        exit_code, details_json, created_at, updated_at, finished_at,
                        host_operation_id, identity_provenance, agent_provenance_json
                 FROM coordinated_operations WHERE id = ?1",
                [expected.id],
                coordinated_operation_from_row,
            )
            .optional()
        };
        let Some(current) = read(&tx)?.transpose()? else {
            return Ok(None);
        };
        // Compare every persisted field while holding the write lock, including
        // the exact original details string and host-operation identity.
        if serde_json::to_value(&current).expect("serializing an operation")
            != serde_json::to_value(expected).expect("serializing an operation")
        {
            return Ok(None);
        }
        let now = now_ms();
        let (status, exit_code) = resolution.unwrap_or((expected.status, expected.exit_code));
        let finished_at = if resolution.is_some() {
            Some(now)
        } else {
            expected.finished_at
        };
        tx.execute(
            "UPDATE coordinated_operations SET details_json = ?2, updated_at = ?3,
                 status = ?4, exit_code = ?5, finished_at = ?6 WHERE id = ?1",
            params![
                expected.id,
                details_json,
                now,
                status.as_str(),
                exit_code,
                finished_at
            ],
        )?;
        let payload = if resolution.is_some() {
            // Only two automatic rules resolve here; anything else in the
            // new details is reported as the original observed-completion rule.
            let auto_resolved = serde_json::from_str::<serde_json::Value>(details_json)
                .ok()
                .and_then(|details| {
                    details
                        .pointer("/reconciliation/source")
                        .and_then(serde_json::Value::as_str)
                        .map(str::to_owned)
                })
                .is_some_and(|source| {
                    source == crate::events::FETCH_RECONCILED_REPEATABLE_AUTO_RESOLVED
                });
            crate::events::fetch_reconciled_payload_from(
                if auto_resolved {
                    crate::events::FETCH_RECONCILED_REPEATABLE_AUTO_RESOLVED
                } else {
                    crate::events::FETCH_RECONCILED_OBSERVED_COMPLETION
                },
                expected.id,
                &expected.repository,
                &expected.scope,
                expected.effect,
                status,
                exit_code,
            )
        } else {
            crate::events::operation_payload(
                expected.id,
                expected.provider,
                &expected.repository,
                &expected.scope,
                expected.effect,
                status,
                exit_code,
            )
        };
        let event_kind = if resolution.is_some() {
            crate::events::OPERATION_FETCH_RECONCILED
        } else {
            crate::events::OPERATION_INSPECTED
        };
        insert_event(
            &tx,
            now,
            event_kind,
            Some(expected.session_id),
            Some(&payload),
        )?;
        let updated = read(&tx)?.transpose()?;
        tx.commit()?;
        Ok(updated)
    }
}
