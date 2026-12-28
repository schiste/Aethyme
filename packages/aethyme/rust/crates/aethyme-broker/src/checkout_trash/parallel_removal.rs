//! Draining with several deleter threads.

use super::*;

/// Deleter threads a catching-up drain uses, each over its own entries.
/// The volume, not the CPU, bounds unlinks (the worker sat blocked in the
/// kernel on an external USB volume); several outstanding unlinks on
/// different directories let the device queue them.
pub(crate) const TRASH_CATCHUP_THREADS: u32 = 3;

/// Split `rows` into `parts` row sets: each directory's confirmed entries
/// dealt round-robin in drain order (so every part starts with the oldest
/// it can), and every other row (pending, foreign names) in the first part,
/// which alone confirms pending rows.
pub(super) fn partition_rows(rows: &TrashRows, parts: usize) -> Vec<TrashRows> {
    let parts = parts.max(1);
    let mut split = vec![TrashRows::new(); parts];
    for (dir, entries) in rows {
        let order = drain_order(entries);
        for (index, name) in order.iter().enumerate() {
            if let Some(row) = entries.get(name) {
                split[index % parts]
                    .entry(dir.clone())
                    .or_default()
                    .insert(name.clone(), *row);
            }
        }
        for (name, row) in entries {
            if !order.contains(name) {
                split[0]
                    .entry(dir.clone())
                    .or_default()
                    .insert(name.clone(), *row);
            }
        }
    }
    split
}

/// One report for a parallel drain's parts.
fn merge_drain_reports(parts: Vec<TrashDrainReport>, threads: u32) -> TrashDrainReport {
    let mut merged = TrashDrainReport::default();
    for (index, part) in parts.into_iter().enumerate() {
        if index == 0 {
            merged.pace = part.pace;
            merged.need = part.need;
            merged.final_pace = part.final_pace;
            merged.configured_ceiling = part.configured_ceiling;
        }
        merged.entries_removed += part.entries_removed;
        merged.entries_interrupted += part.entries_interrupted;
        merged.unlinks = merged.unlinks.saturating_add(part.unlinks);
        // Each thread's per-entry bytes are the volume's change while the
        // other threads delete too: summing them counts the same space up
        // to `threads` times. The caller measures the slice once instead,
        // and stripped and scratch bytes stay out of the ledger.
        merged.stripped_entries_removed += part.stripped_entries_removed;
        merged.scratch_entries_removed += part.scratch_entries_removed;
        merged.verification_entries_removed += part.verification_entries_removed;
        merged.vanished_rows_dropped += part.vanished_rows_dropped;
        merged.failed.extend(part.failed);
        merged.reported.extend(part.reported);
        merged.unrecognized += part.unrecognized;
        merged.identity_changed += part.identity_changed;
        merged.rebind.merge(&part.rebind);
        merged
            .identity_changed_entries
            .extend(part.identity_changed_entries);
        merged.unrecognized_names.extend(part.unrecognized_names);
        merged.stale_pending.extend(part.stale_pending);
        merged.invalid_trash_dirs = merged.invalid_trash_dirs.max(part.invalid_trash_dirs);
        merged.entries_in_use += part.entries_in_use;
        merged.in_use_by_deleter += part.in_use_by_deleter;
        merged.in_use_names.extend(part.in_use_names);
        merged.process_use_unknown |= part.process_use_unknown;
        merged.budget_stopped |= part.budget_stopped;
        merged.yielded_to_pressure |= part.yielded_to_pressure;
        merged.pace_changes = merged.pace_changes.saturating_add(part.pace_changes);
    }
    merged.unrecognized_names.truncate(20);
    merged.identity_changed_entries.truncate(20);
    merged.in_use_names.truncate(TRASH_IN_USE_NAMES_MAX);
    merged.threads = threads;
    merged
}

/// Bytes available to this user, summed over the distinct volumes holding
/// the trash directories `dirs`; `None` when any cannot be read.
pub(crate) fn trash_volumes_available(dirs: &[PathBuf]) -> Option<u64> {
    use std::os::unix::fs::MetadataExt;
    let mut seen = std::collections::BTreeSet::new();
    let mut total = 0_u64;
    for dir in dirs {
        let metadata = std::fs::metadata(dir).ok()?;
        if !seen.insert(metadata.dev()) {
            continue;
        }
        let trash = open_dir_nofollow(dir).ok()?;
        total = total.saturating_add(volume_available_bytes(trash.as_raw_fd())?);
    }
    Some(total)
}

