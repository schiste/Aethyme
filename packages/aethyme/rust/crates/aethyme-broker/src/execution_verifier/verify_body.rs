//! Verifying an evidence body.

use super::*;

/// Native verifier for the offline CLI profile. Every mandatory trial runs in
/// a new sandbox, with only its arguments/stdin and the sealed artifact. The
/// inventory and expected observations stay in the trusted native supervisor.
#[allow(clippy::too_many_arguments)]
pub(super) fn verify_body(
    store: &mut CollaborationStore,
    owner: &ControllerOwner,
    execution: &ExecutionSnapshot,
    artifact: &SealedArtifact,
    permit: &ProducerPermit,
    executor: &DockerExecutor,
    cancel: &AtomicBool,
    verification: String,
    mut admission: crate::execution_resources::Admission<'_>,
    attempt: Option<&crate::local_budget::Attempt>,
) -> Result<EvidenceBody, VerificationError> {
    subject_guard(store, owner, execution, artifact, permit)?;
    if execution.spec().preparation.is_some() || execution.spec().dataset.is_some() {
        return Err(VerificationError::Unsupported(
            "offline CLI preparation/dataset".into(),
        ));
    }
    if executor.runtime().id() != permit.policy.runtime {
        return Err(VerificationError::Mismatch);
    }
    let inputs =
        snapshot::materialize_in(store, owner, execution, executor.optional_temporary_root())?;
    let inventory = inventory_from_inputs(&inputs, &permit.policy)?;
    ensure_supported_inventory(&inventory)?;
    let mut assertions = Vec::new();
    let mut result = VerificationOutcome::Passed;
    for (index, case) in inventory.cases.iter().enumerate() {
        if cancel.load(Ordering::SeqCst) {
            result = VerificationOutcome::Cancelled;
            break;
        }
        let generation = format!("{verification}-{index}");
        let trial = executor.observe_cli(
            store,
            execution,
            artifact,
            &generation,
            &case.arguments,
            &hex_bytes(&case.stdin_hex)?,
            admission.reborrow(),
            cancel,
            || {
                let producer = subject_guard(store, owner, execution, artifact, permit)
                    .map_err(|_| SupervisorError::Cancelled)?;
                let budget = if let Some(attempt) = attempt {
                    Some(crate::local_budget::execution_guard(
                        store,
                        owner,
                        attempt,
                        execution,
                        crate::execution_resources::verify_envelope(execution)?.units()?,
                    )?)
                } else {
                    None
                };
                Ok((producer, budget))
            },
        );
        let observation = match trial {
            Ok(observed) => {
                let stdout = format!("sha256:{}", ObjectDigest::of(&observed.stdout).hex());
                let stderr = format!("sha256:{}", ObjectDigest::of(&observed.stderr).hex());
                let outcome = if observed.exit == i32::from(case.exit_code)
                    && stdout == case.stdout
                    && stderr == case.stderr
                {
                    VerificationOutcome::Passed
                } else {
                    VerificationOutcome::AssertionFailed
                };
                AssertionObservation {
                    id: case.id.clone(),
                    outcome,
                    exit_code: Some(observed.exit),
                    stdout: Some(stdout),
                    stderr: Some(stderr),
                }
            }
            Err(error) => AssertionObservation {
                id: case.id.clone(),
                outcome: classify(&error),
                exit_code: None,
                stdout: None,
                stderr: None,
            },
        };
        result = observation.outcome;
        assertions.push(observation);
        if result != VerificationOutcome::Passed {
            break;
        }
    }
    let _authority = subject_guard(store, owner, execution, artifact, permit)?;
    if cancel.load(Ordering::SeqCst) {
        result = VerificationOutcome::Cancelled;
    }
    let body = expected_body(
        owner,
        execution,
        artifact,
        permit,
        verification,
        assertions,
        result,
    )?;
    if body.result == VerificationOutcome::Passed && !complete_pass(&body, &inventory) {
        return Err(VerificationError::Unfulfilled);
    }
    Ok(body)
}
