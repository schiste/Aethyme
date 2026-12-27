//! Preparing a verifier run.

use super::*;

/// Retain and bind an exact offline verifier input set before target proposal.
/// The caller supplies a full Git commit and the canonical literal inventory
/// bytes. This command creates a durable capture root, but grants no producer
/// authority and starts no workload.
pub fn prepare(
    store: &mut CollaborationStore,
    request: VerifierPreparationRequest<'_>,
) -> Result<PreparedVerifier, VerificationError> {
    let VerifierPreparationRequest {
        operation_id,
        harness_repository,
        harness_commit,
        inventory_bytes,
        plan,
        docker_cli,
        endpoint,
    } = request;
    let _response = crate::collaboration_sensitive::response_use(store)?;
    let inventory = AssertionInventory::decode(inventory_bytes)?;
    ensure_supported_inventory(&inventory)?;
    let commit = CommitOid::parse(harness_commit).map_err(|_| VerificationError::Mismatch)?;
    let pinned = archive::pin_commit(harness_repository, commit.as_str())?;
    if pinned != commit {
        return Err(VerificationError::Mismatch);
    }
    let source = archive::snapshot_of_commit(harness_repository, &commit)?;
    let inventory_entry = source
        .entries()
        .iter()
        .find(|entry| entry.path() == b"harness/inventory.json")
        .ok_or(VerificationError::Mismatch)?;
    if inventory_entry.kind() != EntryKind::Regular
        || inventory_entry.content_sha256() != &ObjectDigest::of(inventory_bytes).raw()
    {
        return Err(VerificationError::Mismatch);
    }

    let executor = DockerExecutor::probe_at(docker_cli, endpoint)?;
    let runtime = executor.runtime().clone();
    let harness_id = source.id();
    let policy = VerifierPolicy {
        profile: PROFILE.into(),
        runtime: runtime.id(),
        image: plan.image,
        harness: harness_id.as_str().into(),
        inventory: inventory.id().as_str().into(),
        command: plan.command,
        max_age_ms: plan.max_age_ms,
    };
    let policy_record = policy.record()?;

    let request = capture::CaptureRequest {
        operation_id,
        repository: harness_repository.to_path_buf(),
        base: commit.clone(),
        result: commit,
        policy: capture::CapturePolicy::Required,
        retention: capture::RetentionBoundary::UntilReleased,
    };
    let receipt = match capture::capture(store, &request)? {
        capture::CaptureOutcome::Acknowledged(receipt) => receipt,
        capture::CaptureOutcome::Incomplete { code, detail, .. } => {
            return Err(VerificationError::CaptureIncomplete { code, detail });
        }
    };
    if receipt.status != "retained_local"
        || receipt.retention != capture::RetentionBoundary::UntilReleased
        || receipt.base != harness_id
        || receipt.result != harness_id
    {
        return Err(VerificationError::Mismatch);
    }

    Ok(PreparedVerifier {
        policy,
        policy_id: policy_record.id(),
        runtime,
        capture: receipt,
        inventory_cases: inventory.cases().len(),
        inventory_sha256: ObjectDigest::of(inventory_bytes).hex(),
    })
}

pub(super) fn ensure_supported_inventory(
    inventory: &AssertionInventory,
) -> Result<(), VerificationError> {
    if inventory.cases().iter().any(|case| case.exit_code != 0) {
        return Err(VerificationError::Unsupported(
            NONZERO_EXIT_UNSUPPORTED.into(),
        ));
    }
    Ok(())
}

impl VerifierPolicy {
    pub fn record(&self) -> Result<Record, VerificationError> {
        if self.profile != PROFILE
            || self.max_age_ms == 0
            || self.max_age_ms > 3_600_000
            || !self.command.program.starts_with('/')
            || self.command.program.contains('\0')
            || self.command.program.len() > 4096
            || self
                .command
                .program
                .split('/')
                .any(|p| p == "." || p == "..")
            || self.command.arguments.len() > 128
            || self
                .command
                .arguments
                .iter()
                .any(|s| s.len() > 4096 || s.contains('\0'))
            || self.command.environment.len() > 64
            || self.command.environment.iter().any(|(k, v)| {
                k.is_empty()
                    || k.len() > 128
                    || !k
                        .bytes()
                        .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == b'_')
                    || v.len() > 4096
                    || v.contains('\0')
            })
        {
            return Err(VerificationError::Unsupported(
                "policy bounds/profile".into(),
            ));
        }
        digest(&self.runtime)?;
        digest(&self.image)?;
        digest(&self.harness)?;
        digest(&self.inventory)?;
        decode_record(
            &serde_json::to_vec(&serde_json::json!({"schema":POLICY_SCHEMA,"policy":self}))?,
            &POLICY,
        )
    }
}
