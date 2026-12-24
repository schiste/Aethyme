//! One controller run.

use super::*;

#[allow(clippy::too_many_arguments)]
pub(super) fn run(
    store: &mut CollaborationStore,
    owner: &ControllerOwner,
    broker: &mut Broker,
    carrier: &GitCarrier,
    executor: &DockerExecutor,
    permit: &ProducerPermit,
    spec: &RunSpec,
    wave_id: &RecordId,
    cancel: &AtomicBool,
    destination: Option<&super::super::bare_destination::BareDestination>,
) -> Result<DriveResult, ControllerError> {
    check(store, owner, spec, cancel)?;
    // Reserve the trusted native/control allowance before any external work.
    // This lane charges the whole conservative envelope, not measured usage.
    let before = wave::load(store, wave_id)?;
    let control_units = budget::Units {
        time_ms: spec.policy.max_wall_ms,
        memory_bytes: 512 * 1024 * 1024,
        disk_bytes: 768 * 1024 * 1024,
        slots: 1,
        ..Default::default()
    };
    let control = reserve(
        store,
        owner,
        wave_id,
        &canonical(spec)?.id(),
        "control",
        control_units,
        if before.phase == WavePhase::Frozen {
            WorkKind::Composition
        } else {
            WorkKind::Verification
        },
        spec.deadline_ms,
    )?;
    let composed = wave::compose_with_source(store, owner, broker.repo_handle().root(), wave_id)?;
    let active = composed.wave;
    let source = composed.source;
    if active.phase != WavePhase::Verifying {
        budget::settle(
            store,
            owner,
            &control,
            control_units,
            &canonical(spec)?.id(),
        )?;
        close(store, owner, &control)?;
        return Ok(DriveResult::Held {
            wave: wave_id.clone(),
            detail: format!("composition {:?}", active.phase),
        });
    }
    let held = target::status(store, owner.target())?;
    if held.phase == Phase::WaitingForInput && held.resume_phase == Some(Phase::Verifying) {
        target::resume(store, owner, held.version)?;
    }
    check(store, owner, spec, cancel)?;
    let stage = native_stage(store, owner, broker, &spec.policy, wave_id)?;
    budget::settle(
        store,
        owner,
        &control,
        control_units,
        &canonical(spec)?.id(),
    )?;
    close(store, owner, &control)?;
    let native = match stage {
        NativeStage::Skipped(prepared) => prepared,
        NativeStage::Ran(completed) => {
            let observation = completed
                .observation
                .clone()
                .ok_or(ControllerError::Mismatch)?;
            let status = observation["status"]
                .as_str()
                .ok_or(ControllerError::Mismatch)?;
            let passed = observation["current_authority"] == true
                && (status == "passed"
                    || (spec.policy.allow_empty_native_gates
                        && matches!(status, "no_configuration" | "no_gates_triggered")));
            if !passed {
                let failed_checks = trusted_native_failed_checks(&observation);
                let resolution_hold = raise_failed_check_request(
                    store,
                    FailedCheckRequestContext {
                        owner,
                        repo: broker.repo_handle().root(),
                        spec,
                        wave_id,
                        cancel,
                        source: source.as_ref(),
                    },
                    failed_checks,
                )?;
                return Ok(DriveResult::Held {
                    wave: wave_id.clone(),
                    detail: resolution_hold.map_or_else(
                        || format!("native gates {status}"),
                        |reason| format!("native gates {status}; resolution held: {reason}"),
                    ),
                });
            }
            completed
        }
    };
    check(store, owner, spec, cancel)?;
    let mut execution_spec = spec.policy.execution.clone();
    execution_spec.candidate_source = active
        .candidate_snapshot
        .as_ref()
        .ok_or(ControllerError::Mismatch)?
        .to_string();
    let revision = RecordId::parse(&spec.revision).map_err(|_| ControllerError::Mismatch)?;
    let execution = snapshot::freeze(store, owner, &revision, execution_spec)?;
    let build_attempt = reserve(
        store,
        owner,
        wave_id,
        execution.id(),
        "build",
        build_envelope(&execution)?.units()?,
        WorkKind::Verification,
        spec.deadline_ms,
    )?;
    let built = executor.build(store, owner, &execution, &build_attempt, cancel)?;
    close(store, owner, &build_attempt)?;
    if built.outcome() != Outcome::Built {
        if built.outcome() == Outcome::CodeFailed {
            let resolution_hold = raise_failed_check_request(
                store,
                FailedCheckRequestContext {
                    owner,
                    repo: broker.repo_handle().root(),
                    spec,
                    wave_id,
                    cancel,
                    source: source.as_ref(),
                },
                vec![FailedCheck {
                    check: format!("native-build:{}:{}", execution.id(), built.generation()),
                }],
            )?;
            if let Some(reason) = resolution_hold {
                return Ok(DriveResult::Held {
                    wave: wave_id.clone(),
                    detail: format!("build {:?}; resolution held: {reason}", built.outcome()),
                });
            }
        }
        return Ok(DriveResult::Held {
            wave: wave_id.clone(),
            detail: format!("build {:?}", built.outcome()),
        });
    }
    let artifact = built.into_artifact().ok_or(ControllerError::Mismatch)?;
    check(store, owner, spec, cancel)?;
    let verify_attempt = reserve(
        store,
        owner,
        wave_id,
        execution.id(),
        "verification",
        verify_envelope(&execution)?.units()?,
        WorkKind::Verification,
        spec.deadline_ms,
    )?;
    let evidence = verifier::verify(
        store,
        owner,
        &execution,
        &artifact,
        permit,
        executor,
        &verify_attempt,
        cancel,
    )?;
    close(store, owner, &verify_attempt)?;
    if evidence.outcome() != VerificationOutcome::Passed {
        if evidence.outcome() == VerificationOutcome::AssertionFailed {
            let resolution_hold = raise_failed_check_request(
                store,
                FailedCheckRequestContext {
                    owner,
                    repo: broker.repo_handle().root(),
                    spec,
                    wave_id,
                    cancel,
                    source: source.as_ref(),
                },
                evidence
                    .failed_assertion_ids()
                    .into_iter()
                    .map(|check| FailedCheck { check })
                    .collect(),
            )?;
            if let Some(reason) = resolution_hold {
                return Ok(DriveResult::Held {
                    wave: wave_id.clone(),
                    detail: format!(
                        "verification {:?}; resolution held: {reason}",
                        evidence.outcome()
                    ),
                });
            }
        }
        return Ok(DriveResult::Held {
            wave: wave_id.clone(),
            detail: format!("verification {:?}", evidence.outcome()),
        });
    }
    check(store, owner, spec, cancel)?;
    let expected = CommitOid::parse(&native.spec.base_commit)?;
    let nonce = ObjectDigest::of(
        format!("controller-publish:{}:{}", wave_id, canonical(spec)?.id()).as_bytes(),
    )
    .hex();
    let intent = transport::prepare(store, owner, carrier, wave_id, &nonce, Some(&expected))?;
    let binding = acceptance::appoint(
        store,
        owner,
        broker,
        carrier,
        &intent.id,
        acceptance::ProviderRoute::GenericGit,
        &carrier.destination,
        64,
    )?;
    check(store, owner, spec, cancel)?;
    if let Some(destination) = destination {
        carrier.check()?;
        destination.revalidate()?;
        check(store, owner, spec, cancel)?;
    }
    let dispatch = transport::publish(store, owner, carrier, broker, &intent.id)?;
    check(store, owner, spec, cancel)?;
    if !dispatch_succeeded(dispatch.outcome) {
        return Ok(DriveResult::Held {
            wave: wave_id.clone(),
            detail: format!(
                "publication dispatch {:?}; explicit reconciliation required",
                dispatch.outcome
            ),
        });
    }
    // A successful write remains unobserved until the exact route is read.
    // Preserve that journal distinction before accepting or scheduling another
    // wave. This inspection never retries a write or reconciles broker ambiguity.
    let receipt = transport::inspect(store, owner, carrier, broker, &intent.id)?;
    check(store, owner, spec, cancel)?;
    if receipt.spec.observation != transport::Observation::Available
        || !receipt.spec.content_checked
        || receipt.spec.observed_oid.as_deref() != Some(intent.spec.commit.as_str())
    {
        return Ok(DriveResult::Held {
            wave: wave_id.clone(),
            detail: format!("publication observation {:?}", receipt.spec.observation),
        });
    }
    let grant = acceptance::qualify(
        store,
        owner,
        broker,
        carrier,
        binding.id(),
        &execution,
        &artifact,
        permit,
        &evidence,
    )?;
    check(store, owner, spec, cancel)?;
    let completion = complete_inner(
        store,
        owner,
        broker,
        carrier,
        wave_id,
        &grant,
        Some((spec.deadline_ms, cancel)),
    )?;
    Ok(DriveResult::Completed {
        completion: Box::new(completion),
        historical: false,
    })
}
