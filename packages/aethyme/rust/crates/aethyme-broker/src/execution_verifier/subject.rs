//! The subject of a verification and its evidence body.

use super::*;

pub(super) fn now() -> Result<i64, VerificationError> {
    let ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_err(|_| VerificationError::Unfulfilled)?
        .as_millis();
    i64::try_from(ms).map_err(|_| VerificationError::Unfulfilled)
}

pub(super) fn subject_guard(
    store: &CollaborationStore,
    owner: &ControllerOwner,
    execution: &ExecutionSnapshot,
    artifact: &SealedArtifact,
    permit: &ProducerPermit,
) -> Result<VerificationGuard, VerificationError> {
    let guard = producer_guard(store, owner, permit)?;
    let state = target::status(store, owner.target())?;
    let policy_record = permit.policy.record()?;
    if state.phase != target::Phase::Verifying
        || state.revision.as_ref() != Some(execution.target_revision())
        || artifact.execution() != execution.id()
        || artifact.authority_epoch() != owner.authority_epoch()
        || artifact.runtime() != permit.policy.runtime
    {
        return Err(VerificationError::Mismatch);
    }
    let revision = target::load_revision(store, execution.target_revision())?;
    let spec = execution.spec();
    if revision.spec.acceptance_policy != policy_record.id().as_str()
        || permit.policy.harness != spec.harness
        || permit.policy.inventory != spec.assertion_inventory
        || permit.policy.runtime != spec.profile.runtime_profile
        || permit.policy.image != spec.profile.verifier_image
        || permit.policy.command != spec.verify
    {
        return Err(VerificationError::Mismatch);
    }
    if snapshot::load(store, execution.reference())? != *execution {
        return Err(VerificationError::Mismatch);
    }
    let _archive = crate::collaboration_gc::archive_use(store)?;
    let root:bool=store.read_connection().query_row("SELECT EXISTS(SELECT 1 FROM local_target_roots WHERE revision=?1 AND kind='object' AND reference=?2)",params![execution.target_revision().as_str(),artifact.record_object().hex()],|r|r.get(0))?;
    if !root {
        return Err(VerificationError::Mismatch);
    }
    artifact.verify_record(store, execution)?;
    let manifest = archive::read_object(store, &ObjectDigest::of_snapshot(&artifact.output_id()))?;
    if manifest != artifact.output.manifest.manifest_bytes() {
        return Err(VerificationError::Mismatch);
    }
    for entry in artifact.output.manifest.entries() {
        let bytes =
            archive::read_object(store, &ObjectDigest::from_bytes(*entry.content_sha256()))?;
        if artifact.output.files.get(entry.path()) != Some(&bytes) {
            return Err(VerificationError::Mismatch);
        }
    }
    Ok(guard)
}

pub(super) fn inventory_from_inputs(
    inputs: &snapshot::MaterializedInputs,
    policy: &VerifierPolicy,
) -> Result<AssertionInventory, VerificationError> {
    let path = inputs.harness_dir().join("harness/inventory.json");
    let mut file = std::fs::File::open(path)?;
    use std::io::Read;
    let mut bytes = Vec::new();
    file.by_ref()
        .take(4 * 1024 * 1024 + 1)
        .read_to_end(&mut bytes)?;
    let inventory = AssertionInventory::decode(&bytes)?;
    if inventory.id().as_str() != policy.inventory {
        return Err(VerificationError::Mismatch);
    }
    Ok(inventory)
}

pub(super) fn complete_pass(body: &EvidenceBody, inventory: &AssertionInventory) -> bool {
    inventory.cases.iter().all(|case| case.exit_code == 0)
        && body.result == VerificationOutcome::Passed
        && body.assertions.len() == inventory.cases.len()
        && body
            .assertions
            .iter()
            .zip(&inventory.cases)
            .all(|(observed, expected)| {
                observed.id == expected.id
                    && observed.outcome == VerificationOutcome::Passed
                    && observed.exit_code == Some(i32::from(expected.exit_code))
                    && observed.stdout.as_deref() == Some(&expected.stdout)
                    && observed.stderr.as_deref() == Some(&expected.stderr)
            })
}
