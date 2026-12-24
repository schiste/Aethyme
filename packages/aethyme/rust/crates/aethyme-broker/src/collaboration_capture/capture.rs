//! Capturing a contribution.

use super::*;

/// Answer an operation already past copying, without touching the source.
pub(super) fn answer(
    store: &mut CollaborationStore,
    request: &CaptureRequest,
    row: &OperationRow,
    hooks: &Hooks,
) -> Result<CaptureOutcome, CaptureError> {
    let operation = request.operation_id.as_str().to_string();
    let detail = || row.outcome_detail.clone().unwrap_or_default();
    let code = || row.outcome_code.clone().unwrap_or_default();
    match row.state.as_str() {
        "committed" | "acknowledged" => acknowledge(store, &request.operation_id),
        "sealed" => {
            let lineage =
                row.lineage_record_id
                    .clone()
                    .ok_or_else(|| CaptureError::CorruptReceipt {
                        operation_id: operation.clone(),
                        detail: "a sealed operation has no contribution".into(),
                    })?;
            commit_or_fail(store, request, &lineage, hooks)?;
            acknowledge(store, &request.operation_id)
        }
        "refused" => Err(CaptureError::Refused {
            operation_id: operation,
            code: code(),
            detail: detail(),
        }),
        "aborted" => Err(CaptureError::Aborted {
            operation_id: operation,
        }),
        other => Err(CaptureError::CorruptReceipt {
            operation_id: operation,
            detail: format!("unexpected state {other}"),
        }),
    }
}

/// CAP_ACKNOWLEDGED: mark it and return the receipt. Marking is not a
/// promise: a crash before it leaves `committed`, which answers the same.
pub(super) fn acknowledge(
    store: &mut CollaborationStore,
    operation_id: &OperationId,
) -> Result<CaptureOutcome, CaptureError> {
    let receipt = receipt(store, operation_id)?.ok_or_else(|| CaptureError::CorruptReceipt {
        operation_id: operation_id.as_str().to_string(),
        detail: "no receipt for a committed operation".into(),
    })?;
    store.connection().execute(
        "UPDATE capture_operations SET state = 'acknowledged', updated_ms = ?2
         WHERE operation_id = ?1 AND state = 'committed'",
        rusqlite::params![operation_id.as_str(), now_ms()],
    )?;
    Ok(CaptureOutcome::Acknowledged(receipt))
}

/// Capture `request`, or answer it again if it was captured before.
pub fn capture(
    store: &mut CollaborationStore,
    request: &CaptureRequest,
) -> Result<CaptureOutcome, CaptureError> {
    capture_with(store, request, &Hooks::default())
}

/// [`capture`] without waiting: `Ok(None)` when a reclamation is applying or
/// another process holds this operation's lock, so a caller that must not
/// block (advisory capture at submit, #660) can report the capture as in
/// progress instead. The locks are taken in [`capture_with`]'s order.
pub fn try_capture(
    store: &mut CollaborationStore,
    request: &CaptureRequest,
) -> Result<Option<CaptureOutcome>, CaptureError> {
    let Some(_use) =
        crate::collaboration_gc::try_archive_use(store).map_err(|source| CaptureError::Io {
            path: crate::collaboration_gc::lock_path(store),
            source,
        })?
    else {
        return Ok(None);
    };
    let Some(_response) =
        crate::collaboration_sensitive::try_response_use(store).map_err(|error| {
            CaptureError::Refused {
                operation_id: request.operation_id.as_str().to_owned(),
                code: "sensitive_response_quarantined".into(),
                detail: error.to_string(),
            }
        })?
    else {
        return Ok(None);
    };
    let Some(_lock) = lock_operation(store, &request.operation_id, false)? else {
        return Ok(None);
    };
    capture_locked(store, request, &Hooks::default()).map(Some)
}
