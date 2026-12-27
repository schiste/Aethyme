//! One archiving pass from discovery to removal.

use super::*;

/// One pass. Does nothing at all, not even list a directory, unless
/// archiving is enabled.
pub(crate) fn run_pass<P: OpenFileProbe>(
    environment: &Environment,
    config: &TranscriptsConfig,
    options: Options,
    probes: &mut Probes<'_, P>,
    hooks: &mut dyn Hooks,
    now_ms: i64,
) -> Result<RunReport, String> {
    let mut report = RunReport::new(config, options.apply);
    if !config.archive {
        return Ok(report);
    }
    let started = Instant::now();
    let fallbacks_before = safe_fs::full_sync_fallbacks();
    let phase = Instant::now();
    let _lock = if options.apply {
        match LaneLock::try_acquire(&environment.host_dir) {
            Ok(Some(lock)) => {
                report.lock = "acquired";
                Some(lock)
            }
            Ok(None) => {
                report.lock = "busy";
                return Ok(report);
            }
            Err(error) => {
                return Err(format!("cannot take the transcript archive lock: {error}"));
            }
        }
    } else {
        None
    };
    let index = Index::open(&environment.host_dir)?;
    let layout = environment.layout(config);
    report.phase("transcripts_index_open", phase.elapsed());

    let phase = Instant::now();
    let scan = providers::scan(&layout, &config.providers);
    report.phase("transcripts_scan", phase.elapsed());
    report.examined = scan.transcripts.len() as u64;
    report.unreadable_entries = scan.unreadable;
    report.scan_truncated = scan.truncated;
    report.scan_entries_listed = scan.entries_listed;
    report.scan_entries_stated = scan.entries_stated;
    let phase = Instant::now();
    let roots = Roots::open(environment, &layout, &mut report.warnings);
    if options.apply {
        // Only one run holds the lock, so every temporary file is a dead
        // run's: none is being written.
        report.leftover_temps_removed =
            archive::remove_leftover_temps(&scan.leftover_temps, &roots.all());
        match reconcile_index(&index) {
            Ok(dropped) => report.reconciled_missing = dropped,
            Err(error) => report.warnings.push(error),
        }
    }
    report.phase("transcripts_reconcile", phase.elapsed());

    // Cheapest signal first. A recently modified transcript needs nothing
    // more; one that known links already keep needs no tail read and no link
    // discovery; one whose last record is recent needs no link discovery.
    let phase = Instant::now();
    let mut known_sessions = BrokerDbs::remembering();
    let mut unblocked = Vec::new();
    for transcript in scan.transcripts {
        let days = config.days_for(transcript.provider);
        if let Err(reason) = eligibility::judge_age(now_ms, transcript.modified_ms, days) {
            report.skip(&transcript, reason, "");
        } else if let Some(reason) =
            kept_by_known_links(&index, &mut known_sessions, &transcript, now_ms, days)
        {
            report.kept_by_known_links += 1;
            report.skip(&transcript, reason, "");
        } else {
            unblocked.push(transcript);
        }
    }
    report.phase("transcripts_known_links", phase.elapsed());
    let phase = Instant::now();
    let mut aged = Vec::new();
    for transcript in unblocked {
        let days = config.days_for(transcript.provider);
        let record_ms = providers::last_record_ms(&transcript.path);
        report.record_tails_read += 1;
        match eligibility::judge_record(now_ms, record_ms, days) {
            Ok(()) => aged.push((transcript, record_ms)),
            Err(reason) => report.skip(&transcript, reason, ""),
        }
    }
    report.phase("transcripts_inactivity", phase.elapsed());

    // Links cannot release a transcript that a process keeps either. What
    // passes is checked again below, against a new process list.
    let phase = Instant::now();
    let mut early_processes = None;
    aged.retain(|(transcript, _)| {
        let kept = eligibility::judge_open(open_state(&layout, probes, transcript))
            .and_then(|()| agent_check(probes, &mut early_processes, transcript));
        if let Err(reason) = kept {
            report.kept_by_processes += 1;
            report.skip(transcript, reason, "");
        }
        kept.is_ok()
    });
    report.phase("transcripts_process_check", phase.elapsed());

    // With nothing left to judge, only the links that would be lost are
    // recorded: the files live holders have open now. Holder commands wait
    // behind their cursor.
    let full = !options.apply || !aged.is_empty() || full_discovery_due(&index, now_ms);
    report.link_discovery = if full { "full" } else { "live_holders_only" };
    let phase = Instant::now();
    let step = Instant::now();
    let cwds: BTreeSet<PathBuf> = aged
        .iter()
        .filter_map(|(transcript, _)| providers::transcript_cwd(&transcript.path))
        .collect();
    report.phase("transcripts_linkage_cwds", step.elapsed());
    let step = Instant::now();
    let known = linkage::known_broker_dbs(
        &config.repositories,
        &index,
        &cwds,
        full && environment.use_registry,
    );
    report.phase("transcripts_linkage_databases", step.elapsed());
    report.phase("transcripts_linkage_registry", known.registry_time);
    report.warnings.extend(known.warnings);
    report.linkage_issues.index_unreadable = known.index_unreadable;
    report.linkage_issues.registry_incomplete = known.registry_incomplete;
    report.broker_databases = known.databases.len() as u64;
    let step = Instant::now();
    let mut unreadable_databases = 0;
    for db in known.databases.iter().filter(|_| full) {
        match linkage::backfill(&index, db, now_ms) {
            Ok(added) => report.links_added += added,
            Err(_) => unreadable_databases += 1,
        }
    }
    report.phase("transcripts_linkage_backfill", step.elapsed());
    report.linkage_issues.unreadable_databases = unreadable_databases;
    if unreadable_databases > 0 {
        // Counted, never named: logs carry no path outside the provider roots.
        report.warnings.push(format!(
            "{unreadable_databases} broker database(s) could not be read; unlinked transcripts are skipped this pass"
        ));
    }
    let step = Instant::now();
    match linkage::link_live_holders(
        &index,
        &known.databases,
        &layout,
        &config.providers,
        probes.open_files,
        now_ms,
    ) {
        Ok(live) => {
            report.links_added += live.added;
            if live.incomplete {
                report.linkage_issues.live_holders_incomplete = true;
                report.warnings.push(
                    "live session holders could not all be listed; unlinked transcripts are skipped this pass"
                        .into(),
                );
            }
        }
        Err(error) => {
            report.linkage_issues.live_holders_incomplete = true;
            report.warnings.push(error);
        }
    }
    report.phase("transcripts_linkage_live_holders", step.elapsed());
    let degraded = report.linkage_issues.any();
    report.linkage_degraded = degraded;
    report.phase("transcripts_linkage", phase.elapsed());

    let phase = Instant::now();
    // What may be archived is judged on what the databases say now.
    let mut databases = BrokerDbs::default();
    let mut claude_processes: Option<Result<Vec<ClaudeProcess>, String>> = None;
    let mut eligible = Vec::new();
    for (transcript, record_ms) in aged {
        let linkage =
            match index.links_for(transcript.agent_session_id.as_deref(), &transcript.path) {
                Ok(links) => databases.linkage(&links),
                Err(_) => Linkage::Unreadable,
            };
        // An unlinked transcript is only trusted when every source of links
        // was read: otherwise it may belong to a session we could not see.
        let linkage = if degraded && linkage == Linkage::Unlinked {
            Linkage::Unreadable
        } else {
            linkage
        };
        let facts = Facts {
            now_ms,
            modified_ms: transcript.modified_ms,
            record_ms,
            inactive_days: config.days_for(transcript.provider),
            linkage: &linkage,
        };
        let open = open_state(&layout, probes, &transcript);
        let verdict = eligibility::judge(&facts, open)
            .and_then(|()| agent_check(probes, &mut claude_processes, &transcript));
        if let Err(reason) = verdict {
            report.skip(&transcript, reason, "");
            continue;
        }
        eligible.push(transcript);
    }
    // Largest first, so space comes back early.
    eligible.sort_by(|a, b| b.bytes.cmp(&a.bytes).then_with(|| a.path.cmp(&b.path)));
    report.eligible_bytes = eligible.iter().map(|transcript| transcript.bytes).sum();
    report.eligible = eligible.iter().map(TranscriptView::of).collect();
    report.phase("transcripts_judge", phase.elapsed());

    if options.apply {
        let pass = Pass {
            environment,
            config,
            options,
            index: &index,
            layout: &layout,
            roots: &roots,
            now_ms,
        };
        pass.archive_eligible(eligible, probes, hooks, &mut report);
        report.full_sync_fallbacks = safe_fs::full_sync_fallbacks() - fallbacks_before;
        if let Err(error) = index.add_counters(&report.counters()) {
            report.warnings.push(error);
        }
    }
    report.open_listings = probes.open_files.probes;
    report.open_observation_refreshes = probes.open_files.refreshes;
    report.open_files_judged = probes.open_files.judged;
    report.open_files_judged_max_per_observation = probes.open_files.max_judged_per_observation;
    report.phase("transcripts_open_check", probes.open_files.probe_time);
    report.phase("transcripts_total", started.elapsed());
    if options.apply {
        // A pass that did not read every source says nothing about the ones
        // it left out, so only bad news from it counts.
        if full || degraded {
            record_pass_health(&index, &report);
        }
        if full {
            crate::warn_unrecorded(
                "record the full transcript link discovery",
                index.set_meta(META_LAST_FULL_DISCOVERY, &now_ms.to_string()),
            );
        }
        append_run_log(&environment.host_dir, &report);
    }
    Ok(report)
}
