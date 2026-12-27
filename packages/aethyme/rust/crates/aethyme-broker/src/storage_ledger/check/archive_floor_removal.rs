//! Deleting archives to meet the free-space floor.

use super::*;

/// The longest the archive floor may remove archives in one pass, across
/// every volume.
pub(in super::super) const ARCHIVE_FLOOR_BUDGET: Duration = Duration::from_secs(60);

/// Whether the owner's keep marker is beside the archive at `path`, read
/// last, after the landing proof and just before the rename: a marker
/// written while the proof ran keeps the archive.
pub(super) fn kept_at_removal(path: &Path) -> bool {
    #[cfg(test)]
    BEFORE_ARCHIVE_REMOVAL_FOR_TEST.with(|hook| {
        if let Some(hook) = hook.borrow().as_ref() {
            hook(path);
        }
    });
    super::super::keep_marker(path).exists()
}

/// Apply the recovery archive floor (see [`super::archive_floor`]) to every
/// volume holding measured archives: while its free space is below the
/// floor, remove the oldest archives on it that no rule keeps, whichever
/// repository they belong to, each re-checked just before removal (landing
/// and promised retention, then the keep marker last), paced, until the
/// projected free space is back at the floor or `deadline` (one for the
/// whole pass, every volume included) passed.
#[allow(clippy::too_many_arguments)]
pub(in super::super) fn archive_floor_pass(
    ledger: &mut Ledger,
    budgets: &Budgets,
    free: &mut dyn FnMut(&Path) -> Option<(u64, u64)>,
    registry: &Path,
    pace: Duration,
    deadline: Instant,
    mut lock: Option<&mut WorkerLock>,
    leases: Option<&BTreeSet<(String, String)>>,
    report: &mut PassReport,
) -> Vec<super::super::archive_floor::FloorReport> {
    use super::super::archive_floor::{FloorArchive, FloorProgress, FloorReport, floor_order};
    let _span = crate::phase_telemetry::span("storage_archive_floor");
    let now = now_ms();
    let holds_archives =
        |item: &super::super::Item| item.class == Class::RecoveryArchives && item.measured;
    // One root to read each volume's free space at.
    let mut volumes: BTreeMap<u64, PathBuf> = BTreeMap::new();
    for item in ledger.items.iter().filter(|&item| holds_archives(item)) {
        volumes
            .entry(item.device)
            .or_insert_with(|| item.root.clone());
    }
    let mut reports = Vec::new();
    for (device, probe_root) in volumes {
        let probe = crate::phase_telemetry::span("storage_archive_floor_probe");
        let reading = free(&probe_root);
        drop(probe);
        let free_before = reading.map(|(available, _)| available);
        let floor = reading.map_or(0, |(_, total)| budgets.recovery_archive_floor(total));
        let mut entries: Vec<(Candidate, FloorArchive)> = Vec::new();
        for item in ledger
            .items
            .iter()
            .filter(|&item| holds_archives(item) && item.device == device)
        {
            for child in &item.children {
                let retention = child
                    .min_retention_ms
                    .unwrap_or(crate::retention::MIN_RECOVERY_ARCHIVE_RETENTION_MS);
                let protected = child.kept
                    || super::super::is_partial_archive_name(&child.name)
                    || child
                        .created_ms
                        .is_none_or(|created| now < created.saturating_add(retention));
                entries.push((
                    evict::child_candidate(item, child, Reason::OverBudget),
                    FloorArchive {
                        created_ms: child.created_ms.unwrap_or(0),
                        bytes: child.bytes,
                        protected,
                    },
                ));
            }
        }
        let archives: Vec<FloorArchive> = entries.iter().map(|(_, archive)| *archive).collect();
        let mut progress = FloorProgress::for_archives(&archives, free_before, floor);
        let mut floor_report = FloorReport {
            device,
            floor_bytes: floor,
            free_before_bytes: free_before,
            ..FloorReport::default()
        };
        let mut out_of_time = false;
        if progress.short() {
            let _prune = crate::phase_telemetry::span("storage_archive_floor_prune");
            for index in floor_order(&archives) {
                if !progress.short() {
                    break;
                }
                if Instant::now() >= deadline
                    || lock
                        .as_deref()
                        .is_some_and(|lock| lock.lost() || !lock.held())
                {
                    out_of_time = true;
                    break;
                }
                let candidate = &entries[index].0;
                // Landing and promised retention first, then the keep
                // marker, read last just before the rename.
                let refusal = evict::refuse(candidate, leases, now).or_else(|| {
                    kept_at_removal(&candidate.path())
                        .then(|| "kept by the owner's marker".to_string())
                });
                if let Some(why) = refusal {
                    crate::phase_telemetry::add("storage_archive_floor_kept", Duration::ZERO);
                    report
                        .skipped
                        .push(format!("{} (archive floor): {why}", candidate.label()));
                    continue;
                }
                let mut beat = || {
                    if let Some(lock) = lock.as_deref_mut() {
                        lock.beat();
                    }
                };
                // Renamed aside first: a removal the deadline stops leaves
                // only a remainder the next pass sweeps.
                match evict::remove_protected(candidate, registry, &mut beat, Some(deadline)) {
                    Ok(true) => {
                        crate::phase_telemetry::add("storage_archive_floor_pruned", Duration::ZERO);
                        progress.record(candidate.bytes);
                        floor_report.pruned += 1;
                        floor_report.pruned_bytes =
                            floor_report.pruned_bytes.saturating_add(candidate.bytes);
                        report.evicted.push(candidate.label());
                        report.bytes_reclaimed =
                            report.bytes_reclaimed.saturating_add(candidate.bytes);
                        let telemetry = ledger.telemetry.entry(candidate.class).or_default();
                        telemetry.evictions += 1;
                        telemetry.bytes_reclaimed += candidate.bytes;
                        forget(ledger, candidate);
                    }
                    Ok(false) => {
                        // Gone from its place, not yet from the disk: not
                        // counted as freed.
                        crate::phase_telemetry::add(
                            "storage_archive_floor_interrupted",
                            Duration::ZERO,
                        );
                        floor_report.interrupted += 1;
                        report.skipped.push(format!(
                            "{} (archive floor): removal interrupted at the deadline; \
                             the next pass sweeps the remainder",
                            candidate.label()
                        ));
                        forget(ledger, candidate);
                        out_of_time = true;
                        break;
                    }
                    Err(error) => {
                        crate::phase_telemetry::add(
                            "storage_archive_floor_remove_failed",
                            Duration::ZERO,
                        );
                        report
                            .skipped
                            .push(format!("{} (archive floor): {error}", candidate.label()));
                    }
                }
                // Unattended deletion is paced, even below the floor.
                if !pace.is_zero() {
                    std::thread::sleep(pace);
                }
            }
        }
        floor_report.stop = progress.stop(out_of_time);
        floor_report.free_after_bytes = if floor_report.pruned + floor_report.interrupted > 0 {
            let probe = crate::phase_telemetry::span("storage_archive_floor_probe");
            let after = free(&probe_root).map(|(available, _)| available);
            drop(probe);
            after
        } else {
            floor_report.free_before_bytes
        };
        crate::phase_telemetry::add(floor_report.stop.counter(), Duration::ZERO);
        reports.push(floor_report);
    }
    crate::phase_telemetry::attach(
        "storage_archive_floor",
        serde_json::json!({
            "volumes": reports
                .iter()
                .map(|volume| serde_json::json!({
                    "floor_bytes": volume.floor_bytes,
                    "free_before_bytes": volume.free_before_bytes,
                    "free_after_bytes": volume.free_after_bytes,
                    "pruned": volume.pruned,
                    "pruned_bytes": volume.pruned_bytes,
                    "interrupted": volume.interrupted,
                    "stop": volume.stop.as_str(),
                }))
                .collect::<Vec<_>>(),
        }),
    );
    reports
}

pub(super) fn elapsed(since: Instant) -> u64 {
    u64::try_from(since.elapsed().as_millis()).unwrap_or(u64::MAX)
}
