//! What `transcripts status` reports.

use super::*;

/// Every archived transcript the index records (empty when disabled: a
/// disabled host touches nothing but its settings).
pub(crate) fn archived_rows(
    environment: &Environment,
    config: &TranscriptsConfig,
) -> Result<Vec<ArchiveRow>, String> {
    if !config.archive {
        return Ok(Vec::new());
    }
    match Index::open_existing(&environment.host_dir)? {
        Some(index) => Ok(index
            .archives()?
            .into_iter()
            .filter(archive_present)
            .collect()),
        None => Ok(Vec::new()),
    }
}

pub(crate) fn status<P: OpenFileProbe>(
    environment: &Environment,
    config: &TranscriptsConfig,
    probes: &mut Probes<'_, P>,
) -> Result<StatusReport, String> {
    let mut status = StatusReport {
        schema: STATUS_SCHEMA,
        enabled: config.archive,
        enabled_source: config.enabled_source,
        first_run: first_run::status(config, &environment.host_dir, super::super::now_ms()),
        settings_file: environment.host_dir.join(super::super::SETTINGS_FILE),
        config: config.clone(),
        archived_files: 0,
        archived_bytes_before: 0,
        archived_bytes_after: 0,
        reclaimable_now_bytes: 0,
        eligible_now: 0,
        skipped_now: BTreeMap::new(),
        counters: BTreeMap::new(),
        lock_holder: None,
        last_run: None,
        linkage: LinkageStatus::default(),
        durability: DurabilityStatus::default(),
        warnings: Vec::new(),
    };
    if !config.archive {
        // Disabled means no file-system access beyond the settings.
        return Ok(status);
    }
    if let Some(index) = Index::open_existing(&environment.host_dir)? {
        // Rows whose archive was moved away (by `codex unarchive`, say) are
        // not counted, even before the next pass drops them.
        let rows: Vec<ArchiveRow> = index
            .archives()?
            .into_iter()
            .filter(archive_present)
            .collect();
        status.archived_files = rows.len() as u64;
        status.archived_bytes_before = rows.iter().map(|row| row.bytes_in).sum();
        status.archived_bytes_after = rows.iter().map(|row| row.bytes_out).sum();
        status.counters = index.counters()?;
        status.durability.restore_intents_pending = index.pending_restore_intents().unwrap_or(0);
        let (passes, issues) = pass_health(&index);
        status.linkage.consecutive_degraded_passes = passes;
        status.linkage.last_pass_issues = issues;
    }
    status.durability = DurabilityStatus {
        restore_intents_pending: status.durability.restore_intents_pending,
        sources_kept_sync_failed: status
            .counters
            .get("skipped_sync_failed")
            .copied()
            .unwrap_or(0),
        full_sync_fallbacks: status
            .counters
            .get("full_sync_fallbacks")
            .copied()
            .unwrap_or(0),
    };
    status.lock_holder = LaneLock::recorded_holder(&environment.host_dir);
    status.last_run = last_run(&environment.host_dir);
    let dry = run_pass(
        environment,
        config,
        Options {
            apply: false,
            budget: None,
        },
        probes,
        &mut NoHooks,
        super::super::now_ms(),
    )?;
    status.reclaimable_now_bytes = dry.eligible_bytes;
    status.eligible_now = dry.eligible.len() as u64;
    status.skipped_now = dry.skipped;
    status.linkage.degraded_now = dry.linkage_degraded;
    status.linkage.issues_now = dry.linkage_issues;
    status.warnings = dry.warnings;
    Ok(status)
}
