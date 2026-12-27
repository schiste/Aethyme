//! Validating and ingesting a capture.

use super::*;

fn selected_alias<'a>(revision: &'a TargetRevision, alias: &str) -> Result<&'a str, NoticeError> {
    if !revision
        .spec
        .selected
        .iter()
        .any(|selected| selected == alias)
    {
        return Err(NoticeError::Stale);
    }
    let contribution = revision
        .spec
        .contributions
        .iter()
        .find(|contribution| contribution.id == alias)
        .ok_or(NoticeError::Stale)?;
    if contribution.lineage.is_empty() {
        return Err(NoticeError::Stale);
    }
    Ok(contribution.lineage.as_str())
}

/// Verify the operation row, receipt, archive lineage and exact selected
/// alias tuple while response/archive barriers remain held.
pub(super) fn validate_capture(
    store: &mut CollaborationStore,
    revision: &TargetRevision,
    operation_text: &str,
    alias: &str,
    expected: Option<&NoticeBody>,
) -> Result<(NoticeBody, bool), NoticeError> {
    let operation = OperationId::parse(operation_text)
        .map_err(|error| NoticeError::Invalid(error.to_string()))?;
    let lineage_text = selected_alias(revision, alias)?;
    let lineage =
        RecordId::parse(lineage_text).map_err(|error| NoticeError::Invalid(error.to_string()))?;
    let (state, stored_lineage, base_commit, result_commit): (
        String,
        Option<String>,
        String,
        String,
    ) = store
        .read_connection()
        .query_row(
            "SELECT state,lineage_record_id,base_commit,result_commit
             FROM capture_operations WHERE operation_id=?1",
            [operation.as_str()],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )
        .optional()?
        .ok_or(NoticeError::Stale)?;
    if state != "acknowledged" || stored_lineage.as_deref() != Some(lineage.as_str()) {
        return Err(NoticeError::Stale);
    }
    let receipt = capture::receipt(store, &operation)?.ok_or(NoticeError::Stale)?;
    if receipt.status != "retained_local"
        || receipt.retention != RetentionBoundary::UntilReleased
        || receipt.contribution != lineage
    {
        return Err(NoticeError::Stale);
    }
    let base_commit =
        CommitOid::parse(&base_commit).map_err(|error| NoticeError::Invalid(error.to_string()))?;
    let result_commit = CommitOid::parse(&result_commit)
        .map_err(|error| NoticeError::Invalid(error.to_string()))?;
    let Some(retained) = archive::retained_contribution(store, &lineage)? else {
        return Err(NoticeError::Stale);
    };
    if retained.base.snapshot_id != receipt.base
        || retained.result.snapshot_id != receipt.result
        || retained.base.commit != base_commit
        || retained.result.commit != result_commit
    {
        return Err(NoticeError::Stale);
    }
    let current = target::status(store, &revision.target)?;
    if current.revision.as_ref() != Some(&revision.id) {
        return Err(NoticeError::Stale);
    }
    let epoch = crate::local_authority::status(store)?
        .epoch
        .as_str()
        .to_owned();
    let candidate = NoticeBody {
        target: revision.target.clone(),
        issuer: revision.issuer.clone(),
        revision: revision.id.as_str().into(),
        alias: alias.into(),
        operation: operation.as_str().into(),
        lineage: lineage.as_str().into(),
        receipt: receipt.receipt_record_id.as_str().into(),
        authority_epoch: epoch,
        base_snapshot: receipt.base.as_str().into(),
        base_commit: base_commit.as_str().into(),
        result_snapshot: receipt.result.as_str().into(),
        result_commit: result_commit.as_str().into(),
        received_ms: expected.map_or(0, |body| body.received_ms),
    };
    let exact = expected.is_none_or(|old| {
        old.target == candidate.target
            && old.issuer == candidate.issuer
            && old.revision == candidate.revision
            && old.alias == candidate.alias
            && old.operation == candidate.operation
            && old.lineage == candidate.lineage
            && old.receipt == candidate.receipt
            && old.authority_epoch == candidate.authority_epoch
            && old.base_snapshot == candidate.base_snapshot
            && old.base_commit == candidate.base_commit
            && old.result_snapshot == candidate.result_snapshot
            && old.result_commit == candidate.result_commit
    });
    Ok((candidate, exact))
}

