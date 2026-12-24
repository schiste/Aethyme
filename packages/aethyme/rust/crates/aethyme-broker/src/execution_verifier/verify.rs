//! Running a verification.

use super::*;

/// Native verification consumes one current exact execution budget attempt.
#[allow(clippy::too_many_arguments)]
pub fn verify(
    store: &mut CollaborationStore,
    owner: &ControllerOwner,
    execution: &ExecutionSnapshot,
    artifact: &SealedArtifact,
    permit: &ProducerPermit,
    executor: &DockerExecutor,
    attempt: &crate::local_budget::Attempt,
    cancel: &AtomicBool,
) -> Result<TrustedEvidence, VerificationError> {
    subject_guard(store, owner, execution, artifact, permit)?;
    let policy = executor.resource_policy()?;
    let generation: String =
        store
            .read_connection()
            .query_row("SELECT lower(hex(randomblob(32)))", [], |r| r.get(0))?;
    let mut run = crate::execution_resources::Run::admit(
        policy,
        store,
        owner,
        execution,
        attempt,
        generation.clone(),
        executor.endpoint().into(),
        crate::execution_resources::verify_envelope(execution)?,
    )?;
    let result = verify_body(
        store,
        owner,
        execution,
        artifact,
        permit,
        executor,
        cancel,
        generation,
        crate::execution_resources::Admission::Bound(&mut run),
        Some(attempt),
    );
    if run
        .journal
        .objects
        .iter()
        .any(|o| !o.removed || o.id.is_none())
    {
        crate::local_budget::execution_unknown(
            store,
            owner,
            attempt,
            "unconfirmed independent verifier teardown",
        )?;
        return Err(VerificationError::Unfulfilled);
    }
    run.cleaned()?;
    run.finish(
        store,
        owner,
        attempt,
        &format!("{:?}", result.as_ref().map(|body| body.result)),
    )?;
    let body = result?;
    let _current = subject_guard(store, owner, execution, artifact, permit)?;
    retain_evidence(store, owner, body, permit.policy.max_age_ms, cancel, || {})
}

#[cfg(test)]
#[allow(clippy::too_many_arguments)]
pub(super) fn test_verify(
    store: &mut CollaborationStore,
    owner: &ControllerOwner,
    execution: &ExecutionSnapshot,
    artifact: &SealedArtifact,
    permit: &ProducerPermit,
    executor: &DockerExecutor,
    cancel: &AtomicBool,
) -> Result<TrustedEvidence, VerificationError> {
    let generation: String =
        store
            .read_connection()
            .query_row("SELECT lower(hex(randomblob(32)))", [], |r| r.get(0))?;
    let body = verify_body(
        store,
        owner,
        execution,
        artifact,
        permit,
        executor,
        cancel,
        generation,
        crate::execution_resources::Admission::ProfileOnly,
        None,
    )?;
    retain_evidence(store, owner, body, permit.policy.max_age_ms, cancel, || {})
}
