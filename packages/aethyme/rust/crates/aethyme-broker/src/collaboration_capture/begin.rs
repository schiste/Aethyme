//! Reserving a capture operation.

use super::*;

pub(super) fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| i64::try_from(elapsed.as_millis()).unwrap_or(i64::MAX))
        .unwrap_or(0)
}

/// CAP_INTENT: record the operation, or find it. Returns the existing row
/// when this operation was seen before. A source that cannot be estimated is
/// answered before anything is reserved; a new operation then leaves no row.
pub(super) fn begin(
    store: &mut CollaborationStore,
    request: &CaptureRequest,
    hooks: &Hooks,
) -> Result<Begun, CaptureError> {
    let digest = request.digest();
    let existing = load_operation(store.connection(), &request.operation_id)?;
    if let Some(row) = &existing
        && row.request_digest != digest
    {
        return Err(CaptureError::ConflictingOperation {
            operation_id: request.operation_id.as_str().to_string(),
        });
    }
    let resumable = match existing.as_ref().map(|row| row.state.as_str()) {
        None => true,
        Some("intent" | "copying" | "incomplete" | "failed") => true,
        // Sealed resumes at commit; the terminal states are answered as they are.
        Some(_) => false,
    };
    if !resumable {
        return Ok(Begun::Row(
            existing.expect("only an existing row is not resumable"),
        ));
    }

    let needed = match estimate_bytes(request) {
        Ok(needed) => needed,
        Err(error) => return preflight_failure(store, request, existing.is_some(), error),
    };
    // A crashed capture's reservation must not starve this one until someone
    // calls `recover`: resolve every other in-flight operation no live
    // worker holds (non-blocking, so a live one is skipped).
    reap_crashed(store, Some(&request.operation_id));
    let available = match hooks.free_bytes {
        Some(bytes) => bytes,
        None => free_bytes(store.project_dir())?,
    };
    let operation = request.operation_id.as_str();
    let transaction = store
        .connection()
        .transaction_with_behavior(TransactionBehavior::Immediate)?;
    let reserved: i64 = transaction.query_row(
        "SELECT COALESCE(SUM(reserved_bytes), 0) FROM capture_operations
         WHERE state IN ('intent', 'copying', 'sealed') AND operation_id != ?1",
        [operation],
        |row| row.get(0),
    )?;
    let reserved = u64::try_from(reserved).unwrap_or(0);
    if available.saturating_sub(reserved).saturating_sub(needed) < RESERVATION_FLOOR_BYTES {
        return Err(CaptureError::InsufficientSpace {
            needed,
            available,
            reserved,
            floor: RESERVATION_FLOOR_BYTES,
        });
    }
    let now = now_ms();
    let needed_i64 = i64::try_from(needed).unwrap_or(i64::MAX);
    if existing.is_none() {
        transaction.execute(
            "INSERT INTO capture_operations
                 (operation_id, request_digest, repository, base_commit, result_commit, policy,
                  retention_until_ms, reserved_bytes, state, created_ms, updated_ms)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, 'intent', ?9, ?9)",
            rusqlite::params![
                operation,
                digest,
                request.repository.to_string_lossy(),
                request.base.as_str(),
                request.result.as_str(),
                request.policy.as_str(),
                request.retention.until_ms(),
                needed_i64,
                now,
            ],
        )?;
    } else {
        transaction.execute(
            "UPDATE capture_operations
             SET state = 'intent', reserved_bytes = ?2, outcome_code = NULL,
                 outcome_detail = NULL, updated_ms = ?3
             WHERE operation_id = ?1",
            rusqlite::params![operation, needed_i64, now],
        )?;
    }
    let has_intent_root: bool = transaction
        .query_row(
            "SELECT 1 FROM retention_roots WHERE operation_id = ?1
             AND kind = 'capture_intent' AND released_ms IS NULL",
            [operation],
            |_| Ok(true),
        )
        .optional()?
        .unwrap_or(false);
    if !has_intent_root {
        transaction.execute(
            "INSERT INTO retention_roots (kind, operation_id, created_ms)
             VALUES ('capture_intent', ?1, ?2)",
            rusqlite::params![operation, now],
        )?;
    }
    transaction.commit()?;
    fault!(hooks, FaultPoint::AfterIntent);
    Ok(Begun::Row(
        load_operation(store.connection(), &request.operation_id)?
            .expect("the operation row was just written"),
    ))
}

pub(super) fn record_id(text: &str, operation_id: &OperationId) -> Result<RecordId, CaptureError> {
    RecordId::parse(text).map_err(|_| CaptureError::CorruptReceipt {
        operation_id: operation_id.as_str().to_string(),
        detail: format!("{text:?} is not a record ID"),
    })
}

pub(super) fn snapshot_id(
    text: &str,
    operation_id: &OperationId,
) -> Result<SourceSnapshotId, CaptureError> {
    SourceSnapshotId::parse(text).map_err(|_| CaptureError::CorruptReceipt {
        operation_id: operation_id.as_str().to_string(),
        detail: format!("{text:?} is not a snapshot ID"),
    })
}
