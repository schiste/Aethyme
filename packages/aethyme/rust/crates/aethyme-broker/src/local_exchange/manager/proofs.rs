//! Retaining revision proofs and decoding stored rows.

use super::*;

#[derive(Debug, Clone)]
pub(super) struct VerifiedRevisionRetention {
    pub(super) object_digests: BTreeSet<ObjectDigest>,
    pub(super) source_snapshots: BTreeSet<SourceSnapshotId>,
    pub(super) object_bytes: usize,
}

pub(super) fn retain_revision_proof(
    tx: &Transaction<'_>,
    proof: &VerifiedRevisionRetention,
) -> Result<(), ExchangeError> {
    if proof.object_digests.len() > MAX_REVISION_PROOF_OBJECTS
        || proof.object_bytes > MAX_REVISION_PROOF_BYTES
        || proof.source_snapshots.len() > MAX_REVISION_PROOF_SNAPSHOTS
    {
        return Err(ExchangeError::Limit);
    }
    for digest in &proof.object_digests {
        let holder = format!("exchange-revision-proof:{}", digest.hex());
        let exists: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM object_pins
             WHERE class='cited_evidence' AND object_sha256=?1
               AND holder=?2 AND released_ms IS NULL)",
            params![digest.hex(), holder],
            |row| row.get(0),
        )?;
        if !exists {
            pin(tx, digest, &holder)?;
        }
    }
    for snapshot in &proof.source_snapshots {
        let retained: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM retained_snapshots
             WHERE snapshot_id=?1 AND snapshot_id NOT IN
               (SELECT snapshot_id FROM reclaimed_snapshots))",
            [snapshot.as_str()],
            |row| row.get(0),
        )?;
        if !retained {
            return Err(invalid("revision source snapshot is not retained"));
        }
        let holder = format!("exchange-revision-source:{}", snapshot.as_str());
        let exists: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM reader_leases
             WHERE target_kind='snapshot' AND target=?1 AND holder=?2
               AND released_ms IS NULL AND until_ms>?3)",
            params![snapshot.as_str(), holder, now()?],
            |row| row.get(0),
        )?;
        if !exists {
            tx.execute(
                "INSERT INTO reader_leases (target_kind,target,holder,until_ms,created_ms)
                 VALUES ('snapshot',?1,?2,?3,?4)",
                params![snapshot.as_str(), holder, i64::MAX, now()?],
            )?;
        }
    }
    Ok(())
}

pub(super) fn packet_from(body: &[u8], expected: &str) -> Result<Metadata, ExchangeError> {
    if body.len() > MAX_REVISION_PACKET_BYTES {
        return Err(ExchangeError::Limit);
    }
    let rec = Record::decode(body, &[&PACKET])?;
    if rec.id().as_str() != expected || rec.canonical_bytes() != body {
        return Err(invalid("stored packet identity"));
    }
    let value: serde_json::Value = serde_json::from_slice(body)?;
    let packet: Metadata = serde_json::from_value(value["spec"].clone())?;
    packet.validate()?;
    if body.len() > packet.wire_limit() {
        return Err(ExchangeError::Limit);
    }
    Ok(packet)
}

pub(super) fn event_from(body: &[u8], expected: &str) -> Result<Event, ExchangeError> {
    if body.len() > MAX_REVISION_PACKET_BYTES {
        return Err(ExchangeError::Limit);
    }
    let rec = Record::decode(body, &[&EVENT])?;
    if rec.id().as_str() != expected || rec.canonical_bytes() != body {
        return Err(invalid("stored event identity"));
    }
    let value: serde_json::Value = serde_json::from_slice(body)?;
    let event: Event = serde_json::from_value(value["spec"].clone())?;
    event.record()?;
    Ok(event)
}
