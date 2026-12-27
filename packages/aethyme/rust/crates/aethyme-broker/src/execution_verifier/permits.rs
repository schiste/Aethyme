//! Existing permits and the producer lock.

use super::*;

/// Recover an already configured native producer at an explicit generation.
/// This never configures, rotates or revives producer authority. Dispatch
/// rechecks the catalogue under its existing shared producer guard.
pub fn existing_permit(
    store: &CollaborationStore,
    owner: &ControllerOwner,
    producer: &str,
    expected: i64,
) -> Result<ProducerPermit, VerificationError> {
    let _authority = target::authorize(store, owner)?;
    if !valid_name(producer) || expected < 1 {
        return Err(VerificationError::Producer);
    }
    let file = producer_lock(store, owner.target(), producer)?;
    file.lock_shared()?;
    let row:Option<(i64,String,Vec<u8>,String,bool)>=store.read_connection().query_row("SELECT generation,policy,body,epoch,revoked FROM local_verifier_producers WHERE target=?1 AND producer=?2",params![owner.target(),producer],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?,r.get(4)?))).optional()?;
    let (generation, identity, body, epoch, revoked) = row.ok_or(VerificationError::Producer)?;
    if generation != expected || revoked || epoch != owner.authority_epoch().as_str() {
        return Err(VerificationError::Stale);
    }
    let record = decode_record(&body, &POLICY)?;
    let policy: VerifierPolicy = serde_json::from_value(
        serde_json::from_slice::<serde_json::Value>(&body)?["policy"].clone(),
    )?;
    let revision = target::status(store, owner.target())?
        .revision
        .ok_or(VerificationError::Mismatch)?;
    if record.canonical_bytes() != body
        || record.id().as_str() != identity
        || policy.record()?.id() != record.id()
        || target::load_revision(store, &revision)?
            .spec
            .acceptance_policy
            != identity
    {
        return Err(VerificationError::Mismatch);
    }
    Ok(ProducerPermit {
        producer: producer.into(),
        generation,
        policy,
        epoch: owner.authority_epoch().clone(),
        target: owner.target().into(),
    })
}

/// Shared producer lock spans dispatch acknowledgement; catalogue changes take
/// it exclusively. External epoch authority is acquired first everywhere.
pub(crate) struct VerificationGuard {
    pub(super) _epoch: crate::local_authority::Guard,
    pub(super) _producer: std::fs::File,
}

pub(super) fn producer_lock(
    store: &CollaborationStore,
    target: &str,
    producer: &str,
) -> Result<std::fs::File, VerificationError> {
    let directory = store.project_dir().join("verifier-authority");
    std::fs::create_dir_all(&directory)?;
    crate::host_state::protect_host_state_path(&directory, true)?;
    let identity = ObjectDigest::of(&serde_json::to_vec(&(target, producer))?).hex();
    let path = directory.join(format!("{identity}.lock"));
    let file = crate::file_lock::open_lock_file(&path)?;
    crate::host_state::protect_host_state_path(&path, false)?;
    Ok(file)
}

pub(super) fn producer_guard(
    store: &CollaborationStore,
    owner: &ControllerOwner,
    permit: &ProducerPermit,
) -> Result<VerificationGuard, VerificationError> {
    let guard = target::authorize(store, owner)?;
    let lock = producer_lock(store, owner.target(), &permit.producer)?;
    lock.lock_shared()?;
    if permit.target != owner.target() || &permit.epoch != owner.authority_epoch() {
        return Err(VerificationError::Producer);
    }
    let record = permit.policy.record()?;
    let row:Option<(i64,String,Vec<u8>,String,i64)>=store.read_connection().query_row("SELECT generation,policy,body,epoch,revoked FROM local_verifier_producers WHERE target=?1 AND producer=?2",params![owner.target(),permit.producer],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?,r.get(4)?))).optional()?;
    if row
        != Some((
            permit.generation,
            record.id().to_string(),
            record.canonical_bytes(),
            permit.epoch.as_str().into(),
            0,
        ))
    {
        return Err(VerificationError::Producer);
    }
    Ok(VerificationGuard {
        _epoch: guard,
        _producer: lock,
    })
}
