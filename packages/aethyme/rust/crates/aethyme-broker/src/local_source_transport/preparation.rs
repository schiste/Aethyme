//! Preparing and loading an intent.

use super::*;

/// Persist the exact subject and retained roots before any external write. A
/// caller nonce makes identical preparation idempotent; changing the subject
/// changes the ID. Missing Git history is reported, never invented from a ref.
pub fn prepare(
    store: &mut CollaborationStore,
    owner: &ControllerOwner,
    carrier: &GitCarrier,
    wave_id: &RecordId,
    nonce: &str,
    expected_old: Option<&CommitOid>,
) -> Result<Intent, TransportError> {
    let archive_guard = crate::collaboration_gc::archive_use(store)?;
    let response_guard = crate::collaboration_sensitive::response_use(store)?;
    let authority_guard = target::authorize(store, owner)?;
    let retention = target::ArtifactRetentionPermit::new(
        store,
        owner,
        &archive_guard,
        &response_guard,
        &authority_guard,
    )?;
    if nonce.len() != 64
        || !nonce
            .bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
    {
        return Err(TransportError::Invalid(
            "nonce requires 64 lowercase hex digits".into(),
        ));
    }
    carrier.check()?;
    let w = wave::load(store, wave_id)?;
    let commit = w.candidate_commit.as_ref().ok_or(TransportError::Missing)?;
    if commit.as_str().len() != 40 || expected_old.is_some_and(|oid| oid.as_str().len() != 40) {
        return Err(TransportError::Invalid(
            "this concrete Git profile requires SHA-1 objects".into(),
        ));
    }
    let s = IntentSpec {
        profile: PROFILE.into(),
        nonce: nonce.into(),
        project: store.project().as_str().into(),
        target: owner.target().into(),
        issuer: owner.issuer().into(),
        epoch: owner.authority_epoch().as_str().into(),
        revision: w.spec.revision.clone(),
        wave: w.id.to_string(),
        source: w
            .candidate_snapshot
            .as_ref()
            .ok_or(TransportError::Missing)?
            .to_string(),
        commit: commit.as_str().into(),
        tree: archive::raw_commit_tree(carrier.repo.root(), commit)?,
        peer: carrier.identity.coordination_key.clone(),
        remote_binding: remote_binding(carrier)?,
        repository_binding: carrier.repository_binding.clone(),
        destination: carrier.destination.clone(),
        expected_old: expected_old.map(|o| o.as_str().into()),
        session: carrier.session,
    };
    let record = canonical(&INTENT_SCHEMA, &s)?;
    let intent = Intent {
        id: record.id(),
        spec: s,
    };
    current(store, owner, &intent)?;
    source(store, carrier, &intent)?;
    target::retain_artifacts_under_guards(
        store,
        &parse_id(&intent.spec.revision)?,
        &[SourceSnapshotId::parse(&intent.spec.source)
            .map_err(|e| TransportError::Invalid(e.to_string()))?],
        &[],
        &retention,
    )?;
    let tx = store
        .connection()
        .transaction_with_behavior(TransactionBehavior::Immediate)?;
    let uncertain:bool=tx.query_row("SELECT EXISTS(SELECT 1 FROM local_source_transports WHERE peer=?1 AND destination=?2 AND dispatched=1 AND observation IN ('unobserved','unavailable') AND intent<>?3)",params![intent.spec.peer,intent.spec.destination,intent.id.as_str()],|r|r.get(0))?;
    if uncertain {
        return Err(TransportError::Unresolved);
    }
    tx.execute("INSERT OR IGNORE INTO local_source_transports (intent,revision,target,peer,destination,body,dispatched,observation,receipt) VALUES (?1,?2,?3,?4,?5,?6,0,'unobserved',NULL)",
        params![intent.id.as_str(),intent.spec.revision,intent.spec.target,intent.spec.peer,intent.spec.destination,record.canonical_bytes()])?;
    tx.commit()?;
    load(store, &intent.id)
}

pub fn load(store: &CollaborationStore, id: &RecordId) -> Result<Intent, TransportError> {
    let _response = crate::collaboration_sensitive::response_use(store)?;
    let (bytes,revision,target,peer,destination):(Vec<u8>,String,String,String,String)=store.read_connection().query_row(
        "SELECT body,revision,target,peer,destination FROM local_source_transports WHERE intent=?1",[id.as_str()],
        |r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?,r.get(4)?))).optional()?.ok_or(TransportError::Missing)?;
    let record = Record::decode(&bytes, &[&INTENT_SCHEMA])
        .map_err(|e| TransportError::Invalid(e.to_string()))?;
    let value: serde_json::Value = serde_json::from_slice(&record.canonical_bytes())?;
    let spec: IntentSpec = serde_json::from_value(value["spec"].clone())?;
    if record.id() != *id
        || bytes != record.canonical_bytes()
        || spec.revision != revision
        || spec.target != target
        || spec.peer != peer
        || spec.destination != destination
    {
        return Err(TransportError::Invalid(
            "forged transport index or record".into(),
        ));
    }
    Ok(Intent {
        id: id.clone(),
        spec,
    })
}
