//! The capture run while its operation lock is held.

use super::*;

pub(crate) fn capture_with(
    store: &mut CollaborationStore,
    request: &CaptureRequest,
    hooks: &Hooks,
) -> Result<CaptureOutcome, CaptureError> {
    // Shared with every other capture and reader; reclamation (#659) waits
    // for all of them. Taken before the operation lock, always.
    let _use = archive_use(store)?;
    let _response = crate::collaboration_sensitive::response_use(store).map_err(|error| {
        CaptureError::Refused {
            operation_id: request.operation_id.as_str().to_owned(),
            code: "sensitive_response_quarantined".into(),
            detail: error.to_string(),
        }
    })?;
    let _lock = lock_operation(store, &request.operation_id, true)?;
    capture_locked(store, request, hooks)
}

/// The capture itself; the caller holds the archive and operation locks.
pub(super) fn capture_locked(
    store: &mut CollaborationStore,
    request: &CaptureRequest,
    hooks: &Hooks,
) -> Result<CaptureOutcome, CaptureError> {
    let row = match begin(store, request, hooks)? {
        Begun::Row(row) => row,
        Begun::Incomplete(outcome) => return Ok(outcome),
    };
    if row.state != "intent" {
        return answer(store, request, &row, hooks);
    }

    set_state(store, &request.operation_id, "copying", None)?;
    #[cfg(test)]
    let mut before_blob = |index: usize| -> Result<(), ArchiveError> {
        match hooks.fault {
            Some(FaultPoint::DuringCopy(at)) if at == index => Err(ArchiveError::Git {
                detail: "injected crash during copy".into(),
            }),
            Some(FaultPoint::NoSpaceDuringCopy(at)) if at == index => Err(ArchiveError::Io {
                path: store_spool_hint(),
                source: std::io::Error::from_raw_os_error(libc::ENOSPC),
            }),
            _ => Ok(()),
        }
    };
    #[cfg(not(test))]
    let mut before_blob = |_: usize| -> Result<(), ArchiveError> { Ok(()) };
    #[cfg(test)]
    let retained = {
        let mut before_copy_write = |commit: &CommitOid, size: u64| {
            if let Some(observer) = &hooks.before_copy_write {
                observer(commit, size);
            }
        };
        let mut on_copy_error = |error: &ArchiveError| {
            if let Some(observer) = &hooks.on_copy_error {
                observer(error);
            }
        };
        crate::collaboration_archive::retain_contribution_observed(
            store,
            &request.repository,
            &request.base,
            &request.result,
            &mut before_blob,
            &mut before_copy_write,
            &mut on_copy_error,
        )
    };
    #[cfg(not(test))]
    let retained = crate::collaboration_archive::retain_contribution_with(
        store,
        &request.repository,
        &request.base,
        &request.result,
        &mut before_blob,
    );
    #[cfg(test)]
    if matches!(hooks.fault, Some(FaultPoint::DuringCopy(_))) && retained.is_err() {
        // A crash leaves the operation where it was; no outcome is recorded.
        return Err(CaptureError::Injected(hooks.fault.expect("matched")));
    }
    let contribution: RetainedContribution = match retained {
        Ok(contribution) => contribution,
        Err(error) if error.is_incomplete() => {
            set_state(
                store,
                &request.operation_id,
                "incomplete",
                Some((error.code(), &error.to_string())),
            )?;
            return Ok(CaptureOutcome::Incomplete {
                operation_id: request.operation_id.clone(),
                code: error.code().to_string(),
                detail: bounded(&error.to_string()),
            });
        }
        Err(error) if is_refusal(&error) => {
            set_state(
                store,
                &request.operation_id,
                "refused",
                Some((error.code(), &error.to_string())),
            )?;
            return Err(CaptureError::Refused {
                operation_id: request.operation_id.as_str().to_string(),
                code: error.code().to_string(),
                detail: bounded(&error.to_string()),
            });
        }
        Err(error) => {
            set_state(
                store,
                &request.operation_id,
                "failed",
                Some((error.code(), &error.to_string())),
            )?;
            return Err(archive_failure(&request.operation_id, &error));
        }
    };
    fault!(hooks, FaultPoint::AfterCopy);

    // CAP_OBJECTS_SEALED.
    let lineage = contribution.lineage_record_id.as_str().to_string();
    store.connection().execute(
        "UPDATE capture_operations SET state = 'sealed', lineage_record_id = ?2, updated_ms = ?3
         WHERE operation_id = ?1",
        rusqlite::params![request.operation_id.as_str(), lineage, now_ms()],
    )?;
    fault!(hooks, FaultPoint::AfterSealed);
    commit(store, request, &lineage, hooks)?;
    acknowledge(store, &request.operation_id)
}

/// Commit a sealed operation. If its retained bytes are gone the commit can
/// never succeed: the operation becomes `failed` (`corrupt_receipt`), which
/// releases its reservation and intent root, and a retry copies again.
pub(super) fn commit_or_fail(
    store: &mut CollaborationStore,
    request: &CaptureRequest,
    lineage: &str,
    hooks: &Hooks,
) -> Result<CaptureReceipt, CaptureError> {
    match commit(store, request, lineage, hooks) {
        Err(error @ CaptureError::CorruptReceipt { .. }) => {
            set_state(
                store,
                &request.operation_id,
                "failed",
                Some(("corrupt_receipt", &error.to_string())),
            )?;
            Err(error)
        }
        other => other,
    }
}
