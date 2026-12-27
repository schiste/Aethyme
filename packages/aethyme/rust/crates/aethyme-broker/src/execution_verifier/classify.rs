//! Loading and classifying evidence.

use super::*;

/// Reload only the authority-controlled journal. An arbitrary CAS object with
/// identical-looking result fields is never treated as a producer receipt.
pub fn load_evidence(
    store: &CollaborationStore,
    owner: &ControllerOwner,
    execution: &ExecutionSnapshot,
    artifact: &SealedArtifact,
    permit: &ProducerPermit,
    reference: &EvidenceRef,
) -> Result<TrustedEvidence, VerificationError> {
    let _authority = subject_guard(store, owner, execution, artifact, permit)?;
    type JournalRow = (String, String, String, i64, i64, i64, Vec<u8>);
    let row:Option<JournalRow>=store.read_connection().query_row("SELECT object,revision,producer,generation,issued_ms,expires_ms,body FROM local_verification_evidence WHERE id=?1",[reference.id.as_str()],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?,r.get(4)?,r.get(5)?,r.get(6)?))).optional()?;
    let Some((object, revision, producer, generation, issued_ms, expires_ms, bytes)) = row else {
        return Err(VerificationError::Unfulfilled);
    };
    if object != reference.object.hex()
        || revision != execution.target_revision().as_str()
        || producer != permit.producer
        || generation != permit.generation
        || bytes.len() > 1024 * 1024
    {
        return Err(VerificationError::Mismatch);
    }
    let rooted:bool=store.read_connection().query_row("SELECT EXISTS(SELECT 1 FROM local_target_roots WHERE revision=?1 AND kind='object' AND reference=?2)",params![revision,object],|r|r.get(0))?;
    if !rooted {
        return Err(VerificationError::Mismatch);
    }
    let retained = archive::read_object(store, &reference.object)?;
    if retained != bytes {
        return Err(VerificationError::Mismatch);
    }
    let record = decode_record(&bytes, &EVIDENCE)?;
    if record.id() != reference.id || record.canonical_bytes() != bytes {
        return Err(VerificationError::Mismatch);
    }
    let value: serde_json::Value = serde_json::from_slice(&bytes)?;
    let evidence = TrustedEvidence {
        reference: reference.clone(),
        body: serde_json::from_value(value["observation"].clone())?,
        issued_ms,
        expires_ms,
    };
    applicable(store, owner, execution, artifact, permit, &evidence)?;
    Ok(evidence)
}

pub(super) fn classify(error: &SupervisorError) -> VerificationOutcome {
    match error {
        SupervisorError::Cancelled => VerificationOutcome::Cancelled,
        SupervisorError::TimedOut => VerificationOutcome::TimedOut,
        SupervisorError::Tampered(_) => VerificationOutcome::TamperingDetected,
        SupervisorError::Inconclusive(_) => VerificationOutcome::Inconclusive,
        _ => VerificationOutcome::InfrastructureDeferred,
    }
}
