//! Retention status of jobs.

use super::*;

pub(super) fn retention_status(
    id: String,
    target: String,
    state: String,
    roots_released_ms: Option<i64>,
) -> RetentionStatus {
    RetentionStatus {
        id,
        target,
        state,
        roots_released_ms,
    }
}

/// List a bounded page of job-retention records for the currently appointed
/// target owner. This is an operator view only; it does not inspect or
/// reconstruct archived source.
pub fn list_retention(
    store: &CollaborationStore,
    owner: &ControllerOwner,
) -> Result<RetentionListing, NativeGateError> {
    let _authority = target::authorize(store, owner)?;
    let mut statement = store.read_connection().prepare(
        "SELECT id,target,state,roots_released_ms FROM local_native_gate_jobs
         WHERE target=?1 ORDER BY rowid DESC LIMIT ?2",
    )?;
    let rows = statement
        .query_map(params![owner.target(), RETENTION_LIST_LIMIT + 1], |row| {
            Ok(retention_status(
                row.get(0)?,
                row.get(1)?,
                row.get(2)?,
                row.get(3)?,
            ))
        })?
        .collect::<Result<Vec<_>, _>>()?;
    let truncated = rows.len() as i64 > RETENTION_LIST_LIMIT;
    Ok(RetentionListing {
        jobs: rows
            .into_iter()
            .take(RETENTION_LIST_LIMIT as usize)
            .collect(),
        truncated,
    })
}

/// Read one retention record without relying on its archived source object.
pub fn retention_status_for(
    store: &CollaborationStore,
    owner: &ControllerOwner,
    key: &RecordId,
) -> Result<RetentionStatus, NativeGateError> {
    let _authority = target::authorize(store, owner)?;
    store
        .read_connection()
        .query_row(
            "SELECT id,target,state,roots_released_ms FROM local_native_gate_jobs
             WHERE id=?1 AND target=?2",
            params![key.as_str(), owner.target()],
            |row| {
                Ok(retention_status(
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                ))
            },
        )
        .optional()?
        .ok_or(NativeGateError::Mismatch)
}
