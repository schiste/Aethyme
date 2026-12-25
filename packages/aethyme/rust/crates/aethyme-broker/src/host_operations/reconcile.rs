//! Reconciling and reading host operations.

use super::*;

pub fn reconcile_host_operation(
    database: &Path,
    operation_id: &str,
    succeeded: bool,
) -> Result<HostOperation, HostOperationError> {
    reconcile_host_operation_with_deadline(database, operation_id, succeeded, None)
}

pub(crate) fn reconcile_host_operation_with_deadline(
    database: &Path,
    operation_id: &str,
    succeeded: bool,
    deadline: Option<std::time::Instant>,
) -> Result<HostOperation, HostOperationError> {
    let conn = open_database_with_deadline(database, deadline)?;
    let operation = load_operation(&conn, operation_id)?
        .ok_or_else(|| HostOperationError::NotFound(operation_id.into()))?;
    let state_directory = database
        .parent()
        .ok_or(HostOperationError::StateDirectoryUnavailable)?;
    let _lock =
        HostRemoteLock::acquire_with_deadline(state_directory, &operation.remote_key, deadline)?;
    configure_database_wait(&conn, deadline)?;
    let operation = load_operation(&conn, operation_id)?
        .ok_or_else(|| HostOperationError::NotFound(operation_id.into()))?;
    let target = if succeeded {
        OperationStatus::ReconciledSucceeded
    } else {
        OperationStatus::ReconciledFailed
    };
    if operation.status == target {
        return Ok(operation);
    }
    if !matches!(
        operation.status,
        OperationStatus::Prepared | OperationStatus::Running | OperationStatus::OutcomeUnknown
    ) {
        return Err(HostOperationError::InvalidTransition {
            operation_id: operation_id.into(),
            actual: operation.status.as_str(),
            expected: "prepared, running, or outcome_unknown",
        });
    }
    let now = now_ms();
    conn.execute(
        "UPDATE host_operations SET status=?2, updated_at=?3, finished_at=?3
         WHERE operation_id=?1",
        params![operation_id, target.as_str(), now],
    )?;
    load_operation(&conn, operation_id)?
        .ok_or_else(|| HostOperationError::NotFound(operation_id.into()))
}

pub fn host_operation(
    database: &Path,
    operation_id: &str,
) -> Result<Option<HostOperation>, HostOperationError> {
    if !database.exists() {
        return Ok(None);
    }
    load_operation(&open_database(database)?, operation_id)
}
