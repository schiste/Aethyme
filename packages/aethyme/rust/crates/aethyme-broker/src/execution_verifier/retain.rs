//! The expected evidence body and retaining it.

use super::*;

pub(super) fn expected_body(
    owner: &ControllerOwner,
    execution: &ExecutionSnapshot,
    artifact: &SealedArtifact,
    permit: &ProducerPermit,
    verification: String,
    assertions: Vec<AssertionObservation>,
    result: VerificationOutcome,
) -> Result<EvidenceBody, VerificationError> {
    Ok(EvidenceBody {
        verification,
        producer: permit.producer.clone(),
        generation: permit.generation.to_string(),
        epoch: owner.authority_epoch().as_str().into(),
        revision: execution.target_revision().to_string(),
        execution: execution.id().to_string(),
        candidate: execution.spec().candidate_source.clone(),
        artifact: artifact.id().to_string(),
        output: artifact.output_id().to_string(),
        policy: permit.policy.record()?.id().to_string(),
        runtime: permit.policy.runtime.clone(),
        image: permit.policy.image.clone(),
        harness: permit.policy.harness.clone(),
        inventory: permit.policy.inventory.clone(),
        profile: PROFILE.into(),
        result,
        assertions,
    })
}

pub(super) fn retain_evidence(
    store: &mut CollaborationStore,
    owner: &ControllerOwner,
    body: EvidenceBody,
    max_age_ms: u64,
    cancel: &AtomicBool,
    before_issue: impl FnOnce(),
) -> Result<TrustedEvidence, VerificationError> {
    let record = decode_record(
        &serde_json::to_vec(&serde_json::json!({"schema":EVIDENCE_SCHEMA,"observation":body}))?,
        &EVIDENCE,
    )?;
    let issued_ms = now()?;
    let expires_ms = issued_ms
        .checked_add(i64::try_from(max_age_ms).map_err(|_| VerificationError::Unfulfilled)?)
        .ok_or(VerificationError::Unfulfilled)?;
    let revision = RecordId::parse(&body.revision).map_err(|_| VerificationError::Mismatch)?;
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
    let physical = archive::put_object(store, &record.canonical_bytes())?;
    target::retain_artifacts_under_guards(store, &revision, &[], &[physical], &retention)?;
    let tx = store
        .connection()
        .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    before_issue();
    if body.result == VerificationOutcome::Passed && cancel.load(Ordering::SeqCst) {
        return Err(SupervisorError::Cancelled.into());
    }
    tx.execute("INSERT INTO local_verification_evidence(id,object,revision,producer,generation,issued_ms,expires_ms,body) VALUES(?1,?2,?3,?4,?5,?6,?7,?8)",params![record.id().as_str(),physical.hex(),body.revision,body.producer,body.generation,issued_ms,expires_ms,record.canonical_bytes()])?;
    if body.result == VerificationOutcome::Passed && cancel.load(Ordering::SeqCst) {
        return Err(SupervisorError::Cancelled.into());
    }
    tx.commit()?;
    Ok(TrustedEvidence {
        reference: EvidenceRef {
            id: record.id(),
            object: physical,
        },
        body,
        issued_ms,
        expires_ms,
    })
}
