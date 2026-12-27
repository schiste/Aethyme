//! Committing a captured contribution and its receipt.

use super::*;

pub(super) fn receipt_record(
    operation_id: &OperationId,
    durability: &str,
    lineage: &str,
    base: &str,
    result: &str,
    retention: RetentionBoundary,
) -> (Vec<u8>, RecordId) {
    let retention = match retention {
        RetentionBoundary::UntilReleased => object(vec![("kind", text("until_released"))]),
        RetentionBoundary::UntilMs(ms) => object(vec![
            ("kind", text("until")),
            ("until_ms", text(&ms.to_string())),
        ]),
    };
    let bytes = object(vec![
        ("schema", text(CAPTURE_RECEIPT_SCHEMA_NAME)),
        ("operation", text(operation_id.as_str())),
        ("status", text("retained_local")),
        ("durability", text(durability)),
        ("contribution", text(lineage)),
        ("base", text(base)),
        ("result", text(result)),
        ("retention", retention),
    ])
    .to_canonical_bytes();
    let id = Record::decode(&bytes, &[&CAPTURE_RECEIPT_SCHEMA])
        .expect("receipts are valid by construction")
        .id();
    (bytes, id)
}

/// CAP_COMMITTED: one transaction for the receipt, the contribution root, the
/// released intent root and the outbox row. The receipt record object is
/// published first, so a committed receipt never names missing bytes.
pub(super) fn commit(
    store: &mut CollaborationStore,
    request: &CaptureRequest,
    lineage: &str,
    hooks: &Hooks,
) -> Result<CaptureReceipt, CaptureError> {
    let operation_id = &request.operation_id;
    let (base, result): (String, String) = store
        .connection()
        .query_row(
            "SELECT base_snapshot, result_snapshot FROM retained_contributions
             WHERE lineage_record_id = ?1",
            [lineage],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?
        .ok_or_else(|| CaptureError::CorruptReceipt {
            operation_id: operation_id.as_str().to_string(),
            detail: format!("sealed contribution {lineage} is not in the archive index"),
        })?;
    // Sealed means retained. The index rows are guaranteed by the foreign
    // keys; check that the manifests themselves are still on disk.
    for snapshot in [&base, &result] {
        let id = snapshot_id(snapshot, operation_id)?;
        let manifest_exists = has_object(store, &ObjectDigest::of_snapshot(&id))
            .map_err(|error| archive_failure(operation_id, &error))?;
        if !manifest_exists {
            return Err(CaptureError::CorruptReceipt {
                operation_id: operation_id.as_str().to_string(),
                detail: format!("the manifest of snapshot {snapshot} is missing from the archive"),
            });
        }
    }
    let durability = store.durability().receipt_label().to_string();
    let (bytes, receipt_id) = receipt_record(
        operation_id,
        &durability,
        lineage,
        &base,
        &result,
        request.retention,
    );
    let digest =
        put_object(store, &bytes).map_err(|error| archive_failure(operation_id, &error))?;

    let now = now_ms();
    let operation = operation_id.as_str();
    let transaction = store
        .connection()
        .transaction_with_behavior(TransactionBehavior::Immediate)?;
    let already: bool = transaction
        .query_row(
            "SELECT 1 FROM capture_receipts WHERE operation_id = ?1",
            [operation],
            |_| Ok(true),
        )
        .optional()?
        .unwrap_or(false);
    if !already {
        transaction.execute(
            "INSERT INTO capture_receipts
                 (operation_id, receipt_record_id, receipt_sha256, lineage_record_id,
                  base_snapshot, result_snapshot, durability, committed_ms)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            rusqlite::params![
                operation,
                receipt_id.as_str(),
                digest.hex(),
                lineage,
                base,
                result,
                durability,
                now
            ],
        )?;
        transaction.execute(
            "INSERT INTO retention_roots (kind, operation_id, lineage_record_id, until_ms, created_ms)
             VALUES ('contribution', ?1, ?2, ?3, ?4)",
            rusqlite::params![operation, lineage, request.retention.until_ms(), now],
        )?;
        transaction.execute(
            "UPDATE retention_roots SET released_ms = ?2
             WHERE operation_id = ?1 AND kind = 'capture_intent' AND released_ms IS NULL",
            rusqlite::params![operation, now],
        )?;
        transaction.execute(
            "INSERT INTO outbox (operation_id, kind, payload_record_id, created_ms)
             VALUES (?1, 'capture_receipt', ?2, ?3)",
            rusqlite::params![operation, receipt_id.as_str(), now],
        )?;
        transaction.execute(
            "UPDATE capture_operations
             SET state = 'committed', lineage_record_id = ?2, outcome_code = NULL,
                 outcome_detail = NULL, updated_ms = ?3
             WHERE operation_id = ?1",
            rusqlite::params![operation, lineage, now],
        )?;
    }
    fault!(hooks, FaultPoint::BeforeCommit);
    transaction.commit()?;
    fault!(hooks, FaultPoint::AfterCommit);
    receipt(store, operation_id)?.ok_or_else(|| CaptureError::CorruptReceipt {
        operation_id: operation.to_string(),
        detail: "the committed receipt is missing".into(),
    })
}

pub(super) fn archive_failure(operation_id: &OperationId, error: &ArchiveError) -> CaptureError {
    CaptureError::Failed {
        operation_id: operation_id.as_str().to_string(),
        code: error.code().to_string(),
        detail: bounded(&error.to_string()),
    }
}

/// An archive error that no retry changes: the request names something a
/// v0 snapshot or contribution cannot be.
pub(super) fn is_refusal(error: &ArchiveError) -> bool {
    matches!(
        error,
        ArchiveError::NotAnObjectId { .. }
            | ArchiveError::NotACommit { .. }
            | ArchiveError::UnknownRevision { .. }
            | ArchiveError::UnsupportedEntry { .. }
            | ArchiveError::UnsupportedFilter { .. }
            | ArchiveError::InvalidSnapshot(_)
            | ArchiveError::BaseNotAncestor { .. }
            // The same commit always produces it.
            | ArchiveError::MalformedSource { .. }
    )
}
