//! Releasing the retention of a capture.

use super::*;

/// Release only the contribution root created by one committed capture.
/// Reclamation remains a separate operation, and other roots may keep the
/// same source objects reachable.
pub fn release_retention(
    store: &mut CollaborationStore,
    operation_id: &OperationId,
    confirmation: &RecordId,
) -> Result<RetentionRelease, CaptureError> {
    let archive_path = store.project_dir().join("spool/gc.lock");
    let _archive =
        crate::collaboration_gc::archive_use(store).map_err(|source| CaptureError::Io {
            path: archive_path,
            source,
        })?;
    let _response = crate::collaboration_sensitive::response_use(store)?;
    let _operation =
        lock_operation(store, operation_id, true)?.ok_or_else(|| CaptureError::Refused {
            operation_id: operation_id.as_str().into(),
            code: "operation_lock_unavailable".into(),
            detail: "the blocking capture-operation lock was not acquired".into(),
        })?;
    let witness = crate::local_authority::status(store)?;
    if witness.status != crate::local_authority::Status::Active {
        return Err(crate::local_authority::AuthorityError::Frozen.into());
    }
    let _authority = crate::local_authority::guard(store, &witness.epoch)?;

    let state: Option<String> = store
        .read_connection()
        .query_row(
            "SELECT state FROM capture_operations WHERE operation_id=?1",
            [operation_id.as_str()],
            |row| row.get(0),
        )
        .optional()?;
    let Some(state) = state else {
        return Err(CaptureError::UnknownOperation {
            operation_id: operation_id.as_str().into(),
        });
    };
    if !matches!(state.as_str(), "committed" | "acknowledged") {
        return Err(CaptureError::NoCommittedReceipt {
            operation_id: operation_id.as_str().into(),
        });
    }

    let row: Option<CaptureReleaseBinding> = store
        .read_connection()
        .query_row(
            "SELECT o.lineage_record_id, r.receipt_record_id, r.receipt_sha256,
                    r.lineage_record_id, r.base_snapshot, r.result_snapshot,
                    r.durability, o.retention_until_ms
             FROM capture_operations o JOIN capture_receipts r USING(operation_id)
             WHERE o.operation_id=?1",
            [operation_id.as_str()],
            |row| {
                Ok(CaptureReleaseBinding {
                    op_lineage: row.get(0)?,
                    receipt_id: row.get(1)?,
                    digest_hex: row.get(2)?,
                    receipt_lineage: row.get(3)?,
                    receipt_base: row.get(4)?,
                    receipt_result: row.get(5)?,
                    durability: row.get(6)?,
                    until: row.get(7)?,
                })
            },
        )
        .optional()?;
    let Some(binding) = row else {
        return Err(CaptureError::CorruptReceipt {
            operation_id: operation_id.as_str().into(),
            detail: "committed operation has no receipt row".into(),
        });
    };
    let CaptureReleaseBinding {
        op_lineage,
        receipt_id,
        digest_hex,
        receipt_lineage,
        receipt_base,
        receipt_result,
        durability,
        until,
    } = binding;
    if op_lineage.as_deref() != Some(receipt_lineage.as_str()) {
        return Err(CaptureError::CorruptReceipt {
            operation_id: operation_id.as_str().into(),
            detail: "operation and receipt indexes differ".into(),
        });
    }
    let receipt_record_id = record_id(&receipt_id, operation_id)?;
    if confirmation != &receipt_record_id {
        return Err(CaptureError::ConfirmationMismatch {
            operation_id: operation_id.as_str().into(),
        });
    }
    let digest = crate::collaboration_archive::parse_digest(&digest_hex).ok_or_else(|| {
        CaptureError::CorruptReceipt {
            operation_id: operation_id.as_str().into(),
            detail: "receipt object digest is malformed".into(),
        }
    })?;
    let bytes = read_object(store, &digest)?;
    let expected = receipt_record(
        operation_id,
        &durability,
        &receipt_lineage,
        &receipt_base,
        &receipt_result,
        RetentionBoundary::from_until_ms(until),
    );
    let decoded = Record::decode(&bytes, &[&CAPTURE_RECEIPT_SCHEMA]).map_err(|error| {
        CaptureError::CorruptReceipt {
            operation_id: operation_id.as_str().into(),
            detail: error.to_string(),
        }
    })?;
    if ObjectDigest::of(&bytes) != digest
        || decoded.id() != receipt_record_id
        || decoded.canonical_bytes() != bytes
        || expected.0 != bytes
        || expected.1 != receipt_record_id
    {
        return Err(CaptureError::CorruptReceipt {
            operation_id: operation_id.as_str().into(),
            detail: "receipt object does not match its committed binding".into(),
        });
    }

    let roots: Vec<String> = store
        .read_connection()
        .prepare(
            "SELECT lineage_record_id FROM retention_roots
             WHERE operation_id=?1 AND kind='contribution' ORDER BY rowid",
        )?
        .query_map([operation_id.as_str()], |row| row.get(0))?
        .collect::<Result<_, _>>()?;
    if roots.len() != 1 || roots[0] != receipt_lineage {
        return Err(CaptureError::CorruptReceipt {
            operation_id: operation_id.as_str().into(),
            detail: "contribution root does not match the committed receipt".into(),
        });
    }

    let released_now = crate::collaboration_gc::release_retention(store, operation_id.as_str())?;
    Ok(RetentionRelease {
        operation_id: operation_id.clone(),
        receipt_record_id,
        released_now,
    })
}
