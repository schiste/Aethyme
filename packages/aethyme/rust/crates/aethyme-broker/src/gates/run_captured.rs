//! The run of the selected gates.

use super::*;

/// The telemetry/cache ordering tests supply a fixed profile, rather than
/// depending on unrelated host tool probes completing before their deadline.
/// Production callers always pass the real bounded capture above.
#[allow(clippy::too_many_arguments)]
pub(super) fn run_selections_with_profile_capture<
    CachedEventAdmission,
    GateAdmission,
    CaptureProfile,
>(
    store: &mut BrokerStore,
    main_root: &Path,
    checkout: &GitRepo,
    selections: Vec<Selection<'_>>,
    session_id: Option<i64>,
    cache_policy: CachePolicy,
    runtime: GateRuntimeContext<'_>,
    mut database_write_admission: CachedEventAdmission,
    mut gate_admission: GateAdmission,
    mut capture_profile: CaptureProfile,
) -> Result<Vec<GateRunOutcome>, crate::broker::BrokerOpError>
where
    CachedEventAdmission: FnMut(&BrokerStore, &Path) -> Option<String>,
    GateAdmission: FnMut(&BrokerStore, &Path, &GitRepo, &Gate) -> Option<String>,
    CaptureProfile: FnMut(&Path, Option<&std::ffi::OsStr>) -> crate::gate_profile::ExecutionProfile,
{
    let progress = runtime.progress;
    let early_verification = progress.early_verification_cancelled().is_some();
    let admission_host = runtime.admission_host;
    let mut invocation_artifact_use = Some(begin_gate_artifact_use(
        store,
        main_root,
        checkout,
        session_id,
        runtime.deadline,
    )?);
    invocation_artifact_use
        .as_mut()
        .expect("invocation marker was just created")
        .dispatch_attempted();
    let hash = {
        let _span = crate::phase_telemetry::span("gate_inputs_tree_hash");
        if runtime.fresh_checkout {
            checkout.working_tree_hash_observation_for_fresh_checkout()
        } else {
            checkout.working_tree_hash_observation()
        }
    };
    if hash.writers_quiescent {
        invocation_artifact_use
            .as_mut()
            .expect("invocation marker remains until a gate is selected")
            .confirm_no_spawn_or_quiescence();
    }
    // A timeout or output-cap failure may have stopped every owned writer.
    // Settle that proven case too; unresolved cleanup keeps its marker.
    let tree = hash.result?;
    if let Some(session_id) = session_id
        && !early_verification
    {
        // This stop/recovery pass precedes admission for a new gate so
        // obsolete process groups are stopped promptly. It records one
        // cancellation row per stale pidfile; these writes reconcile existing
        // runs, not a new dispatch. If a row write fails, the error leaves that
        // pidfile for a later recovery pass.
        let _span = crate::phase_telemetry::span("gate_cancel_obsolete_runs");
        cancel_obsolete_runs(store, main_root, session_id, &tree)?;
    }

    let log_dir = main_root.join(".aethyme/logs/gates");
    let run_dir = running_dir(main_root);
    // Written into each owner lock so automatic checkout removal can tell
    // this run's checkout from others; unresolvable means "owner unknown".
    let mut gate_checkout_root = std::fs::canonicalize(checkout.root()).ok();
    // A slot handoff replaces the checkout: the same commit, materialized in
    // whichever slot was re-acquired. `checkout_released` is set while no
    // slot is held, so nothing reads a checkout that is no longer this run's.
    let slot_handoff = runtime.slot_handoff.filter(|_| !early_verification);
    let original_checkout = checkout;
    let mut handed_off_checkout: Option<GitRepo> = None;
    let mut checkout_released = false;

    let mut outcomes = Vec::new();
    let mut expensive_advisories_surfaced = false;
    let mut subprocess_path = None;
    let mut subprocess_path_captured = false;
    let mut execution_profile = None;
    'gates: for selection in selections {
        let checkout = handed_off_checkout.as_ref().unwrap_or(original_checkout);
        if progress.early_verification_cancelled() == Some(true)
            || (early_verification
                && runtime
                    .deadline
                    .is_some_and(|deadline| Instant::now() >= deadline))
        {
            break;
        }
        if !subprocess_path_captured {
            subprocess_path = crate::git::sanitized_subprocess_path();
            subprocess_path_captured = true;
        }
        let bounded_gate;
        let gate = if let Some(deadline) = runtime.deadline {
            bounded_gate = {
                let mut gate = selection.gate.clone();
                gate.resource_wait_seconds = gate
                    .resource_wait_seconds
                    .min(deadline.saturating_duration_since(Instant::now()).as_secs());
                gate
            };
            &bounded_gate
        } else {
            selection.gate
        };
        let worker_id = gate_worker_id(session_id, &gate.name);
        let mut artifact_use = invocation_artifact_use.take();
        if gate.cache && execution_profile.is_none() {
            let mut profile_guard = match artifact_use.take() {
                Some(profile_guard) => profile_guard,
                None => begin_gate_artifact_use(
                    store,
                    main_root,
                    checkout,
                    session_id,
                    runtime.deadline,
                )?,
            };
            // Profile capture runs repository-selected binaries before the
            // cache lookup. Retain the durable pre-dispatch marker unless the
            // capture reports that every owned probe group was reaped or did
            // not spawn.
            profile_guard.dispatch_attempted();
            // The comparison base is deliberately not part of this identity:
            // a gate that reads `AETHYME_GATE_BASE_COMMIT` must set
            // `cache = false`, so a cached verdict depends only on the tree,
            // gate definition and execution profile, and a session's proof
            // stays reusable by a submission of the same tree.
            let profile = {
                let _span = crate::phase_telemetry::span("gate_execution_profile");
                capture_profile(checkout.root(), subprocess_path.as_deref())
            };
            if !profile.writers_quiescent() {
                return Err(crate::BrokerError::Io {
                    path: checkout.root().to_path_buf(),
                    source: std::io::Error::other(format!(
                        "execution-profile probe quiescence is unknown ({}); gate dispatch refused and artifact-use marker retained",
                        profile.incomplete()
                    )),
                }
                .into());
            }
            profile_guard.confirm_no_spawn_or_quiescence();
            artifact_use = Some(profile_guard);
            execution_profile = Some(profile);
        }
        let profile = if gate.cache {
            execution_profile.as_ref()
        } else {
            None
        };
        let cache_provenance = profile.map(crate::gate_profile::ExecutionProfile::provenance);
        // Cache: conclusive result for this exact tree, any session. The
        // hit is recorded as an event so saved execution time is
        // measurable (kill-criterion accounting). Gates that inspect
        // commit metadata must opt out: the tree can stay identical while
        // commit bodies change.
        let wait_started = Instant::now();
        let eligible = cache_policy == CachePolicy::Use && gate.cache;
        let profile_digest = eligible
            .then(|| profile.and_then(crate::gate_profile::ExecutionProfile::digest))
            .flatten();
        if early_verification && profile_digest.is_none() {
            progress.report(
                "Early verification skipped because this gate has no reusable execution profile",
            );
            break;
        }
        let lookup = |store: &BrokerStore, digest| {
            store.cached_gate_result_for_execution_profile(
                &gate.name,
                &tree,
                &gate.definition_hash,
                digest,
            )
        };
        let mut cached_result = profile_digest
            .map(|digest| lookup(store, digest))
            .transpose()?
            .flatten();
        let mut shared_wait = false;
        // Hold the producer claim until the command's result is durable.
        let mut verdict_claim = None;
        if cached_result.is_none() {
            if artifact_use.is_none() {
                artifact_use = Some(begin_gate_artifact_use(
                    store,
                    main_root,
                    checkout,
                    session_id,
                    runtime.deadline,
                )?);
            }
            // A completed cache hit remains available during storage pressure.
            // A miss must pass admission before creating its rendezvous file.
            if let Some(diagnostic) = gate_admission(store, main_root, checkout, gate) {
                artifact_use
                    .as_mut()
                    .expect("storage admission has an artifact marker")
                    .finish_not_started()
                    .map_err(|source| crate::BrokerError::Io {
                        path: checkout.root().to_path_buf(),
                        source,
                    })?;
                let database_refusal = database_write_admission(store, main_root);
                outcomes.push(gate_storage_resource_failure(
                    store,
                    gate,
                    &tree,
                    session_id,
                    &diagnostic,
                    database_refusal.as_deref(),
                    progress,
                )?);
                break;
            }

            if let Some(digest) = profile_digest {
                let shard = gate_verdict_shard(gate, &tree, digest);
                (verdict_claim, shared_wait) =
                    claim_gate_verdict(main_root, shard, runtime.deadline, progress).map_err(
                        |source| crate::BrokerError::Io {
                            path: main_root.join(".aethyme/run"),
                            source,
                        },
                    )?;
                if early_verification && verdict_claim.is_none() {
                    break;
                }
                if shared_wait {
                    let marker = artifact_use
                        .as_mut()
                        .expect("verdict wait has an artifact marker");
                    marker.dispatch_attempted();
                    let observation = {
                        let _span = crate::phase_telemetry::span("gate_shared_wait_tree_hash");
                        checkout.working_tree_hash_observation()
                    };
                    if observation.writers_quiescent {
                        marker.confirm_no_spawn_or_quiescence();
                    }
                    if observation.result? != tree {
                        return Err(crate::BrokerError::Io {
                            path: checkout.root().to_path_buf(),
                            source: std::io::Error::other(
                                "gate inputs changed while waiting for a shared verdict; retry against the current tree",
                            ),
                        }.into());
                    }
                }
                cached_result = lookup(store, digest)?;
                if cached_result.is_none() && verdict_claim.is_none() {
                    outcomes.push(gate_storage_resource_failure(
                        store,
                        gate,
                        &tree,
                        session_id,
                        "shared gate verdict wait expired; retry after the in-flight run completes",
                        database_write_admission(store, main_root).as_deref(),
                        progress,
                    )?);
                    break;
                }
            }
        }
        if eligible && profile_digest.is_none() {
            progress.report(&format!(
                "gate {} cache unavailable: execution profile could not be captured ({})",
                gate.name,
                profile.map_or_else(String::new, |profile| profile.incomplete())
            ));
        }
        if let Some(hit) = cached_result {
            let shared_wait_ms = shared_wait.then(|| wait_started.elapsed().as_millis() as i64);
            drop(verdict_claim);
            if shared_wait {
                let _span = crate::phase_telemetry::span("gate_verdict_joined");
            }
            if let Some(mut artifact_use) = artifact_use.take() {
                artifact_use
                    .finish_not_started()
                    .map_err(|source| crate::BrokerError::Io {
                        path: checkout.root().to_path_buf(),
                        source,
                    })?;
            }
            let saved_ms = hit.duration_ms.unwrap_or(0);
            progress.report(&format!(
                "gate {} cached ({}, tree {}, source run {}, saved {}ms)",
                gate.name,
                hit.status.as_str(),
                short_tree_hash(&tree),
                hit.id,
                saved_ms
            ));
            if let Some(diagnostic) = database_write_admission(store, main_root) {
                progress.report(&format!(
                    "Warning: gate {} cache hit event unrecorded because {diagnostic}",
                    gate.name
                ));
            } else {
                crate::warn_unrecorded(
                    "record the gate cache hit event",
                    store.append_event(
                        crate::events::GATE_CACHED,
                        session_id,
                        Some(&crate::events::gate_cache_hit_payload(
                            &hit,
                            cached_failure_class(hit.status),
                            cache_provenance
                                .as_ref()
                                .expect("profile-backed cache lookup has provenance"),
                            shared_wait_ms,
                        )),
                    ),
                );
            }
            let failed = hit.status == GateStatus::Fail;
            outcomes.push(GateRunOutcome {
                gate: gate.name.clone(),
                run_id: Some(hit.id),
                tree_hash: tree.clone(),
                definition_hash: gate.definition_hash.clone(),
                cache_provenance: cache_provenance.clone(),
                resource_lease: None,
                managed_cache: None,
                broker_database: None,
                status: hit.status,
                failure_class: cached_failure_class(hit.status),
                cached: true,
                exit_code: hit.exit_code,
                duration_ms: hit.duration_ms,
                wait_duration_ms: Some(shared_wait_ms.unwrap_or_default()),
                first_output_ms: hit.first_output_ms,
                output_bytes: hit.output_bytes,
                log_path: hit.log_path,
                // Not executed now: today's load says nothing about the run
                // whose verdict is reused, so the cache hit reports none.
                environment: GateEnvironment::default(),
                host_fault: false,
                environment_text_test_failure: false,
            });
            if failed {
                break;
            }
            continue;
        }

        let mut artifact_use = artifact_use.expect("a cache miss has an artifact marker");

        // Cache: bypass is an execution choice, so record it only after the
        // storage admission check establishes that the gate can proceed.
        if cache_policy == CachePolicy::Bypass {
            crate::warn_unrecorded(
                "record the gate cache bypass event",
                store.append_event(
                    crate::events::GATE_CACHE_BYPASSED,
                    session_id,
                    Some(&crate::events::gate_cache_bypassed_payload(
                        &gate.name, &tree,
                    )),
                ),
            );
        }
        // Measurement only: one record per cacheable lookup that reused
        // nothing, so hits / (hits + misses) is computable. Like the bypass
        // record it waits for storage admission, so a gate refused before it
        // could run (and a refused database write) leaves no record, and a
        // failed write never fails the gate.
        if eligible {
            let reason = if profile_digest.is_some() {
                crate::events::GateCacheMissReason::NoReusableVerdict
            } else {
                crate::events::GateCacheMissReason::ProfileIncomplete
            };
            crate::warn_unrecorded(
                "record the gate cache miss event",
                store.append_event(
                    crate::events::GATE_CACHE_MISSED,
                    session_id,
                    Some(&crate::events::gate_cache_missed_payload(
                        &gate.name, &tree, reason,
                    )),
                ),
            );
        }

        // The selected volumes have been checked. Directory creation is best
        // effort as before; opening the owner lock, pidfile, or log reports an
        // actionable I/O error if a path became unavailable in the meantime.
        let _ = std::fs::create_dir_all(&log_dir);
        let _ = std::fs::create_dir_all(&run_dir);

        if gate.cost > 1 && !expensive_advisories_surfaced {
            expensive_advisories_surfaced = true;
            if let Some(session_id) = session_id
                && let Ok(advisories) = store.outstanding_advisories_for_session(session_id)
            {
                crate::warn_unrecorded(
                    "record advisory delivery",
                    store.record_advisories_shown(
                        &advisories,
                        crate::AdvisoryDeliverySurface::PreGate,
                    ),
                );
                for line in crate::advisories::session_notice_lines(&advisories) {
                    progress.report(&line);
                }
            }
        }

        let log_path = log_dir.join(format!(
            "{}-{}-{}.log",
            gate.name,
            &tree[..8.min(tree.len())],
            worker_id
        ));
        let owner_dir = run_dir.join("owners");
        // Resolved now, while this run's checkout exists: after a handoff the
        // admission waits run with no checkout, and the re-acquired one is the
        // same repository.
        let repository = git_origin_fingerprint(checkout);
        let checkout_root = checkout.root().to_path_buf();
        // A submit verification never waits inside its slot. One host-load
        // reading, then the owner locks and host resources are tried without
        // waiting; if any of them would wait, or the attempt failed in a way
        // the established path would retry or wait on, the slot is given back
        // and the waits below run with no slot held. Anything else (no
        // handoff, an immediate admission, or a refusal a gate with no wait
        // budget gets at once) takes the established path inside the slot.
        let mut yielded = false;
        let mut admitted_in_slot = None;
        if let Some(handoff) = slot_handoff {
            let probe = crate::phase_telemetry::span("gate_slot_admission_probe");
            // Which wait made the gate give its slot back, if any.
            let trigger = if crate::gate_admission::load_would_wait(gate, admission_host) {
                Some("load")
            } else {
                match GateOwnerLocks::try_acquire(
                    &owner_dir,
                    &gate.name,
                    &selection.owner_paths,
                    &gate_owner_holder_record(
                        &worker_id,
                        crate::clock::epoch_ms(),
                        gate_checkout_root.as_deref(),
                    ),
                ) {
                    Ok(None) => Some("owner_locks"),
                    // The established path would retry it with no bound but
                    // the deadline; never inside a slot.
                    Err(_) => Some("probe_error"),
                    Ok(Some(locks)) => match acquire_gate_resources_within(
                        gate,
                        &repository,
                        &checkout_root,
                        &tree,
                        &worker_id,
                        progress,
                        runtime.deadline,
                        runtime.storage.clone(),
                        Some(Duration::ZERO),
                    ) {
                        Ok(resources) => {
                            admitted_in_slot = Some((locks, resources));
                            None
                        }
                        // A gate with no wait budget is refused at once
                        // either way; keeping the slot keeps that unchanged.
                        Err(GateResourceRefusal::Contended(_)) => {
                            (gate.resource_wait_seconds > 0).then_some("resources")
                        }
                        Err(GateResourceRefusal::Failed(_)) => {
                            (gate.resource_wait_seconds > 0).then_some("probe_error")
                        }
                    },
                }
            };
            drop(probe);
            if let Some(trigger) = trigger {
                let _release = crate::phase_telemetry::span("gate_slot_release");
                crate::phase_telemetry::add_keyed(
                    "gate_slot_release_trigger",
                    trigger,
                    Duration::ZERO,
                );
                artifact_use
                    .finish_not_started()
                    .map_err(|source| crate::BrokerError::Io {
                        path: checkout_root.clone(),
                        source,
                    })?;
                progress.report(&format!(
                    "gate {} must wait ({trigger}); releasing its verification slot \
                     until host load, owner locks and host resources admit it",
                    gate.name
                ));
                handoff.release(store);
                yielded = true;
                checkout_released = true;
            }
        }
        // Errors after a release name the repository, never the checkout that
        // was given back (it may already belong to another submit).
        let error_root = if yielded {
            main_root.to_path_buf()
        } else {
            checkout_root.clone()
        };
        let mut requeues = 0;
        let (owner_locks, mut resource_runtime, reacquired) = 'admission: loop {
            if let Some((locks, resources)) = admitted_in_slot.take() {
                break 'admission (locks, resources, None);
            }
            let outside_slot =
                yielded.then(|| crate::phase_telemetry::span("gate_admission_wait_outside_slot"));
            // Before owner locks, leases and the timeout clock: see gate_admission.
            let load_admission = {
                let _span = crate::phase_telemetry::span("gate_load_admission");
                crate::gate_admission::admit_gate_with(gate, progress, admission_host)
            };
            if let crate::gate_admission::Admission::BoundReached {
                waited,
                last,
                threshold,
            } = load_admission
            {
                if early_verification {
                    break 'gates;
                }
                artifact_use
                    .finish_not_started()
                    .map_err(|source| crate::BrokerError::Io {
                        path: error_root.clone(),
                        source,
                    })?;
                let diagnostic = format!(
                    "host load stayed above its admission threshold for {}s: {}; retry after load falls",
                    waited.as_secs(),
                    crate::gate_admission::describe(last, threshold)
                );
                let wait_duration_ms = wait_started.elapsed().as_millis() as i64;
                let outcome = record_gate_preflight_resource_failure(
                    store,
                    GatePreflightResourceFailure {
                        gate,
                        tree: &tree,
                        session_id,
                        wait_duration_ms,
                        log_path: &log_path,
                        diagnostic: &diagnostic,
                        progress,
                    },
                )?;
                outcomes.push(outcome);
                break 'gates;
            }
            let owner_locks = {
                let _span = crate::phase_telemetry::span("gate_owner_lock_wait");
                GateOwnerLocks::acquire_bounded(
                    &owner_dir,
                    &gate.name,
                    &selection.owner_paths,
                    &gate_owner_holder_record(
                        &worker_id,
                        crate::clock::epoch_ms(),
                        // No checkout is this run's while it waits without a slot.
                        gate_checkout_root.as_deref().filter(|_| !yielded),
                    ),
                    heartbeat_interval(),
                    progress,
                    (main_root, session_id),
                    runtime.deadline,
                )
            };
            let owner_locks = match owner_locks {
                Ok(locks) => locks,
                Err(source)
                    if early_verification
                        && matches!(
                            source.kind(),
                            std::io::ErrorKind::TimedOut | std::io::ErrorKind::WouldBlock
                        ) =>
                {
                    break 'gates;
                }
                Err(source) if source.kind() == std::io::ErrorKind::TimedOut => {
                    artifact_use
                        .finish_not_started()
                        .map_err(|source| crate::BrokerError::Io {
                            path: error_root.clone(),
                            source,
                        })?;
                    outcomes.push(record_gate_preflight_resource_failure(store,GatePreflightResourceFailure {
                        gate,tree:&tree,session_id,wait_duration_ms:wait_started.elapsed().as_millis() as i64,
                        log_path:&log_path,diagnostic:"native gate admission deadline exhausted before command dispatch",progress,
                    })?);
                    break 'gates;
                }
                Err(source) => {
                    artifact_use.finish_not_started().map_err(|settlement| crate::BrokerError::Io {
                        path: error_root.clone(),
                        source: std::io::Error::new(
                            settlement.kind(),
                            format!("{source}; could not settle pre-dispatch artifact marker: {settlement}"),
                        ),
                    })?;
                    return Err(crate::BrokerError::Io {
                        path: owner_dir,
                        source,
                    }
                    .into());
                }
            };
            let resource_admission = {
                let _span = crate::phase_telemetry::span("gate_resource_admission");
                acquire_gate_resources(
                    gate,
                    &repository,
                    &checkout_root,
                    &tree,
                    &worker_id,
                    progress,
                    runtime.deadline,
                    runtime.storage.clone(),
                )
            };
            let mut resource_runtime = match resource_admission {
                Ok(runtime) => runtime,
                Err(message) => {
                    drop(owner_locks);
                    artifact_use
                        .finish_not_started()
                        .map_err(|source| crate::BrokerError::Io {
                            path: error_root.clone(),
                            source,
                        })?;
                    let diagnostic = format!("host resource acquisition failed: {message}");
                    let outcome = record_gate_preflight_resource_failure(
                        store,
                        GatePreflightResourceFailure {
                            gate,
                            tree: &tree,
                            session_id,
                            wait_duration_ms: wait_started.elapsed().as_millis() as i64,
                            log_path: &log_path,
                            diagnostic: &diagnostic,
                            progress,
                        },
                    )?;
                    outcomes.push(outcome);
                    break 'gates;
                }
            };
            drop(outside_slot);
            if !yielded {
                break 'admission (owner_locks, resource_runtime, None);
            }
            // Holding everything the gate waited for: take a slot again, ahead
            // of every new arrival, for at most the hold bound.
            let handoff = slot_handoff.expect("only a slot handoff yields");
            let reacquired = {
                let _span = crate::phase_telemetry::span("gate_slot_reacquire");
                let interval = resource_runtime
                    .as_ref()
                    .map_or_else(heartbeat_interval, GateResourceRuntime::renewal_interval);
                let mut next_renewal = Instant::now() + interval;
                let mut keepalive = || {
                    if Instant::now() < next_renewal {
                        return;
                    }
                    next_renewal = Instant::now() + interval;
                    if let Some(resources) = resource_runtime.as_mut() {
                        crate::warn_unrecorded(
                            "renew a gate's host resources while it waits for a verification slot",
                            resources.renew(),
                        );
                    }
                };
                handoff.reacquire(&mut keepalive)
            };
            match reacquired {
                Ok(Some(reacquired)) => {
                    break 'admission (owner_locks, resource_runtime, Some(reacquired));
                }
                Ok(None) => {
                    // No slot freed within the bound: hand the cache lease,
                    // host build units and owner locks on to whoever queues
                    // for them, and queue again (at the back of the FIFO).
                    let _span = crate::phase_telemetry::span("gate_resource_requeue");
                    release_gate_resources(&mut resource_runtime);
                    drop(owner_locks);
                    if requeues >= handoff.requeue_limit() {
                        // Bounded like an exhausted resource wait: defer the
                        // gate before it starts, retryable, with no verdict.
                        crate::phase_telemetry::add(
                            "gate_slot_wait_requeue_limit_reached",
                            Duration::ZERO,
                        );
                        artifact_use.finish_not_started().map_err(|source| {
                            crate::BrokerError::Io {
                                path: error_root.clone(),
                                source,
                            }
                        })?;
                        let diagnostic = format!(
                            "no verification slot freed while the gate held its host resources, \
                             {} time(s); retry when fewer long gates are running",
                            requeues + 1
                        );
                        let outcome = record_gate_preflight_resource_failure(
                            store,
                            GatePreflightResourceFailure {
                                gate,
                                tree: &tree,
                                session_id,
                                wait_duration_ms: wait_started.elapsed().as_millis() as i64,
                                log_path: &log_path,
                                diagnostic: &diagnostic,
                                progress,
                            },
                        )?;
                        outcomes.push(outcome);
                        break 'gates;
                    }
                    requeues += 1;
                    crate::phase_telemetry::add("gate_slot_wait_requeues", Duration::ZERO);
                    progress.report(&format!(
                        "gate {} found no free verification slot within {}s; \
                         handing its host resources on and queueing for them again",
                        gate.name,
                        SLOT_WAIT_WHILE_HOLDING_ADMISSION.as_secs()
                    ));
                    continue 'admission;
                }
                Err(error) => {
                    release_gate_resources(&mut resource_runtime);
                    return Err(error);
                }
            }
        };
        if let Some(reacquired) = reacquired {
            checkout_released = false;
            // The same commit, freshly materialized: the tree every earlier
            // step judged must be the tree that runs.
            let same_tree = reacquired
                .working_tree_hash_observation_for_fresh_checkout()
                .result
                .map(|observed| observed == tree);
            if !matches!(same_tree, Ok(true)) {
                release_gate_resources(&mut resource_runtime);
                let detail = match same_tree {
                    Err(error) => format!("its tree could not be hashed: {error}"),
                    _ => "its tree differs from the tree that was admitted".into(),
                };
                return Err(crate::BrokerError::Io {
                    path: reacquired.root().to_path_buf(),
                    source: std::io::Error::other(format!(
                        "re-acquired verification checkout refused: {detail}"
                    )),
                }
                .into());
            }
            // Confirm the lease is still this run's before it executes.
            if let Some(Err(error)) = resource_runtime.as_mut().map(GateResourceRuntime::renew) {
                release_gate_resources(&mut resource_runtime);
                drop(owner_locks);
                handed_off_checkout = Some(reacquired);
                outcomes.push(record_gate_preflight_resource_failure(
                    store,
                    GatePreflightResourceFailure {
                        gate,
                        tree: &tree,
                        session_id,
                        wait_duration_ms: wait_started.elapsed().as_millis() as i64,
                        log_path: &log_path,
                        diagnostic: &format!(
                            "host resource lease lapsed while waiting for a verification slot: {error}"
                        ),
                        progress,
                    },
                )?);
                break;
            }
            gate_checkout_root = std::fs::canonicalize(reacquired.root()).ok();
            crate::warn_unrecorded(
                "record the gate owner lock holder after a slot handoff",
                owner_locks.record_holder(&gate_owner_holder_record(
                    &worker_id,
                    crate::clock::epoch_ms(),
                    gate_checkout_root.as_deref(),
                )),
            );
            artifact_use = match begin_gate_artifact_use(
                store,
                main_root,
                &reacquired,
                session_id,
                runtime.deadline,
            ) {
                Ok(marker) => marker,
                Err(error) => {
                    release_gate_resources(&mut resource_runtime);
                    return Err(error);
                }
            };
            handed_off_checkout = Some(reacquired);
            progress.report(&format!(
                "gate {} re-acquired a verification slot",
                gate.name
            ));
        }
        let checkout = handed_off_checkout.as_ref().unwrap_or(original_checkout);
        let resource_provenance = resource_runtime
            .as_ref()
            .map(|runtime| GateResourceProvenance {
                lease_id: runtime.grant.lease.lease_id.clone(),
                generation: runtime.grant.lease.generation,
                expires_at: runtime.grant.lease.expires_at,
                allocations: runtime.grant.lease.allocations.clone(),
            });
        // The key the lease was taken under, so the cache directory and its
        // lease always name the same cache.
        let mut managed_cache_runtime = match prepare_managed_gate_cache(
            gate.managed_cache.as_ref(),
            &repository,
            checkout,
            progress,
            &gate.name,
            runtime.storage.clone(),
        ) {
            Ok(runtime) => runtime,
            Err(error) => {
                let message = format!("managed cache preparation failed: {error}");
                let message = match artifact_use.finish_not_started() {
                    Ok(()) => message,
                    Err(settlement_error) => format!(
                        "{message}; pre-dispatch artifact-use marker remains unknown: {settlement_error}"
                    ),
                };
                crate::warn_unrecorded(
                    "write the gate environment error log",
                    std::fs::write(&log_path, format!("aethyme {message}\n")),
                );
                progress.report(&format!("gate {} environment error: {message}", gate.name));
                if let Some(runtime) = resource_runtime.as_mut() {
                    crate::warn_unrecorded(
                        "release the gate's host resource lease",
                        runtime.release(),
                    );
                }
                drop(owner_locks);
                let log_path = preserve_failed_gate_log(&log_path, GateStatus::Error);
                let run_id = store.record_gate_result(&NewGateResult {
                    gate_name: gate.name.clone(),
                    tree_hash: tree.clone(),
                    definition_hash: gate.definition_hash.clone(),
                    status: GateStatus::Error,
                    failure_class: Some(GateFailureClass::Environment),
                    exit_code: None,
                    duration_ms: Some(0),
                    wait_duration_ms: Some(wait_started.elapsed().as_millis() as i64),
                    first_output_ms: None,
                    output_bytes: Some(0),
                    log_path: Some(log_path.to_string_lossy().into_owned()),
                    session_id,
                })?;
                outcomes.push(GateRunOutcome {
                    gate: gate.name.clone(),
                    run_id: Some(run_id),
                    tree_hash: tree.clone(),
                    definition_hash: gate.definition_hash.clone(),
                    cache_provenance: None,
                    resource_lease: resource_provenance,
                    managed_cache: None,
                    broker_database: None,
                    status: GateStatus::Error,
                    failure_class: Some(GateFailureClass::Environment),
                    cached: false,
                    exit_code: None,
                    duration_ms: Some(0),
                    wait_duration_ms: Some(wait_started.elapsed().as_millis() as i64),
                    first_output_ms: None,
                    output_bytes: Some(0),
                    log_path: Some(log_path.to_string_lossy().into_owned()),
                    environment: GateEnvironment::default(),
                    // The managed cache could not be prepared: the command
                    // never ran.
                    host_fault: true,
                    environment_text_test_failure: false,
                });
                break;
            }
        };
        let wait_duration_ms = wait_started.elapsed().as_millis() as i64;
        progress.report(&format!(
            "gate {} started (cost {}, tree {})",
            gate.name,
            gate.cost,
            short_tree_hash(&tree)
        ));
        // Sampled once, here, and handed to the headroom check so the free
        // space recorded is the free space the gate was admitted on. The
        // checkout stands in for its repository: a gate checkout lies under
        // the temporary directory exactly when its repository does, because
        // durable host state is withheld from throwaway repositories.
        let available =
            crate::disk_headroom::available_headroom_for(checkout.root(), checkout.root());
        let mut environment = GateEnvironment {
            load_avg_1m_start: load_average_1m(),
            load_avg_1m_end: None,
            cpu_count: logical_cpu_count(),
            free_disk_bytes_start: available
                .and_then(|headroom| i64::try_from(headroom.bytes).ok()),
            free_disk_bytes_end: None,
        };
        let mut timeout_seconds = crate::gate_admission::timeout_seconds_for_load(
            gate.timeout_seconds,
            gate.cost,
            gate.max_load_per_cpu,
            environment.load_avg_1m_start,
            environment.cpu_count,
        );
        if let Some(deadline) = runtime.deadline {
            let remaining = deadline.saturating_duration_since(Instant::now()).as_secs();
            if remaining == 0 {
                if let Some(resource) = resource_runtime.as_mut() {
                    crate::warn_unrecorded(
                        "release expired native gate resources",
                        resource.release(),
                    );
                }
                let diagnostic = match artifact_use.finish_not_started() {
                    Ok(()) => "native gate allowance exhausted before command dispatch".to_owned(),
                    Err(error) => format!(
                        "native gate allowance exhausted before command dispatch; artifact-use marker remains unknown: {error}"
                    ),
                };
                outcomes.push(record_gate_preflight_resource_failure(
                    store,
                    GatePreflightResourceFailure {
                        gate,
                        tree: &tree,
                        session_id,
                        wait_duration_ms: wait_started.elapsed().as_millis() as i64,
                        log_path: &log_path,
                        diagnostic: &diagnostic,
                        progress,
                    },
                )?);
                break;
            }
            timeout_seconds = Some(timeout_seconds.unwrap_or(remaining).min(remaining));
        }
        let started = Instant::now();
        let broker_database = std::cell::OnceCell::new();
        let command_process_group = std::sync::atomic::AtomicI32::new(0);
        let run_labels =
            crate::gate_debris::GateRunLabels::new(&gate.name, session_id, &repository);
        let command_span = crate::phase_telemetry::span("gate_command_execution");
        let status = run_gate_command(
            &gate.command,
            GateCommandContext {
                cwd: checkout.root(),
                comparison_base: runtime.comparison_base,
                available_bytes: available.map(|headroom| headroom.bytes),
                available_inodes: available.and_then(|headroom| headroom.inodes),
                environment: &environment,
                log_path: &log_path,
                run_dir: &run_dir,
                session_id,
                gate_name: &gate.name,
                content_gate_v1: gate.content_gate_v1,
                tree: &tree,
                worker_id: &worker_id,
                owner_paths: &selection.owner_paths,
                subprocess_path: subprocess_path.as_deref(),
                configured_timeout_seconds: gate.timeout_seconds,
                timeout_seconds,
                absolute_deadline: runtime.deadline,
                started,
                progress,
                resources: resource_runtime.as_ref(),
                managed_cache: managed_cache_runtime.as_ref(),
                broker_database: &broker_database,
                command_process_group: Some(&command_process_group),
                run_labels: &run_labels,
            },
            &mut artifact_use,
        );
        drop(command_span);
        let process_group = command_process_group.load(std::sync::atomic::Ordering::Acquire);
        let writers_quiescent = gate_process_group_absent(process_group);
        if let Some(cache) = managed_cache_runtime.as_mut() {
            let usage_after = writers_quiescent
                .then(|| directory_usage(&cache.directory).ok())
                .flatten();
            cache.provenance.bytes_after = usage_after.map(|usage| usage.bytes);
            cache.provenance.inodes_after = usage_after.map(|usage| usage.inodes);
            // What this build rebuilt of what a prune removed; a writer still
            // running leaves the record for the next gate.
            if writers_quiescent {
                count_units_rebuilt_after_prune(&cache.directory);
            }
        }
        let release_error = match resource_runtime.as_mut() {
            Some(runtime) => runtime.finish(writers_quiescent),
            None if !writers_quiescent => {
                Some("gate writer cleanup could not be confirmed".to_string())
            }
            None => None,
        };
        drop(owner_locks);
        let duration_ms = started.elapsed().as_millis() as i64;
        environment.load_avg_1m_end = load_average_1m();
        let status = match (status, release_error) {
            (Ok(mut outcome), release_error) => {
                outcome.resource_error = match (outcome.resource_error.take(), release_error) {
                    (Some(existing), Some(release)) => Some(format!("{existing}; {release}")),
                    (Some(existing), None) => Some(existing),
                    (None, release) => release,
                };
                Ok(outcome)
            }
            // A failed spawn or wait is normally an environment error, but a
            // simultaneous release failure is the more urgent invariant: the
            // host bundle may still be owned and must be reconciled as such.
            (Err(_), Some(release_error)) => Ok(GateCommandOutcome {
                exit_code: None,
                timed_out: false,
                resource_error: Some(release_error),
                capture_error: None,
                first_output_ms: None,
                output_bytes: 0,
            }),
            (Err(error), None) => Err(error),
        };
        let first_output_ms = status
            .as_ref()
            .ok()
            .and_then(|outcome| outcome.first_output_ms);
        let output_bytes = status
            .as_ref()
            .ok()
            .map(|outcome| i64::try_from(outcome.output_bytes).unwrap_or(i64::MAX));
        let timed_out = status.as_ref().is_ok_and(|outcome| outcome.timed_out);
        let mut host_fault = observed_host_fault(&status, &log_path);
        let has_capture_or_resource_error = status.as_ref().is_ok_and(|outcome| {
            outcome.capture_error.is_some() || outcome.resource_error.is_some()
        });
        // A deadline kill is the host's fault only the first time. A change
        // that hangs times out on every run of its tree, and deferring each one
        // would ask the agent to resubmit unchanged code forever.
        if !early_verification && host_fault && timed_out && !has_capture_or_resource_error {
            let earlier_timeouts = if gate.cache {
                store.gate_timeouts_for_execution_profile(
                    &gate.name,
                    &tree,
                    &gate.definition_hash,
                    profile.and_then(crate::gate_profile::ExecutionProfile::digest),
                )?
            } else {
                store.gate_timeouts_for_tree(&gate.name, &tree, &gate.definition_hash)?
            };
            if earlier_timeouts > 0 {
                host_fault = false;
                crate::warn_unrecorded(
                    "note a repeated timeout in the gate log",
                    append_gate_log(
                        &log_path,
                        "aethyme: this gate also timed out on an earlier run of the same tree; \
                         treating the timeout as a verdict on the change\n",
                    ),
                );
            }
        }
        let GateClassification {
            status: mut gate_status,
            mut failure_class,
            exit_code,
            environment_text_test_failure,
        } = classify_gate_run(&gate.command, &log_path, status);
        if progress.early_verification_cancelled() == Some(true)
            || (early_verification && timed_out)
        {
            gate_status = GateStatus::Cancelled;
            failure_class = None;
            host_fault = false;
        }
        // Admission checked the disk before the command started; a build can
        // still fill it while running, and what fails then is the host, not
        // the change. Read again, and only for a failure the broker has not
        // already attributed to the host (#288).
        if !matches!(gate_status, GateStatus::Pass | GateStatus::Cancelled) && !host_fault {
            let available_end =
                crate::disk_headroom::available_headroom_for(checkout.root(), checkout.root());
            environment.free_disk_bytes_end =
                available_end.and_then(|headroom| i64::try_from(headroom.bytes).ok());
            if let Some(note) = starved_after_start(available_end) {
                host_fault = true;
                gate_status = GateStatus::Error;
                failure_class = Some(GateFailureClass::ResourceContention);
                crate::warn_unrecorded(
                    "note post-start disk starvation in the gate log",
                    append_gate_log(&log_path, &note),
                );
            }
        }
        // Cancellation and host starvation above outrank the summary.
        let environment_text_test_failure =
            environment_text_test_failure && gate_status == GateStatus::Fail;
        // Classification reads the log in place, so the rename waits until
        // after it. A failing log then moves aside: the generic name is keyed
        // on (gate, tree, worker), so a re-run against an unchanged tree lands
        // on the identical path and would erase the failure it just
        // contradicted.
        let log_path = preserve_failed_gate_log(&log_path, gate_status);
        progress.report(&format!(
            "gate {} {} in {}s (tree {}){}",
            gate.name,
            gate_status.as_str(),
            started.elapsed().as_secs(),
            short_tree_hash(&tree),
            environment
                .load_avg_1m_end
                .map(|load| format!(" at load 1m {load:.1}{}", cpu_suffix(&environment)))
                .unwrap_or_default()
        ));
        // Only passing early runs enter the reusable cache. Record other
        // outcomes without a cache identity so they cannot shadow an ordinary
        // verdict or be mistaken for a foreground timeout on this profile.
        let reusable_profile = cache_provenance
            .as_ref()
            .filter(|_| !early_verification || gate_status == GateStatus::Pass);
        let cache_bypass_reason = test_failure_cache_bypass_reason(
            environment_text_test_failure,
            early_verification,
            gate.cache,
            gate_status,
            failure_class,
            &log_path,
        );
        if environment_text_test_failure {
            crate::phase_telemetry::add("gate_environment_text_test_failure", Duration::ZERO);
        }
        let run_id = store.record_gate_result_with_execution_profile_and_cache_bypass(
            &NewGateResult {
                gate_name: gate.name.clone(),
                tree_hash: tree.clone(),
                definition_hash: gate.definition_hash.clone(),
                status: gate_status,
                failure_class,
                exit_code,
                // Only a successful spawn sets the group. Setup and failed
                // spawn can take time and sample the host without running a
                // command. Keep a measured zero for a fast child or failed wait.
                duration_ms: (process_group != 0).then_some(duration_ms),
                wait_duration_ms: Some(wait_duration_ms),
                first_output_ms,
                output_bytes,
                log_path: Some(log_path.to_string_lossy().into_owned()),
                session_id,
            },
            &environment,
            reusable_profile,
            cache_bypass_reason,
        )?;
        drop(verdict_claim);
        let failed = gate_status != GateStatus::Pass;
        outcomes.push(GateRunOutcome {
            gate: gate.name.clone(),
            run_id: Some(run_id),
            tree_hash: tree.clone(),
            definition_hash: gate.definition_hash.clone(),
            cache_provenance: cache_provenance.clone(),
            resource_lease: resource_provenance,
            managed_cache: managed_cache_runtime.map(|runtime| runtime.provenance),
            broker_database: broker_database.into_inner(),
            status: gate_status,
            failure_class,
            cached: false,
            exit_code,
            duration_ms: Some(duration_ms),
            wait_duration_ms: Some(wait_duration_ms),
            first_output_ms,
            output_bytes,
            log_path: Some(log_path.to_string_lossy().into_owned()),
            environment,
            host_fault,
            environment_text_test_failure,
        });
        if failed {
            break;
        }
    }
    if !early_verification {
        if checkout_released {
            // A run that gave its slot back and did not get one again has no
            // checkout of its own left; the base it settles against is the
            // repository's, so read it from the main checkout.
            match GitRepo::discover(main_root) {
                Ok(repository) => {
                    crate::base_incidents::settle_after_gate_runs(store, &repository, &outcomes)
                }
                Err(error) => {
                    eprintln!(
                        "[base-failure] Cannot open the repository to settle incidents: {error}"
                    )
                }
            }
        } else {
            let checkout = handed_off_checkout.as_ref().unwrap_or(original_checkout);
            crate::base_incidents::settle_after_gate_runs(store, checkout, &outcomes);
        }
    }
    Ok(outcomes)
}
