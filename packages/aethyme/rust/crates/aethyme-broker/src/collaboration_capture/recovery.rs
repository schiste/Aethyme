//! Recovering captures whose process died.

use super::*;

/// What [`recover`] did: the operations it resolved, and those it could not.
#[derive(Debug, Default)]
pub struct RecoveryReport {
    pub recovered: Vec<Recovery>,
    pub errors: Vec<(OperationId, CaptureError)>,
}

/// Resolve one in-flight operation if no live worker holds it.
fn recover_one(
    store: &mut CollaborationStore,
    operation_id: &OperationId,
) -> Result<Option<Recovery>, CaptureError> {
    let Some(_lock) = lock_operation(store, operation_id, false)? else {
        return Ok(None); // A live worker owns it.
    };
    // Re-read under the lock: the worker may have finished meanwhile.
    let Some(row) = load_operation(store.connection(), operation_id)? else {
        return Ok(None);
    };
    let to = match row.state.as_str() {
        "intent" | "copying" => {
            set_state(
                store,
                operation_id,
                "failed",
                Some((
                    "interrupted",
                    "the capturing process stopped before sealing",
                )),
            )?;
            "failed"
        }
        "sealed" => {
            let request = stored_request(store, operation_id)?;
            let Some(lineage) = row.lineage_record_id.clone() else {
                set_state(
                    store,
                    operation_id,
                    "failed",
                    Some(("corrupt_receipt", "a sealed operation has no contribution")),
                )?;
                return Ok(Some(Recovery {
                    operation_id: operation_id.clone(),
                    from: row.state,
                    to: "failed".into(),
                }));
            };
            match commit_or_fail(store, &request, &lineage, &Hooks::default()) {
                Ok(_) => "committed",
                Err(CaptureError::CorruptReceipt { .. }) => "failed",
                Err(error) => return Err(error),
            }
        }
        _ => return Ok(None),
    };
    Ok(Some(Recovery {
        operation_id: operation_id.clone(),
        from: row.state,
        to: to.to_string(),
    }))
}

fn in_flight(store: &mut CollaborationStore) -> Result<Vec<OperationId>, CaptureError> {
    let ids: Vec<String> = store
        .connection()
        .prepare(
            "SELECT operation_id FROM capture_operations
             WHERE state IN ('intent', 'copying', 'sealed') ORDER BY operation_id",
        )?
        .query_map([], |row| row.get(0))?
        .collect::<Result<_, _>>()?;
    ids.iter().map(|id| OperationId::parse(id)).collect()
}

/// Resolve crashed operations other than `except`. A failure is printed as a
/// warning and does not stop the capture: an operation that cannot be
/// resolved now is left for [`recover`] to report.
pub(super) fn reap_crashed(store: &mut CollaborationStore, except: Option<&OperationId>) {
    let Ok(ids) = in_flight(store) else { return };
    for id in ids.iter().filter(|id| Some(*id) != except) {
        crate::warn_unrecorded(
            &format!("resolve crashed capture {}", id.as_str()),
            recover_one(store, id),
        );
    }
}

/// After a crash: resolve every operation no live worker holds. `intent` and
/// `copying` become `failed` (code `interrupted`, retryable); `sealed` is
/// committed, because its source is already retained, or becomes `failed`
/// (`corrupt_receipt`) if those bytes are gone; `committed` and the terminal
/// states are left alone. One operation's error does not stop the others.
pub fn recover(store: &mut CollaborationStore) -> Result<RecoveryReport, CaptureError> {
    // Shared with captures, exclusive with a GC apply (#659).
    let _use = archive_use(store)?;
    let _response = crate::collaboration_sensitive::response_use(store)?;
    let mut report = RecoveryReport::default();
    for operation_id in in_flight(store)? {
        match recover_one(store, &operation_id) {
            Ok(Some(recovery)) => report.recovered.push(recovery),
            Ok(None) => {}
            Err(error) => report.errors.push((operation_id, error)),
        }
    }
    Ok(report)
}
