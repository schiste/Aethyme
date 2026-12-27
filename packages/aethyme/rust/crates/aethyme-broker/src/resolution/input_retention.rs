//! Keeping and loading the inputs of an attempt.

use super::*;

pub(crate) fn resolution_input_digest(
    request: &ResolutionRequest,
    request_object: &ObjectDigest,
) -> String {
    let (snapshots, contributions) = attempt_inputs(request);
    let mut hasher = Sha256::new();
    hasher.update(b"aethyme async resolution inputs v1\0");
    hasher.update(request_object.raw());
    for snapshot in snapshots {
        hasher.update(b"\0s");
        hasher.update(snapshot.as_bytes());
    }
    for contribution in contributions {
        hasher.update(b"\0c");
        hasher.update(contribution.as_bytes());
    }
    hex(&hasher.finalize())
}

pub(crate) fn retain_attempt_inputs(
    transaction: &rusqlite::Transaction<'_>,
    token: &str,
    record: &RecordRef,
    request: &ResolutionRequest,
) -> Result<(), ResolutionError> {
    let holder = format!("resolution:{token}");
    let now = now_ms();
    let (snapshots, contributions) = attempt_inputs(request);
    for snapshot in snapshots {
        let retained: bool = transaction.query_row(
            "SELECT EXISTS(SELECT 1 FROM retained_snapshots WHERE snapshot_id=?1
                AND snapshot_id NOT IN (SELECT snapshot_id FROM reclaimed_snapshots))",
            [&snapshot],
            |row| row.get(0),
        )?;
        if !retained {
            return Err(invalid(format!(
                "resolution input snapshot {snapshot} is not retained"
            )));
        }
        transaction.execute(
            "INSERT INTO reader_leases(target_kind,target,holder,until_ms,created_ms)
             VALUES('snapshot',?1,?2,?3,?4)",
            rusqlite::params![snapshot, holder, i64::MAX, now],
        )?;
    }
    for contribution in contributions {
        let retained: bool = transaction.query_row(
            "SELECT EXISTS(SELECT 1 FROM retained_contributions WHERE lineage_record_id=?1
                AND lineage_record_id NOT IN (SELECT lineage_record_id FROM reclaimed_contributions))",
            [&contribution],
            |row| row.get(0),
        )?;
        if !retained {
            return Err(invalid(format!(
                "resolution contribution {contribution} is not retained"
            )));
        }
        transaction.execute(
            "INSERT INTO reader_leases(target_kind,target,holder,until_ms,created_ms)
             VALUES('contribution',?1,?2,?3,?4)",
            rusqlite::params![contribution, holder, i64::MAX, now],
        )?;
    }
    transaction.execute(
        "INSERT INTO object_pins(class,object_sha256,holder,until_ms,created_ms)
         VALUES('cited_evidence',?1,?2,NULL,?3)",
        rusqlite::params![record.object.hex(), holder, now],
    )?;
    Ok(())
}

pub(super) fn load_attempt_manifest(
    store: &CollaborationStore,
    status: &ResolutionAttemptStatus,
    request: &ResolutionRequest,
) -> Result<ResolutionInputManifest, ResolutionError> {
    let digest = ObjectDigest::from_bytes(parse_digest_hex(&status.input_manifest_sha256)?);
    let max_bytes = usize::try_from(status.limits.max_manifest_bytes)
        .map_err(|_| invalid("stored dispatch manifest byte limit"))?;
    let bytes = collaboration_archive::read_object_bounded(store, &digest, max_bytes)?;
    let manifest = decode_input_manifest(&bytes, &status.request.object, status.limits)?;
    if manifest.sha256 != status.input_manifest_sha256 {
        return Err(invalid("resolution input manifest digest mismatch"));
    }
    validate_manifest_scope(request, &manifest)?;
    Ok(manifest)
}
