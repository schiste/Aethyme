//! The harness inventory and configuring a producer.

use super::*;

/// Re-open the exact retained verifier source and its canonical literal
/// inventory. A syntactically valid policy cannot appoint an unretained or
/// mismatched harness.
fn retained_harness_inventory(
    store: &CollaborationStore,
    policy: &VerifierPolicy,
) -> Result<SourceSnapshotId, VerificationError> {
    let harness =
        SourceSnapshotId::parse(&policy.harness).map_err(|_| VerificationError::Mismatch)?;
    if archive::retained(store, &harness)?.is_none() {
        return Err(VerificationError::Mismatch);
    }
    let manifest_bytes = archive::read_object(store, &ObjectDigest::of_snapshot(&harness))?;
    let source = archive::parse_manifest(&manifest_bytes).ok_or(VerificationError::Mismatch)?;
    if source.id() != harness || source.manifest_bytes() != manifest_bytes {
        return Err(VerificationError::Mismatch);
    }
    let entry = source
        .entries()
        .iter()
        .find(|entry| entry.path() == b"harness/inventory.json")
        .ok_or(VerificationError::Mismatch)?;
    if entry.kind() != EntryKind::Regular {
        return Err(VerificationError::Mismatch);
    }
    let bytes = archive::read_object(store, &ObjectDigest::from_bytes(*entry.content_sha256()))?;
    let inventory = AssertionInventory::decode(&bytes)?;
    if inventory.id().as_str() != policy.inventory {
        return Err(VerificationError::Mismatch);
    }
    Ok(harness)
}

/// Trusted local operator entry. Compare-and-swap rotation prevents a lost
/// response or stale configurator from silently reviving revoked authority.
pub fn configure(
    store: &mut CollaborationStore,
    owner: &ControllerOwner,
    producer: &str,
    expected: Option<i64>,
    policy: VerifierPolicy,
) -> Result<ProducerPermit, VerificationError> {
    let archive_guard = crate::collaboration_gc::archive_use(store)?;
    let _response = crate::collaboration_sensitive::response_use(store)?;
    let authority_guard = target::authorize(store, owner)?;
    let retention = target::ArtifactRetentionPermit::new(
        store,
        owner,
        &archive_guard,
        &_response,
        &authority_guard,
    )?;
    if !valid_name(producer) {
        return Err(VerificationError::Producer);
    }
    let file = producer_lock(store, owner.target(), producer)?;
    let _producer = crate::file_lock::ExclusiveFileLock::acquire(file)?;
    let record = policy.record()?;
    let state = target::status(store, owner.target())?;
    let revision = state.revision.ok_or(VerificationError::Mismatch)?;
    let target_revision = target::load_revision_under_response(store, &revision, &_response)?;
    if target_revision.spec.acceptance_policy != record.id().as_str() {
        return Err(VerificationError::Mismatch);
    }
    let harness = retained_harness_inventory(store, &policy)?;
    let physical = archive::put_object(store, &record.canonical_bytes())?;
    target::retain_artifacts_under_guards(store, &revision, &[harness], &[physical], &retention)?;
    let tx = store
        .connection()
        .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    let selected: Option<String> = tx.query_row(
        "SELECT active_revision FROM local_targets WHERE target=?1",
        [owner.target()],
        |r| r.get(0),
    )?;
    if selected.as_deref() != Some(revision.as_str()) {
        return Err(VerificationError::Stale);
    }
    let old: Option<i64> = tx
        .query_row(
            "SELECT generation FROM local_verifier_producers WHERE target=?1 AND producer=?2",
            params![owner.target(), producer],
            |r| r.get(0),
        )
        .optional()?;
    if old != expected {
        return Err(VerificationError::Stale);
    }
    let generation = old
        .unwrap_or(0)
        .checked_add(1)
        .ok_or(VerificationError::Stale)?;
    tx.execute("INSERT INTO local_verifier_producers(target,producer,generation,policy,body,epoch,revoked) VALUES(?1,?2,?3,?4,?5,?6,0) ON CONFLICT(target,producer) DO UPDATE SET generation=excluded.generation,policy=excluded.policy,body=excluded.body,epoch=excluded.epoch,revoked=0",params![owner.target(),producer,generation,record.id().as_str(),record.canonical_bytes(),owner.authority_epoch().as_str()])?;
    tx.commit()?;
    Ok(ProducerPermit {
        producer: producer.into(),
        generation,
        policy,
        epoch: owner.authority_epoch().clone(),
        target: owner.target().into(),
    })
}

pub fn revoke(
    store: &mut CollaborationStore,
    owner: &ControllerOwner,
    producer: &str,
    expected: i64,
) -> Result<(), VerificationError> {
    let _authority = target::authorize(store, owner)?;
    if expected < 1 || !valid_name(producer) {
        return Err(VerificationError::Producer);
    }
    let file = producer_lock(store, owner.target(), producer)?;
    let _producer = crate::file_lock::ExclusiveFileLock::acquire(file)?;
    let changed = store.connection().execute("UPDATE local_verifier_producers SET revoked=1,generation=generation+1 WHERE target=?1 AND producer=?2 AND generation=?3",params![owner.target(),producer,expected])?;
    if changed != 1 {
        return Err(VerificationError::Stale);
    }
    Ok(())
}
