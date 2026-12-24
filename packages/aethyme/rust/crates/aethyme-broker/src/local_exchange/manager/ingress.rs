//! Queueing and staging captured metadata.

use super::*;

/// Queue metadata and a CAS retention pin in one durable transaction using the
/// existing capture outbox. A queue row promises no delivery or source access.
pub fn enqueue(store: &mut CollaborationStore, packet: &Metadata) -> Result<i64, ExchangeError> {
    let (_epoch, _local) = operator_guard(store)?;
    let _use = gc::archive_use(store)?;
    let record = packet.record()?;
    let operation = format!("exchange:{}", record.id().as_str());
    if let Some(sequence) = store
        .read_connection()
        .query_row(
            "SELECT sequence FROM outbox WHERE operation_id=?1",
            [&operation],
            |r| r.get(0),
        )
        .optional()?
    {
        return Ok(sequence);
    }
    let digest = archive::put_object(store, &record.canonical_bytes())?;
    let tx = store
        .connection()
        .transaction_with_behavior(TransactionBehavior::Immediate)?;
    let count: i64 = tx.query_row("SELECT count(*) FROM local_exchange_messages", [], |r| {
        r.get(0)
    })?;
    if count >= MAX_VISIBLE_ITEMS as i64 {
        return Err(ExchangeError::Limit);
    }
    tx.execute("INSERT INTO outbox(operation_id,kind,payload_record_id,created_ms) VALUES(?1,?2,?3,?4) ON CONFLICT(operation_id) DO NOTHING",params![operation,KIND,record.id().as_str(),now()?])?;
    let sequence: i64 = tx.query_row(
        "SELECT sequence FROM outbox WHERE operation_id=?1",
        [&operation],
        |r| r.get(0),
    )?;
    tx.execute(
        "INSERT INTO local_exchange_messages(sequence,body) VALUES(?1,?2) ON CONFLICT DO NOTHING",
        params![sequence, record.canonical_bytes()],
    )?;
    pin(&tx, &digest, &operation)?;
    tx.commit()?;
    Ok(sequence)
}

pub(super) fn validate_capture_envelope(
    store: &mut CollaborationStore,
    operation: &str,
    payload: &str,
    packet: &Metadata,
) -> Result<ObjectDigest, ExchangeError> {
    let operation = crate::collaboration_capture::OperationId::parse(operation)?;
    let receipt = crate::collaboration_capture::receipt(store, &operation)?
        .ok_or(ExchangeError::Incomplete)?;
    let hex: String = store.read_connection().query_row(
        "SELECT receipt_sha256 FROM capture_receipts WHERE operation_id=?1",
        [operation.as_str()],
        |r| r.get(0),
    )?;
    let digest =
        archive::parse_digest(&hex).ok_or_else(|| invalid("capture receipt object digest"))?;
    let bytes = archive::read_object(store, &digest)?;
    let archived = Record::decode(
        &bytes,
        &[&crate::collaboration_capture::CAPTURE_RECEIPT_SCHEMA],
    )?;
    let value: serde_json::Value = serde_json::from_slice(&bytes)?;
    if archived.id() != receipt.receipt_record_id
        || archived.canonical_bytes() != bytes
        || value["operation"].as_str() != Some(operation.as_str())
        || value["contribution"].as_str() != Some(receipt.contribution.as_str())
        || value["base"].as_str() != Some(receipt.base.as_str())
        || value["result"].as_str() != Some(receipt.result.as_str())
    {
        return Err(invalid("capture receipt mapping"));
    }

    match packet {
        Metadata::Contribution {
            contribution,
            source,
            ..
        } if contribution == receipt.contribution.as_str()
            && source == receipt.result.as_str()
            && payload == receipt.receipt_record_id.as_str() =>
        {
            Ok(digest)
        }
        Metadata::RevisionContribution {
            capture_record_id,
            capture_receipt_record_id,
            source,
            revision_bytes_hex,
            ..
        } if capture_record_id == receipt.contribution.as_str()
            && capture_receipt_record_id == receipt.receipt_record_id.as_str()
            && source == receipt.result.as_str()
            && payload == receipt.receipt_record_id.as_str() =>
        {
            let revision_bytes = revision_bytes_hex.decode(MAX_REVISION_OBJECT_BYTES_IN_PACKET)?;
            let (revision, _) = ContributionRevision::from_record(&revision_bytes)
                .map_err(|_| invalid("revision record"))?;
            if revision.base() != &receipt.base || revision.result() != &receipt.result {
                return Err(invalid("revision capture transition"));
            }
            Ok(digest)
        }
        _ => Err(invalid("capture envelope subject")),
    }
}

/// Attach one immutable metadata envelope to a real committed capture outbox
/// row. The original sequence, capture operation, payload receipt and global
/// delivery marker remain the capture's; the wire envelope has its own identity.
pub fn stage_capture_metadata(
    store: &mut CollaborationStore,
    sequence: i64,
    packet: &Metadata,
) -> Result<RecordId, ExchangeError> {
    let (_epoch, _local) = operator_guard(store)?;
    let _use = gc::archive_use(store)?;
    let (operation, kind, payload): (String, String, String) = store.read_connection().query_row(
        "SELECT operation_id,kind,payload_record_id FROM outbox WHERE sequence=?1",
        [sequence],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
    )?;
    if kind != "capture_receipt" {
        return Err(ExchangeError::Unsupported);
    }
    let record = packet.record()?;
    let receipt_digest = validate_capture_envelope(store, &operation, &payload, packet)?;
    let revision_proof = validate_revision_project_binding(store, packet)?;
    let digest = archive::put_object(store, &record.canonical_bytes())?;
    let tx = store
        .connection()
        .transaction_with_behavior(TransactionBehavior::Immediate)?;
    let old: Option<Vec<u8>> = tx
        .query_row(
            "SELECT body FROM local_exchange_messages WHERE sequence=?1",
            [sequence],
            |r| r.get(0),
        )
        .optional()?;
    if let Some(body) = old {
        if body != record.canonical_bytes() {
            return Err(invalid("capture envelope is immutable"));
        }
        if let Some(proof) = &revision_proof {
            retain_revision_proof(&tx, proof)?;
        }
        tx.commit()?;
        return Ok(record.id());
    }
    let count: i64 = tx.query_row("SELECT count(*) FROM local_exchange_messages", [], |r| {
        r.get(0)
    })?;
    if count >= MAX_VISIBLE_ITEMS as i64 {
        return Err(ExchangeError::Limit);
    }
    tx.execute(
        "INSERT INTO local_exchange_messages(sequence,body) VALUES(?1,?2)",
        params![sequence, record.canonical_bytes()],
    )?;
    pin(&tx, &digest, &format!("exchange-capture:{sequence}"))?;
    pin(
        &tx,
        &receipt_digest,
        &format!("exchange-capture-receipt:{sequence}"),
    )?;
    if let Some(proof) = &revision_proof {
        retain_revision_proof(&tx, proof)?;
    }
    tx.commit()?;
    Ok(record.id())
}
