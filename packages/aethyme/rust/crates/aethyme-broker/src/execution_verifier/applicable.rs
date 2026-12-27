//! Which evidence applies at a time.

use super::*;

#[allow(clippy::too_many_arguments)]
fn applicable_guard_at(
    store: &CollaborationStore,
    owner: &ControllerOwner,
    execution: &ExecutionSnapshot,
    artifact: &SealedArtifact,
    permit: &ProducerPermit,
    evidence: &TrustedEvidence,
    inventory: &AssertionInventory,
    at: i64,
) -> Result<VerificationGuard, VerificationError> {
    let authority = subject_guard(store, owner, execution, artifact, permit)?;
    if inventory.id().as_str() != permit.policy.inventory
        || evidence.body.verification.len() != 64
        || !evidence
            .body
            .verification
            .bytes()
            .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
        || at < evidence.issued_ms
        || at >= evidence.expires_ms
        || evidence.expires_ms.checked_sub(evidence.issued_ms)
            != Some(permit.policy.max_age_ms as i64)
        || !complete_pass(&evidence.body, inventory)
    {
        return Err(VerificationError::Unfulfilled);
    }
    let expected = expected_body(
        owner,
        execution,
        artifact,
        permit,
        evidence.body.verification.clone(),
        evidence.body.assertions.clone(),
        VerificationOutcome::Passed,
    )?;
    if expected != evidence.body {
        return Err(VerificationError::Mismatch);
    }
    Ok(authority)
}

#[allow(clippy::too_many_arguments)]
pub(super) fn applicable_at(
    store: &CollaborationStore,
    owner: &ControllerOwner,
    execution: &ExecutionSnapshot,
    artifact: &SealedArtifact,
    permit: &ProducerPermit,
    evidence: &TrustedEvidence,
    inventory: &AssertionInventory,
    at: i64,
) -> Result<(), VerificationError> {
    applicable_guard_at(
        store, owner, execution, artifact, permit, evidence, inventory, at,
    )
    .map(|_| ())
}

/// Keep the producer/epoch locks through the caller's acceptance commit.
pub(crate) fn acceptance_guard(
    store: &CollaborationStore,
    owner: &ControllerOwner,
    execution: &ExecutionSnapshot,
    artifact: &SealedArtifact,
    permit: &ProducerPermit,
    evidence: &TrustedEvidence,
) -> Result<VerificationGuard, VerificationError> {
    let inputs = snapshot::materialize(store, owner, execution)?;
    let inventory = inventory_from_inputs(&inputs, &permit.policy)?;
    applicable_guard_at(
        store,
        owner,
        execution,
        artifact,
        permit,
        evidence,
        &inventory,
        now()?,
    )
}

/// Recheck present producer trust and policy; historical evidence stays data
/// after revoke/expiry/subject drift. This never advances an acceptance state.
pub fn applicable(
    store: &CollaborationStore,
    owner: &ControllerOwner,
    execution: &ExecutionSnapshot,
    artifact: &SealedArtifact,
    permit: &ProducerPermit,
    evidence: &TrustedEvidence,
) -> Result<(), VerificationError> {
    let inputs = snapshot::materialize(store, owner, execution)?;
    let inventory = inventory_from_inputs(&inputs, &permit.policy)?;
    applicable_at(
        store,
        owner,
        execution,
        artifact,
        permit,
        evidence,
        &inventory,
        now()?,
    )
}
