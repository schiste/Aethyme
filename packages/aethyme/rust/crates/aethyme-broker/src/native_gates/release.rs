//! Releasing job roots.

use super::*;

/// Explicitly abandon a never-dispatched prepared job or release the roots of
/// a terminal completed job. Dispatching/unknown jobs stay rooted: this
/// runtime has no job-correlated process-tree proof that would make releasing
/// them safe.
pub fn release_roots(
    store: &mut CollaborationStore,
    owner: &ControllerOwner,
    key: &RecordId,
) -> Result<RootRelease, NativeGateError> {
    let _authority = target::authorize(store, owner)?;
    let _archive = crate::collaboration_gc::archive_use(store)?;
    let tx = store
        .connection()
        .transaction_with_behavior(TransactionBehavior::Immediate)?;
    let row: Option<(String, String, Option<i64>)> = tx
        .query_row(
            "SELECT target,state,roots_released_ms FROM local_native_gate_jobs WHERE id=?1",
            [key.as_str()],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .optional()?;
    let Some((job_target, state, released_ms)) = row else {
        return Err(NativeGateError::Mismatch);
    };
    if owner.target() != job_target {
        return Err(NativeGateError::Binding("appointed target owner"));
    }
    let status = if released_ms.is_some() {
        RootReleaseStatus::AlreadyReleased
    } else {
        match state.as_str() {
            "prepared" | "completed" => {
                let released_ms = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap_or_default()
                    .as_millis()
                    .min(i64::MAX as u128) as i64;
                if tx.execute(
                    "UPDATE local_native_gate_jobs SET roots_released_ms=?2
                     WHERE id=?1 AND state=?3 AND roots_released_ms IS NULL",
                    params![key.as_str(), released_ms, state.as_str()],
                )? != 1
                {
                    return Err(NativeGateError::Unknown);
                }
                RootReleaseStatus::Released
            }
            "dispatching" | "unknown" => RootReleaseStatus::UnknownHeld,
            _ => return Err(NativeGateError::Mismatch),
        }
    };
    let released_ms: Option<i64> = tx.query_row(
        "SELECT roots_released_ms FROM local_native_gate_jobs WHERE id=?1",
        [key.as_str()],
        |row| row.get(0),
    )?;
    tx.commit()?;
    Ok(RootRelease {
        status,
        job: retention_status(key.to_string(), job_target, state, released_ms),
    })
}
