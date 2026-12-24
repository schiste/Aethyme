//! Resolving operation blockers.

use super::*;

impl Broker {
    pub(super) fn unblock_operation(
        &mut self,
        request: &UnblockRequest,
        id: i64,
    ) -> Result<UnblockOutcome, BrokerOpError> {
        let operation = self
            .store()
            .coordinated_operation(id)?
            .ok_or(crate::BrokerError::CoordinatedOperationNotFound(id))?;
        if operation.status != OperationStatus::OutcomeUnknown {
            return Ok(refuse(
                request,
                BlockerKind::Operation,
                format!(
                    "operation {id} is {}, not outcome_unknown; it blocks nothing",
                    operation.status.as_str()
                ),
                Vec::new(),
                false,
            ));
        }
        let Some((succeeded, reason)) = outcome_and_reason(request) else {
            return Ok(needs_outcome(request, BlockerKind::Operation));
        };
        let report = self.reconcile_coordinated_operation(id, succeeded, &reason)?;
        Ok(UnblockOutcome::Cleared(UnblockReport {
            id: request.id.clone(),
            kind: BlockerKind::Operation,
            cleared: true,
            still_blocked_by: Vec::new(),
            action: format!(
                "operation {} reconciled as {}{}",
                report.operation.id,
                report.operation.status.as_str(),
                report
                    .operation
                    .host_operation_id
                    .as_deref()
                    .map(|hex| format!(" together with host operation {hex}"))
                    .unwrap_or_default()
            ),
        }))
    }

    pub(super) fn unblock_host_operation(
        &mut self,
        request: &UnblockRequest,
        hex: &str,
    ) -> Result<UnblockOutcome, BrokerOpError> {
        let database = self.host_operation_database_path()?;
        let operation = crate::host_operation(&database, hex)?
            .ok_or_else(|| crate::HostOperationError::NotFound(hex.into()))?;
        // The host database is shared by every repository on this host. Only an
        // operation on one of this repository's remotes may be decided from
        // here; otherwise any clone could lift another repository's barrier.
        if !remote_key_matches(&self.repository_coordination_keys(), &operation.remote_key) {
            return Ok(refuse(
                request,
                BlockerKind::HostOperation,
                format!(
                    "host operation {hex} targets {}, which is not a remote of this repository; \
                     reconcile it from a checkout of that repository",
                    operation.remote_key
                ),
                Vec::new(),
                false,
            ));
        }
        if !matches!(
            operation.status,
            OperationStatus::Prepared | OperationStatus::Running | OperationStatus::OutcomeUnknown
        ) {
            return Ok(refuse(
                request,
                BlockerKind::HostOperation,
                format!(
                    "host operation {hex} is {}; it blocks nothing",
                    operation.status.as_str()
                ),
                Vec::new(),
                false,
            ));
        }
        if operation.status == OperationStatus::Running
            && process_alive(i64::from(operation.holder_pid))
        {
            return Ok(refuse(
                request,
                BlockerKind::HostOperation,
                format!(
                    "host operation {hex} is running under live pid {}; it is in progress, not \
                     blocked",
                    operation.holder_pid
                ),
                Vec::new(),
                false,
            ));
        }
        let Some((succeeded, reason)) = outcome_and_reason(request) else {
            return Ok(needs_outcome(request, BlockerKind::HostOperation));
        };
        // A repository row that journals this host operation is the richer
        // audit trail, and reconciling it reconciles the host row too.
        let linked = self
            .store()
            .coordinated_operations()?
            .into_iter()
            .find(|row| row.host_operation_id.as_deref() == Some(hex));
        if let Some(row) = linked {
            let report = self.reconcile_coordinated_operation(row.id, succeeded, &reason)?;
            return Ok(UnblockOutcome::Cleared(UnblockReport {
                id: request.id.clone(),
                kind: BlockerKind::HostOperation,
                cleared: true,
                still_blocked_by: Vec::new(),
                action: format!(
                    "host operation {hex} reconciled through operation {} as {}",
                    report.operation.id,
                    report.operation.status.as_str()
                ),
            }));
        }
        let reconciled = crate::reconcile_host_operation(&database, hex, succeeded)?;
        self.record_cleared(
            request,
            BlockerKind::HostOperation,
            serde_json::json!({
                "remote_key": reconciled.remote_key,
                "outcome": reconciled.status.as_str(),
            }),
        )?;
        Ok(UnblockOutcome::Cleared(UnblockReport {
            id: request.id.clone(),
            kind: BlockerKind::HostOperation,
            cleared: true,
            still_blocked_by: Vec::new(),
            action: format!(
                "host operation {hex} for {} reconciled as {}",
                reconciled.remote_key,
                reconciled.status.as_str()
            ),
        }))
    }
}
