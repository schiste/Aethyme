//! Aborting a capture.

use super::*;

pub(super) fn stored_request(
    store: &mut CollaborationStore,
    operation_id: &OperationId,
) -> Result<CaptureRequest, CaptureError> {
    let (repository, base, result, policy, until): (String, String, String, String, Option<i64>) =
        store.connection().query_row(
            "SELECT repository, base_commit, result_commit, policy, retention_until_ms
             FROM capture_operations WHERE operation_id = ?1",
            [operation_id.as_str()],
            |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                ))
            },
        )?;
    let commit =
        |text: &str| CommitOid::parse(text).map_err(|error| archive_failure(operation_id, &error));
    Ok(CaptureRequest {
        operation_id: operation_id.clone(),
        repository: PathBuf::from(repository),
        base: commit(&base)?,
        result: commit(&result)?,
        policy: if policy == "required" {
            CapturePolicy::Required
        } else {
            CapturePolicy::Advisory
        },
        retention: RetentionBoundary::from_until_ms(until),
    })
}

/// Abandon an operation that has not committed, releasing its reservation
/// and intent root. A committed one is refused: its source is released by
/// reclamation (#659), not by abort.
pub fn abort(
    store: &mut CollaborationStore,
    operation_id: &OperationId,
) -> Result<(), CaptureError> {
    let _archive = archive_use(store)?;
    let _response = crate::collaboration_sensitive::response_use(store)?;
    let _lock = lock_operation(store, operation_id, true)?;
    let row = load_operation(store.connection(), operation_id)?.ok_or_else(|| {
        CaptureError::UnknownOperation {
            operation_id: operation_id.as_str().to_string(),
        }
    })?;
    match row.state.as_str() {
        "committed" | "acknowledged" => Err(CaptureError::AlreadyCommitted {
            operation_id: operation_id.as_str().to_string(),
        }),
        "aborted" => Ok(()),
        _ => set_state(store, operation_id, "aborted", None),
    }
}
