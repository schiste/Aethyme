//! One pass, from discovery to removal and its record.

use super::*;

/// Run one pass.
pub fn pass(inputs: PassInputs<'_>, seams: &mut Seams<'_>) -> Result<PassReport, PassError> {
    let recorder = crate::phase_telemetry::Recorder::default();
    let _installed = crate::phase_telemetry::install(recorder.clone());
    let _span = crate::phase_telemetry::span("host_janitor_pass");
    pass_recorded(&inputs, seams, &recorder)
}

fn pass_recorded(
    inputs: &PassInputs<'_>,
    seams: &mut Seams<'_>,
    recorder: &crate::phase_telemetry::Recorder,
) -> Result<PassReport, PassError> {
    let policy = inputs.policy;
    let roots = inputs.roots;
    let apply = inputs.mode == Mode::Apply;
    let started = Instant::now();
    let deadline = started + policy.pass_budget;
    let free_before = (seams.free)(&roots.volume);
    let tier = policy.tier(free_before);
    let mut receipt = receipt::read(inputs.host_state);
    let decision = if inputs.scheduled {
        let _span = crate::phase_telemetry::span("host_janitor_tick");
        policy::decide_tick(policy, tier, receipt.last_routine_unix_ms, seams.now_ms)
    } else {
        TickDecision::Routine
    };
    let mut report = PassReport {
        schema: receipt::PASS_SCHEMA.into(),
        started_at_unix_ms: seams.now_ms,
        dry_run: !apply,
        trigger: match (inputs.mode, inputs.scheduled) {
            (Mode::Plan, _) => "plan",
            (_, true) => "scheduled",
            (_, false) => "manual",
        }
        .into(),
        decision: Some(decision),
        tier: Some(tier),
        free_before_bytes: free_before,
        ..PassReport::default()
    };
    let tick = TickRecord {
        at_unix_ms: seams.now_ms,
        decision,
        tier,
        free_bytes: free_before,
    };
    let recorded = if policy.repositories {
        repositories::recorded(inputs.host_state)
    } else {
        Vec::new()
    };
    let due = repositories::due(
        recorded,
        &repositories::served_by_own_service(
            &inputs.host_state.join("gc-sweep-services"),
            seams.now_ms,
        ),
        &receipt.repositories_served_unix_ms,
        tier,
        seams.now_ms,
    );
    // An idle tick with a repository due runs that turn and nothing else.
    let rules_due = decision != TickDecision::Idle;
    if !rules_due && due.is_empty() {
        crate::phase_telemetry::add("host_janitor_tick_idle", Duration::ZERO);
        report.free_after_bytes = free_before;
        report.finished_at_unix_ms = crate::storage_ledger::now_ms().max(seams.now_ms);
        report.phase_timings_ms = recorder.totals().0;
        if apply {
            receipt.last_tick = Some(tick);
            receipt::write(inputs.host_state, &mut receipt).map_err(|error| {
                PassError::Failed(format!("write the janitor receipt: {error}"))
            })?;
        }
        return Ok(report);
    }

    // A routine, expensive scheduled pass competes with the worker.
    // Emergency disk recovery and explicit operator commands remain independent.
    let _host_turn = if inputs.scheduled && apply && tier == Tier::Routine {
        crate::gc::coordination::heavy(inputs.host_state)
            .map_err(|why| PassError::Busy(why.into()))?
    } else {
        None
    };
    let mut lock = if apply {
        let directory = receipt::directory(inputs.host_state);
        std::fs::create_dir_all(&directory).map_err(|error| {
            PassError::Failed(format!("create {}: {error}", directory.display()))
        })?;
        Some(
            crate::storage_ledger::check::WorkerLock::acquire_at(
                &directory.join(receipt::LOCK_FILE),
                "host janitor",
            )
            .map_err(PassError::Busy)?,
        )
    } else {
        None
    };
    if apply {
        crate::storage_ledger::check::lower_priority();
    }
    let lost = std::cell::Cell::new(false);
    let mut beat = || {
        if let Some(lock) = lock.as_mut()
            && !lock.beat()
        {
            lost.set(true);
        }
    };
    if apply && rules_due {
        let cargo = roots.cargo();
        let mut parents = vec![
            roots.derived_data(),
            roots.home.join(".rustup/toolchains"),
            roots.home.join(".volta/tools/image/node"),
        ];
        // Interrupted scratchpad evictions are swept only from a trusted `s/`.
        if roots.scratch_root_distrust().is_none() {
            parents.push(roots.agent_temp.join("s"));
        }
        parents.extend(rules::second_level(&cargo.join("registry/src")));
        parents.extend(rules::second_level(&cargo.join("git/checkouts")));
        for parent in parents {
            rules::sweep_aside(&parent, &mut beat, deadline);
        }
    }

    // The rules and tools may spend half the pass while a repository waits;
    // under pressure they could otherwise use all of it on every tick.
    let rules_deadline = if due.is_empty() {
        deadline
    } else {
        started + policy.pass_budget / 2
    };
    let (discovery, cwds) = if rules_due {
        discover(inputs, tier, seams, rules_deadline)
    } else {
        (Discovery::default(), Cwds::Known(Vec::new()))
    };
    report.budget_exhausted |= discovery.deadline_hit;
    report.candidates_total = discovery.candidates.len() as u64;
    for skip in &discovery.skipped {
        receipt::rule(&mut report, skip.rule).kept += 1;
    }
    report.skipped_total = discovery.skipped.len() as u64;
    report.skipped = discovery.skipped;
    for candidate in &discovery.candidates {
        let totals = receipt::rule(&mut report, candidate.rule);
        totals.candidates += 1;
        totals.candidate_bytes = totals.candidate_bytes.saturating_add(candidate.bytes);
    }
    report.candidates = discovery.candidates.iter().map(Candidate::view).collect();

    if apply {
        for candidate in &discovery.candidates {
            if lost.get() {
                report
                    .errors
                    .push("the janitor lock was taken over; pass stopped".into());
                break;
            }
            if Instant::now() >= rules_deadline {
                report.budget_exhausted = true;
                break;
            }
            if matches!(candidate.rule, RuleId::RustToolchain | RuleId::NodeImage) {
                let until = deadline.min(Instant::now() + Duration::from_secs(120));
                let evidence = (seams.toolchain_evidence)(until);
                let mut kept = toolchains::needed(
                    candidate.rule,
                    &candidate.path,
                    candidate.cutoff_ms,
                    &evidence,
                );
                // rustup compares this hash when the version is installed
                // again, so it must not outlive the files. Going first is
                // safe: without it rustup only downloads again.
                if kept.is_none()
                    && candidate.rule == RuleId::RustToolchain
                    && let Some(name) = candidate.path.file_name()
                    && let Err(error) =
                        std::fs::remove_file(roots.home.join(".rustup/update-hashes").join(name))
                    && error.kind() != std::io::ErrorKind::NotFound
                {
                    kept = Some(format!("update_hash_kept: {error}"));
                }
                if let Some(reason) = kept {
                    receipt::rule(&mut report, candidate.rule).refused_at_removal += 1;
                    report
                        .errors
                        .push(format!("kept {}: {reason}", candidate.path.display()));
                    continue;
                }
            }
            let removed = rules::remove(
                candidate,
                &|candidate| {
                    recheck(
                        candidate,
                        roots.owner_uid,
                        &cwds,
                        &seams.live_scratch,
                        seams.now_ms,
                        rules_deadline,
                    )
                },
                &mut beat,
                rules_deadline,
            );
            let totals = receipt::rule(&mut report, candidate.rule);
            match removed {
                Ok(removed) => {
                    totals.removed += u64::from(removed.files > 0 || removed.bytes > 0);
                    totals.bytes_reclaimed = totals.bytes_reclaimed.saturating_add(removed.bytes);
                    totals.refused_at_removal += removed.refused;
                    report.bytes_reclaimed = report.bytes_reclaimed.saturating_add(removed.bytes);
                    report.budget_exhausted |= removed.interrupted;
                }
                Err(error) => report.errors.push(error),
            }
        }
    }

    if policy.tool_gc {
        let steps = toolgc::steps_for(tier, decision == TickDecision::Routine);
        let path = seams.tool_path.clone();
        let volume = roots.volume.clone();
        let free = &mut *seams.free;
        report.tools = toolgc::run_steps(
            &steps,
            &path,
            !apply,
            rules_deadline,
            &mut || free(&volume),
            &mut *seams.tool,
        );
    }

    report.repositories = {
        let memory_critical = &mut *seams.memory_critical;
        repositories::serve(
            &due,
            !apply,
            deadline,
            &mut || {
                beat();
                lost.get() || memory_critical()
            },
            &mut *seams.repository,
        )
    };

    let free_after = if apply {
        (seams.free)(&roots.volume)
    } else {
        free_before
    };
    report.free_after_bytes = free_after;
    let still_critical = free_after.is_some_and(|free| free < policy.tier2_below_bytes);
    if tier == Tier::Critical && still_critical {
        let top = top_consumers(
            roots,
            deadline.min(Instant::now() + Duration::from_secs(60)),
        );
        let due = receipt.last_notified_unix_ms.is_none_or(|last| {
            seams.now_ms < last || seams.now_ms - last >= policy.notify_interval_ms
        });
        if apply && policy.notify && due {
            let named: Vec<(String, u64)> = top
                .iter()
                .map(|consumer| {
                    let name = consumer
                        .path
                        .file_name()
                        .map_or_else(String::new, |name| name.to_string_lossy().into_owned());
                    (name, consumer.bytes)
                })
                .collect();
            report.notified = (seams.notify)(&toolgc::notification_text(free_after, &named));
            if report.notified {
                receipt.last_notified_unix_ms = Some(seams.now_ms);
            }
        }
        report.top_consumers = Some(top);
    }
    if report.budget_exhausted {
        crate::phase_telemetry::add("host_janitor_budget_exhausted", Duration::ZERO);
    }
    report.finished_at_unix_ms = crate::storage_ledger::now_ms().max(seams.now_ms);
    crate::phase_telemetry::attach(
        "host_janitor_pass",
        json!({
            "tier": tier.number(),
            "decision": decision,
            "candidates": report.candidates_total,
            "kept": report.skipped_total,
            "bytes_reclaimed": report.bytes_reclaimed,
            "budget_exhausted": report.budget_exhausted,
            "repositories_due": due.len(),
            "repositories_served": report.repositories.len(),
        }),
    );
    report.phase_timings_ms = recorder.totals().0;
    if apply {
        receipt.last_tick = inputs.scheduled.then_some(tick).or(receipt.last_tick);
        if decision == TickDecision::Routine {
            // Even a pass the budget cut short counts: retrying the whole
            // routine every tick is the cost this cadence exists to avoid.
            receipt.last_routine_unix_ms = Some(seams.now_ms);
        }
        let served = &mut receipt.repositories_served_unix_ms;
        // Not `recorded`: a repository on an unmounted volume keeps its place.
        let known = repositories::ever_recorded(inputs.host_state);
        served.retain(|path, _| known.contains(path));
        for turn in &report.repositories {
            // A failed turn counts too, so one broken repository cannot keep
            // the others waiting; its outcome is in the receipt.
            // A refused drain is asked again on the next tick instead.
            if turn.counts() {
                served.insert(turn.repository.clone(), seams.now_ms);
            }
        }
        receipt.last_pass = Some(report.clone());
        receipt.last_error = None;
        receipt::write(inputs.host_state, &mut receipt)
            .map_err(|error| PassError::Failed(format!("write the janitor receipt: {error}")))?;
    }
    drop(lock);
    Ok(report)
}

/// Record a pass that could not start (an invalid configuration, a refused
/// service tick) so `status` shows it.
pub(super) fn record_error(host_state: &Path, error: &str) {
    let mut receipt: Receipt = receipt::read(host_state);
    receipt.last_error = Some(error.to_string());
    crate::warn_unrecorded(
        "record the host janitor error",
        receipt::write(host_state, &mut receipt),
    );
}