/// Append a notice for an already selected alias. The command does not take
/// the target's owner lock and never writes `local_wave_arrivals`.
pub fn ingest(
    store: &mut CollaborationStore,
    target_name: &str,
    issuer: &str,
    revision_id: &RecordId,
    alias: &str,
    operation: &OperationId,
) -> Result<NoticeReceipt, NoticeError> {
    let _archive = crate::collaboration_gc::archive_use(store)?;
    let _response = crate::collaboration_sensitive::response_use(store)?;
    let witness = crate::local_authority::status(store)?;
    let _authority = crate::local_authority::guard(store, &witness.epoch)?;
    let _ingress = ingress_lock(store)?;
    let revision = target::load_revision(store, revision_id)?;
    if revision.target != target_name || revision.issuer != issuer {
        return Err(NoticeError::Stale);
    }
    let current = target::status(store, target_name)?;
    if current.revision.as_ref() != Some(revision_id) {
        return Err(NoticeError::Stale);
    }
    let (mut body, _) = validate_capture(store, &revision, operation.as_str(), alias, None)?;
    body.authority_epoch = witness.epoch.as_str().into();

    let tx = store
        .connection()
        .transaction_with_behavior(TransactionBehavior::Immediate)?;
    let selected_now: Option<String> = tx
        .query_row(
            "SELECT active_revision FROM local_targets WHERE target=?1",
            [target_name],
            |row| row.get(0),
        )
        .optional()?
        .flatten();
    if selected_now.as_deref() != Some(revision_id.as_str()) {
        return Err(NoticeError::Stale);
    }
    let duplicate: Option<(String, Vec<u8>, String, i64)> = tx
        .query_row(
            "SELECT n.notice_id,n.body,o.status,n.received_ms
             FROM local_capture_notices n
             JOIN local_capture_notice_outcomes o USING(notice_id)
             WHERE n.target=?1 AND n.revision=?2 AND n.operation_id=?3
               AND n.alias=?4 AND n.authority_epoch=?5",
            params![
                target_name,
                revision_id.as_str(),
                operation.as_str(),
                alias,
                witness.epoch.as_str()
            ],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )
        .optional()?;
    if let Some((id, bytes, status, received_ms)) = duplicate {
        let (_, old) = decode_notice(&id, &bytes)?;
        body.received_ms = received_ms;
        if old != body {
            return Err(NoticeError::Conflict);
        }
        let id = RecordId::parse(&id).map_err(|error| NoticeError::Invalid(error.to_string()))?;
        return Ok(NoticeReceipt {
            id,
            status,
            received_ms,
        });
    }
    let pending: i64 = tx.query_row(
        "SELECT count(*) FROM local_capture_notice_outcomes WHERE status='pending'",
        [],
        |row| row.get(0),
    )?;
    if pending >= MAX_PENDING_NOTICES {
        return Err(NoticeError::Full);
    }
    body.received_ms = now_ms()?;
    let record = record(&body)?;
    let id = record.id();
    tx.execute(
        "INSERT INTO local_capture_notices
         (notice_id,target,revision,operation_id,alias,lineage_record_id,receipt_record_id,
          authority_epoch,base_snapshot,base_commit,result_snapshot,result_commit,received_ms,body)
         VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14)",
        params![
            id.as_str(),
            body.target,
            body.revision,
            body.operation,
            body.alias,
            body.lineage,
            body.receipt,
            body.authority_epoch,
            body.base_snapshot,
            body.base_commit,
            body.result_snapshot,
            body.result_commit,
            body.received_ms,
            record.canonical_bytes()
        ],
    )?;
    tx.execute(
        "INSERT INTO local_capture_notice_outcomes(notice_id,status,detail,changed_ms)
         VALUES (?1,'pending',NULL,?2)",
        params![id.as_str(), body.received_ms],
    )?;
    tx.commit()?;
    Ok(NoticeReceipt {
        id,
        status: "pending".into(),
        received_ms: body.received_ms,
    })
}
