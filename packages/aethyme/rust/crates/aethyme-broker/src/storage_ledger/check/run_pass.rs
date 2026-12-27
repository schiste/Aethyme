//! One storage ledger pass.

use super::*;

/// One worker pass: volumes, discovery, measurement, eviction, persistence.
pub fn run_pass(inputs: PassInputs<'_>, lock: Option<&mut WorkerLock>) -> io::Result<Ledger> {
    let started = Instant::now();
    let mut report = PassReport {
        started_at_ms: now_ms(),
        budget_error: inputs.budget_error.clone(),
        ..PassReport::default()
    };
    if report.budget_error.is_some() {
        // Default budgets in place of the owner's: an older binary on the
        // host, or a file with a key or value this binary rejects.
        crate::phase_telemetry::add("storage_budget_config_invalid", Duration::ZERO);
    }
    let mut lock = lock;
    let mut beat = || {
        if let Some(lock) = lock.as_deref_mut() {
            lock.beat();
        }
    };
    let mut ledger = Ledger::load(inputs.host_state);
    ledger.roots = inputs.roots.clone();
    for root in &ledger.roots {
        evict::sweep_aside(&root.path, &mut beat);
    }
    let mut phase = Instant::now();
    super::super::discover(&mut ledger);
    report.phases_ms.insert("discover".into(), elapsed(phase));
    phase = Instant::now();
    let dirty = super::super::take_dirty(inputs.host_state, &ledger.roots);
    let (measured, resumable) =
        super::super::measure_some(&mut ledger, inputs.measure_budget, &dirty, &mut beat);
    report.measured = measured;
    report.resumable = resumable;
    // Clock sanity for age expiry: a clock that went back, or passes that
    // stopped for over a week (the machine was off through a notice week),
    // remove nothing by age now, and every pending notice starts again.
    let pass_now = now_ms();
    let last_pass = ledger.updated_at_ms;
    let week = evict::duration_ms(super::super::ARCHIVE_NOTICE);
    ledger.age_frozen = last_pass > 0 && (pass_now < last_pass || pass_now - last_pass > week);
    if ledger.age_frozen {
        for notice in ledger.archive_notices.values_mut() {
            *notice = super::super::Notice::new(pass_now);
        }
        let reset = ledger.archive_notices.len() as u64;
        report.age_expiry_paused = Some(
            if pass_now < last_pass {
                "clock_went_back"
            } else {
                "gap_over_7_days"
            }
            .into(),
        );
        report.notices_reset = reset;
        ledger.archive_telemetry.paused += 1;
        ledger.archive_telemetry.notices_reset += reset;
        report.skipped.push(
            "age expiry paused this pass: the clock went back or no pass ran for over a week; \
             notices restart"
                .into(),
        );
    }
    report.phases_ms.insert("measure".into(), elapsed(phase));

    // Volumes and pressure.
    phase = Instant::now();
    let floor = inputs.budgets.free_floor_bytes;
    let mut aggressive = BTreeSet::new();
    let mut volumes: BTreeMap<u64, Volume> = BTreeMap::new();
    for root in &ledger.roots {
        let Some(device) = super::super::device_of(&root.path) else {
            continue;
        };
        let Some((free, total)) = (inputs.free)(&root.path) else {
            continue;
        };
        let breaches = ledger
            .volumes
            .iter()
            .find(|volume| volume.device == device)
            .map_or(0, |volume| volume.floor_breaches);
        let volume = volumes.entry(device).or_insert(Volume {
            device,
            free_bytes: free,
            total_bytes: total,
            measured_at_ms: now_ms(),
            floor_breaches: breaches,
        });
        if free < floor {
            aggressive.insert(root.kind);
        }
        volume.free_bytes = free;
    }
    for volume in volumes.values_mut() {
        if volume.free_bytes < floor {
            volume.floor_breaches += 1;
        }
    }
    for (kind, bytes) in ledger.root_bytes() {
        if bytes > inputs.budgets.root_total(kind) {
            aggressive.insert(kind);
        }
    }
    report.pressure = !aggressive.is_empty();
    report.phases_ms.insert("volumes".into(), elapsed(phase));

    // Records of repositories that are gone, before anything reads them.
    phase = Instant::now();
    super::super::gone_prune::prune_pass(
        inputs.host_state,
        (
            i64::try_from(now_ms()).unwrap_or(i64::MAX),
            Path::new("/Volumes"),
        ),
    );
    report
        .phases_ms
        .insert("ledger_prune".into(), elapsed(phase));

    // Superseded workspace build units out of over-budget gate caches,
    // before any whole entry is planned for eviction.
    phase = Instant::now();
    let leases = evict::leased_gate_caches(&inputs.registry);
    report.gate_cache_prune = super::super::gate_prune::prune_pass(
        &mut ledger,
        &super::super::gate_prune::PruneInputs {
            budgets: &inputs.budgets,
            aggressive: &aggressive,
            registry: &inputs.registry,
            leases: leases.as_ref(),
            pace: inputs.pace,
            deadline: Instant::now() + super::super::gate_prune::GATE_PRUNE_BUDGET,
        },
        lock.as_deref_mut(),
    );
    report.phases_ms.insert("gate_prune".into(), elapsed(phase));

    // Eviction.
    phase = Instant::now();
    let now = now_ms();
    let candidates = evict::plan(&ledger, &inputs.budgets, now, &aggressive);
    // What earlier passes proved not landed, so an unchanged archive costs
    // no Git read; saved again after eviction.
    let landing_before = {
        let mut prover = super::super::landing::shared();
        prover.load(inputs.host_state);
        // Each pass reads every default tip afresh, then reuses it.
        prover.expire_tips();
        prover.stats().clone()
    };
    let mut class_bytes = ledger.class_bytes();
    let mut gate_bytes = evict::gate_cache_by_repository(&ledger);
    let mut root_bytes = ledger.root_bytes();
    // Age expiry is capped per pass; the rest stay noticed.
    let (mut aged, mut aged_bytes) = (0usize, 0u64);
    // Entries and bytes removed per class this pass, and why it stopped.
    let mut evicted_by_class: BTreeMap<&'static str, (u64, u64)> = BTreeMap::new();
    let mut eviction_stop = "done";
    // Kinds of root under pressure only because a volume was below its free
    // floor: once a removal brings that volume back above it, pressure no
    // longer justifies removals there (finding (c) of #2041).
    let mut floor_pressed: BTreeSet<RootKind> = aggressive
        .iter()
        .copied()
        .filter(|kind| {
            ledger.root_bytes().get(kind).copied().unwrap_or(0) <= inputs.budgets.root_total(*kind)
        })
        .collect();
    for candidate in candidates {
        let age_expiry =
            candidate.class == Class::RecoveryArchives && candidate.reason == Reason::Expired;
        if age_expiry
            && (aged >= super::super::AGE_EXPIRY_PER_PASS
                || aged_bytes.saturating_add(candidate.bytes)
                    > super::super::AGE_EXPIRY_BYTES_PER_PASS)
        {
            report.skipped.push(format!(
                "{}: over this pass's age-expiry cap",
                candidate.label()
            ));
            continue;
        }
        let still_needed = match candidate.reason {
            Reason::Expired => true,
            Reason::OverBudget => {
                // Archives answer pressure through the archive floor below.
                (aggressive.contains(&candidate.root_kind)
                    && candidate.class != Class::RecoveryArchives)
                    || root_bytes.get(&candidate.root_kind).copied().unwrap_or(0)
                        > inputs.budgets.root_total(candidate.root_kind)
                    || match candidate.class {
                        Class::GateCache => {
                            let repository = candidate.relative.split('/').nth(1).unwrap_or("");
                            gate_bytes.get(repository).copied().unwrap_or(0)
                                > inputs.budgets.gate_budget(repository)
                        }
                        class => inputs.budgets.class_bytes(class).is_some_and(|budget| {
                            class_bytes.get(&class).copied().unwrap_or(0) > budget
                        }),
                    }
            }
        };
        if !still_needed {
            continue;
        }
        // A real re-read of the lock token before each removal.
        if lock
            .as_deref()
            .is_some_and(|lock| lock.lost() || !lock.held())
        {
            report
                .skipped
                .push("the storage worker lock was taken over".into());
            eviction_stop = "lock_lost";
            break;
        }
        if let Some(why) = evict::refuse(&candidate, leases.as_ref(), now) {
            if candidate.class == Class::RecoveryArchives && why.starts_with(evict::UNPROVEN_PREFIX)
            {
                report.unproven_archives.push(candidate.relative.clone());
            }
            if candidate.class == Class::RecoveryArchives && why.starts_with("unlanded") {
                report.unlanded_archives.push(candidate.relative.clone());
                if why.starts_with("unlanded at its retention age") {
                    report
                        .unlanded_archives_at_age
                        .push(candidate.relative.clone());
                }
            }
            report.skipped.push(format!("{}: {why}", candidate.label()));
            continue;
        }
        // An archive's keep marker, read last, after the landing proof and
        // just before the rename.
        if candidate.class == Class::RecoveryArchives && kept_at_removal(&candidate.path()) {
            report
                .skipped
                .push(format!("{}: kept by the owner's marker", candidate.label()));
            continue;
        }
        let mut beat = || {
            if let Some(lock) = lock.as_deref_mut() {
                lock.beat();
            }
        };
        match evict::remove_protected(&candidate, &inputs.registry, &mut beat, None) {
            Ok(_) => {
                report.evicted.push(candidate.label());
                report.bytes_reclaimed += candidate.bytes;
                let telemetry = ledger.telemetry.entry(candidate.class).or_default();
                telemetry.evictions += 1;
                telemetry.bytes_reclaimed += candidate.bytes;
                let removed = evicted_by_class
                    .entry(candidate.class.as_str())
                    .or_default();
                removed.0 += 1;
                removed.1 = removed.1.saturating_add(candidate.bytes);
                if candidate.class == Class::ToolCaches
                    && is_node_compile_cache_day(&candidate.relative, now)
                {
                    crate::phase_telemetry::add(
                        "storage_node_compile_cache_day_evicted",
                        Duration::ZERO,
                    );
                }
                if age_expiry {
                    aged += 1;
                    aged_bytes += candidate.bytes;
                    ledger.archive_telemetry.expired += 1;
                    ledger.archive_telemetry.expired_bytes += candidate.bytes;
                }
                for bytes in [
                    class_bytes.entry(candidate.class).or_insert(0),
                    root_bytes.entry(candidate.root_kind).or_insert(0),
                ] {
                    *bytes = bytes.saturating_sub(candidate.bytes);
                }
                if candidate.class == Class::GateCache {
                    let repository = candidate.relative.split('/').nth(1).unwrap_or("");
                    if let Some(bytes) = gate_bytes.get_mut(repository) {
                        *bytes = bytes.saturating_sub(candidate.bytes);
                    }
                }
                forget(&mut ledger, &candidate);
                if candidate.reason == Reason::OverBudget
                    && floor_pressed.contains(&candidate.root_kind)
                    && (inputs.free)(&candidate.root)
                        .is_some_and(|(free, _)| free >= inputs.budgets.free_floor_bytes)
                {
                    floor_pressed.remove(&candidate.root_kind);
                    aggressive.remove(&candidate.root_kind);
                    crate::phase_telemetry::add(
                        "storage_eviction_pressure_relieved",
                        Duration::ZERO,
                    );
                }
            }
            Err(error) => report
                .skipped
                .push(format!("{}: {error}", candidate.label())),
        }
        // Paced, except under pressure (recovery archives always).
        if (!report.pressure || candidate.class == Class::RecoveryArchives)
            && !inputs.pace.is_zero()
        {
            std::thread::sleep(inputs.pace);
        }
    }
    report.phases_ms.insert("evict".into(), elapsed(phase));
    crate::phase_telemetry::attach(
        "storage_eviction",
        serde_json::json!({
            "by_class": evicted_by_class
                .iter()
                .map(|(class, (entries, bytes))| {
                    ((*class).to_string(), serde_json::json!({"entries": entries, "bytes": bytes}))
                })
                .collect::<serde_json::Map<String, serde_json::Value>>(),
            "stop": eviction_stop,
        }),
    );
    // The artifact max age outside the ledger's classes: Cargo targets in
    // session scratch directories and main checkouts, leftover worktree
    // roots.
    phase = Instant::now();
    report.artifact_age = super::super::artifact_age::run(
        &ledger.roots,
        &inputs.budgets,
        Instant::now() + super::super::artifact_age::ARTIFACT_AGE_BUDGET,
        inputs.pace,
        lock.as_deref_mut(),
    );
    report
        .phases_ms
        .insert("artifact_age".into(), elapsed(phase));
    // The recovery archive floor, after the cheaper classes had their turn.
    phase = Instant::now();
    let archive_floor = archive_floor_pass(
        &mut ledger,
        &inputs.budgets,
        &mut *inputs.free,
        &inputs.registry,
        inputs.pace,
        Instant::now() + ARCHIVE_FLOOR_BUDGET,
        lock.as_deref_mut(),
        leases.as_ref(),
        &mut report,
    );
    report.archive_floor = archive_floor;
    report
        .phases_ms
        .insert("archive_floor".into(), elapsed(phase));
    {
        let prover = super::super::landing::shared();
        report.landing = landing_delta(&landing_before, prover.stats());
        crate::warn_unrecorded(
            "save the storage landing cache",
            prover.save(inputs.host_state),
        );
    }
    // Placement (`storage.toml` `[placement]`): archives moved from host
    // state to an adopted storage root, superseded host gate caches evicted.
    phase = Instant::now();
    let mut alive = || match lock.as_deref_mut() {
        Some(lock) => lock.beat(),
        None => true,
    };
    report.placement = super::super::placement::run(
        inputs.host_state,
        &mut ledger,
        &inputs.registry,
        inputs.pace,
        &mut alive,
    );
    report.phases_ms.insert("placement".into(), elapsed(phase));
    // Again at the end: a pass runs for minutes, and what a gate staged
    // after its start would otherwise wait for the next pass.
    let phase = Instant::now();
    let mut beat_end = || {
        if let Some(lock) = lock.as_deref_mut() {
            lock.beat();
        }
    };
    for root in &ledger.roots {
        evict::sweep_aside(&root.path, &mut beat_end);
    }
    report.phases_ms.insert("sweep_end".into(), elapsed(phase));
    report.phases_ms.insert("total".into(), elapsed(started));

    ledger.volumes = volumes.into_values().collect();
    super::super::update_over_budget_clock(&mut ledger, &inputs.budgets, now_ms());
    ledger.updated_at_ms = now_ms();
    ledger.last_pass = Some(report.clone());
    ledger.save(inputs.host_state)?;

    // Archives expiring within the notice week, and what owners kept.
    let (budgets, notice_end) = (
        &inputs.budgets,
        now_ms().saturating_add(evict::duration_ms(super::super::ARCHIVE_NOTICE)),
    );
    let mut expiring: Vec<ExpiringArchive> = Vec::new();
    let mut telemetry = super::super::ArchiveTelemetry {
        expired: ledger.archive_telemetry.expired,
        expired_bytes: ledger.archive_telemetry.expired_bytes,
        paused: ledger.archive_telemetry.paused,
        notices_reset: ledger.archive_telemetry.notices_reset,
        ..super::super::ArchiveTelemetry::default()
    };
    let published_at = now_ms();
    let mut notices = std::mem::take(&mut ledger.archive_notices);
    let mut announced = BTreeMap::new();
    for item in ledger
        .items
        .iter()
        .filter(|item| item.class == Class::RecoveryArchives)
    {
        for child in &item.children {
            if child.kept {
                telemetry.kept += 1;
                telemetry.kept_bytes += child.bytes;
                continue;
            }
            if let Some(expires) = super::super::archive_expiry(child, budgets)
                && expires <= notice_end
            {
                // Published now: the notice starts, or counts one more pass.
                let mut notice = notices
                    .remove(&child.name)
                    .unwrap_or_else(|| super::super::Notice::new(published_at));
                notice.publish(published_at);
                telemetry.noticed += 1;
                telemetry.noticed_bytes += child.bytes;
                expiring.push(ExpiringArchive {
                    id: child.name.clone(),
                    pool: child.name.split('/').next().unwrap_or_default().to_string(),
                    session_id: child.session_id,
                    bytes: child.bytes,
                    expires_ms: expires,
                    noticed_at_ms: notice.noticed_at_ms,
                });
                announced.insert(child.name.clone(), notice);
            }
        }
    }
    // A notice for an archive no longer announced (removed, kept) lapses.
    ledger.archive_notices = announced;
    expiring.sort_by_key(|archive| archive.expires_ms);
    ledger.archive_telemetry = telemetry;
    ledger.save(inputs.host_state)?;
    let previous = Summary::load(inputs.host_state);
    let unclassified: Vec<&super::super::Item> = ledger
        .items
        .iter()
        .filter(|item| item.class == Class::Unclassified)
        .collect();
    let summary = Summary {
        updated_at_ms: ledger.updated_at_ms,
        roots: ledger.roots.clone(),
        over_budget: ledger.over_budget(&inputs.budgets),
        unclassified_bytes: unclassified
            .iter()
            .filter(|item| item.measured)
            .map(|item| item.bytes)
            .sum(),
        unclassified_entries: unclassified.len() as u64,
        floor_bytes: floor,
        hard_minimum_bytes: inputs.budgets.hard_minimum_bytes,
        // What a command short of space may remove at once: regenerable
        // data only (never an archive), still re-checked before removal.
        reclaimable: evict::plan(
            &ledger,
            &inputs.budgets,
            now_ms(),
            &[
                RootKind::HostState,
                RootKind::HostCache,
                RootKind::WorktreeRoot,
                RootKind::Storage,
            ]
            .into_iter()
            .collect(),
        )
        .into_iter()
        .filter(|candidate| candidate.class != Class::RecoveryArchives)
        .map(|candidate| Reclaimable {
            class: candidate.class,
            root_kind: candidate.root_kind,
            root: candidate.root,
            relative: candidate.relative,
            bytes: candidate.bytes,
            newest_ms: candidate.newest_ms,
        })
        .collect(),
        unlanded_archives: report.unlanded_archives.clone(),
        unlanded_archives_at_age: report.unlanded_archives_at_age.clone(),
        last_kick_ms: previous.last_kick_ms,
        worker_spawns_skipped: previous.worker_spawns_skipped,
        archives_expiring: expiring.iter().take(20).cloned().collect(),
        archives_expiring_total: expiring.len() as u64,
    };
    summary.save(inputs.host_state)?;
    Ok(ledger)
}