/// Drain `rows` with `threads` deleter threads, each over its own part
/// ([`partition_rows`]) with a pacer from `pacer`, whose rate the threads
/// still deleting share ([`RateShare`]). One open-file observation is
/// taken for all of them (`process_use`, or a fresh one); each thread
/// records into this thread's telemetry. A thread that panics leaves its
/// part's rows as they were. `rows` is updated as [`drain_trash_paced`]
/// updates it. `bytes` is the change in `available` (bytes free on the
/// trash volumes) from before the threads start to after they join,
/// measured once for the slice; `stripped_bytes` and `scratch_bytes` stay
/// zero.
pub(crate) fn drain_trash_parallel(
    rows: &mut TrashRows,
    deadline: Instant,
    pacer: impl Fn() -> DrainPacer,
    threads: u32,
    process_use: Option<crate::reclaim::OpenFileSnapshot>,
    available: impl Fn() -> Option<u64>,
) -> TrashDrainReport {
    let started = Instant::now();
    let available_before = available();
    let process_use = process_use.unwrap_or_else(|| {
        let budget = deadline
            .saturating_duration_since(Instant::now())
            .min(DELETER_PROCESS_USE_BUDGET);
        let observed = crate::session_holder::trash_deleter_process_use_snapshot(budget);
        crate::phase_telemetry::add("checkout_trash_process_snapshot", started.elapsed());
        observed
    });
    let known = rows.clone();
    let parts = partition_rows(rows, threads as usize);
    let recorder = crate::phase_telemetry::active();
    let pacers = RateShare::split(parts.len())
        .into_iter()
        .map(|share| (pacer(), share))
        .collect::<Vec<_>>();
    let initial_unlinks_per_second = pacers
        .first()
        .and_then(|(pacer, _)| pacer.unlinks_per_second());
    let results = std::thread::scope(|scope| {
        let handles = parts
            .into_iter()
            .zip(pacers)
            .enumerate()
            .map(|(index, (mut part, (pacer, share)))| {
                let original = part.clone();
                let mut pacer = pacer.with_share(share);
                let known = &known;
                let process_use = &process_use;
                let recorder = recorder.clone();
                let handle = scope.spawn(move || {
                    let _telemetry = recorder.map(crate::phase_telemetry::install);
                    let report = drain_trash_in(
                        &mut part,
                        deadline,
                        &mut pacer,
                        DrainContext {
                            known: Some(known),
                            count_unrecognized: index == 0,
                            process_use: Some(process_use),
                            worker_thread: true,
                        },
                    );
                    (part, report)
                });
                (original, handle)
            })
            .collect::<Vec<_>>();
        handles
            .into_iter()
            .map(|(original, handle)| {
                handle.join().unwrap_or_else(|_| {
                    crate::phase_telemetry::add("checkout_trash_thread_panicked", Duration::ZERO);
                    (original, TrashDrainReport::default())
                })
            })
            .collect::<Vec<_>>()
    });
    let mut merged_rows = TrashRows::new();
    let mut reports = Vec::with_capacity(results.len());
    for (part, report) in results {
        for (dir, entries) in part {
            merged_rows.entry(dir).or_default().extend(entries);
        }
        reports.push(report);
    }
    merged_rows.retain(|_, entries| !entries.is_empty());
    *rows = merged_rows;
    let mut report = merge_drain_reports(reports, threads);
    report.initial_unlinks_per_second = initial_unlinks_per_second;
    report.bytes = available_before
        .zip(available())
        .map_or(0, |(before, after)| after.saturating_sub(before));
    report.entries_pending = rows_awaiting_deletion(rows);
    DRAIN_NANOS_THIS_PROCESS.fetch_add(
        u64::try_from(started.elapsed().as_nanos()).unwrap_or(u64::MAX),
        Ordering::Relaxed,
    );
    report
}
