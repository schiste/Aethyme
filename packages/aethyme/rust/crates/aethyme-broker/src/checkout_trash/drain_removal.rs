//! One sequential drain of the trash.

use super::*;

pub(super) fn drain_trash_in(
    rows: &mut TrashRows,
    deadline: Instant,
    pacer: &mut DrainPacer,
    context: DrainContext<'_>,
) -> TrashDrainReport {
    let _span = crate::phase_telemetry::span("checkout_trash_drain");
    let pace = pacer.pace();
    let mut report = TrashDrainReport {
        pace: Some(pace),
        need: pacer.need(),
        initial_unlinks_per_second: pacer.unlinks_per_second(),
        configured_ceiling: pacer.ceiling(),
        ..TrashDrainReport::default()
    };
    match pace {
        DeleterPace::Unpaced => {
            crate::phase_telemetry::add("checkout_trash_unpaced_runs", Duration::ZERO);
        }
        DeleterPace::Floor => {
            crate::phase_telemetry::add("checkout_trash_floor_runs", Duration::ZERO);
        }
        DeleterPace::CatchupLoaded => {
            crate::phase_telemetry::add("checkout_trash_catchup_loaded_runs", Duration::ZERO);
        }
        DeleterPace::Catchup => {
            crate::phase_telemetry::add("checkout_trash_catchup_runs", Duration::ZERO);
        }
        DeleterPace::Steady => {}
    }
    let mut limiter = UnlinkLimiter::new(pacer);
    let started = Instant::now();
    // One process table, only when some row is still unconfirmed: it is
    // what proves a pending row's creator gone.
    let any_pending = rows
        .values()
        .any(|entries| entries.values().any(|row| row.pending));
    let table = any_pending
        .then(crate::session_holder::ProcessTable::snapshot)
        .flatten();
    // One open-file observation per run, taken before the first deletion:
    // an entry a live process still has as its working directory, or holds
    // a file open in, is never deleted. An incomplete observation deletes
    // nothing this run.
    let mut process_use: Option<crate::reclaim::OpenFileSnapshot> = context.process_use.cloned();
    // The worker's unattended pacer would stop this deleter on memory
    // pressure; it paces itself instead.
    crate::gc::unattended_pacing::without_pacer(|| {
        'dirs: for (trash_path, entries) in rows.iter_mut() {
            let Some(pool) = trash_path.parent() else {
                report.invalid_trash_dirs += 1;
                continue;
            };
            if trash_path.file_name().and_then(|name| name.to_str()) != Some(TRASH_DIR) {
                report.invalid_trash_dirs += 1;
                continue;
            }
            // The directory holding this trash is gone (a temporary
            // directory a reboot or the system cleaner removed), and with it
            // every entry: nothing is left to delete, and keeping the rows
            // would hold the trash "behind" forever. A removable volume that
            // is merely unmounted keeps its rows.
            if matches!(
                std::fs::symlink_metadata(pool),
                Err(error) if error.kind() == std::io::ErrorKind::NotFound
            ) && crate::verification::removable_volume_unavailable_reason(pool).is_none()
            {
                report.vanished_rows_dropped += entries.len();
                crate::phase_telemetry::add("checkout_trash_vanished_rows_dropped", Duration::ZERO);
                entries.clear();
                continue;
            }
            let Ok(trash) = open_trash(pool) else {
                report.invalid_trash_dirs += 1;
                crate::phase_telemetry::add("checkout_trash_invalid_dir", Duration::ZERO);
                continue;
            };
            // A listing that fails says nothing about which entries are
            // gone: the directory is skipped and its rows are kept.
            let Ok(listing) = std::fs::read_dir(trash.path()) else {
                report.invalid_trash_dirs += 1;
                continue;
            };
            let listed = listing
                .filter_map(Result::ok)
                .filter_map(|entry| entry.file_name().to_str().map(str::to_owned))
                .filter(|name| name != TRASH_MARKER)
                .collect::<Vec<_>>();
            let known_here = context.known.and_then(|known| known.get(trash_path));
            for name in listed.iter().filter(|_| context.count_unrecognized) {
                let recorded = known_here.map_or_else(
                    || entries.contains_key(name),
                    |known| known.contains_key(name),
                );
                if !is_broker_entry_name(name) || !recorded {
                    report.unrecognized += 1;
                    if report.unrecognized_names.len() < 20 {
                        report.unrecognized_names.push(name.clone());
                    }
                    crate::phase_telemetry::add("checkout_trash_unrecognized", Duration::ZERO);
                }
            }
            // A remount gives the trash a new device number: a row found
            // again on it by name, session and inode is rebound to it
            // ([`rebind_rows`], each row on its own proof). The rebind is
            // only written onto an unchanged stored row
            // ([`apply_drain_rows`]); this run neither confirms nor deletes
            // a row it rebound.
            let mut rebound = std::collections::BTreeSet::new();
            for (name, device) in rebind_rows(trash_path, entries, &mut report.rebind) {
                if let Some(row) = entries.get_mut(&name) {
                    row.device = device;
                    row.identity_mismatch = None;
                    rebound.insert(name);
                    report.rebind.rebound += 1;
                    crate::phase_telemetry::add("checkout_trash_rebound", Duration::ZERO);
                }
            }
            // A pending row is never deleted while its creator may still
            // run (the move may be mid-way). Once the creator is proven
            // gone, an entry that still matches the recorded identity is
            // confirmed; one with the recorded inode on another device that
            // could not be rebound is kept and marked (never deleted, never
            // dropped while it exists); another mismatch, or no entry, drops
            // the row. A confirmed entry present with another identity is
            // marked, never deleted, and left out of the deletable backlog
            // until it matches again (rebound, or a volume mounted back
            // under its old device number).
            let mut dropped = Vec::new();
            for (name, row) in entries.iter_mut() {
                if rebound.contains(name) {
                    continue;
                }
                let present = listed.contains(name);
                if !row.pending {
                    if !present {
                        dropped.push(name.clone());
                        continue;
                    }
                    match fstatat_nofollow(trash.trash.as_raw_fd(), name) {
                        Ok(stat) => {
                            let mismatch = identity_mismatch(&stat, row);
                            row.identity_mismatch = mismatch;
                            if let Some(cause) = mismatch {
                                report.identity_changed += 1;
                                if report.identity_changed_entries.len() < 20 {
                                    report
                                        .identity_changed_entries
                                        .push(format!("{name} ({})", cause.as_str()));
                                }
                                crate::phase_telemetry::add(
                                    "checkout_trash_identity_changed",
                                    Duration::ZERO,
                                );
                            }
                        }
                        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                            dropped.push(name.clone());
                        }
                        // A failed look concludes nothing; the deletion's
                        // own identity check still guards the entry.
                        Err(_) => {}
                    }
                    continue;
                }
                if stale_unconfirmable(name, row, crate::clock::epoch_ms())
                    && report.stale_pending.len() < 20
                {
                    report.stale_pending.push(name.clone());
                }
                if !creator_gone(row, table.as_ref()) {
                    continue;
                }
                let look = if present {
                    fstatat_nofollow(trash.trash.as_raw_fd(), name)
                        .map(|stat| identity_mismatch(&stat, row))
                } else {
                    Err(std::io::ErrorKind::NotFound.into())
                };
                match look {
                    Ok(None) => {
                        row.pending = false;
                        row.identity_mismatch = None;
                        crate::phase_telemetry::add(
                            "checkout_trash_pending_confirmed",
                            Duration::ZERO,
                        );
                    }
                    // The recorded inode on another device, not rebound:
                    // kept and marked, never confirmed, deleted or dropped
                    // while the entry exists.
                    Ok(Some(IdentityMismatch::DeviceChanged)) => {
                        row.identity_mismatch = Some(IdentityMismatch::DeviceChanged);
                        report.identity_changed += 1;
                        if report.identity_changed_entries.len() < 20 {
                            report.identity_changed_entries.push(format!(
                                "{name} ({})",
                                IdentityMismatch::DeviceChanged.as_str()
                            ));
                        }
                        crate::phase_telemetry::add(
                            "checkout_trash_pending_identity_held",
                            Duration::ZERO,
                        );
                    }
                    Ok(Some(_)) => dropped.push(name.clone()),
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                        dropped.push(name.clone());
                    }
                    // A failed look concludes nothing.
                    Err(_) => {}
                }
            }
            for name in dropped {
                entries.remove(&name);
            }
            for name in drain_order(entries) {
                if rebound.contains(&name) {
                    continue;
                }
                if Instant::now() >= deadline {
                    report.budget_stopped = true;
                    break 'dirs;
                }
                let Some(row) = entries.get(&name).copied() else {
                    continue;
                };
                // The pinned directory must still be this trash's entry, at
                // the start and every batch: anything that moved it away
                // stops its deletion.
                let trash_fd = trash.trash.as_raw_fd();
                let still_in_trash = || {
                    fstatat_nofollow(trash_fd, &name).is_ok_and(|stat| {
                        #[allow(clippy::unnecessary_cast)]
                        let identity = (stat.st_dev as u64, stat.st_ino as u64);
                        identity == (row.device, row.inode)
                    })
                };
                if !still_in_trash() {
                    report.unrecognized += 1;
                    crate::phase_telemetry::add("checkout_trash_unrecognized", Duration::ZERO);
                    continue;
                }
                // Taken before the entry is opened below: the observation
                // lists this process too, and would find the entry in use by
                // the deleter itself.
                let observation = process_use.get_or_insert_with(|| {
                    let budget = deadline
                        .saturating_duration_since(Instant::now())
                        .min(DELETER_PROCESS_USE_BUDGET);
                    let started = Instant::now();
                    let observed =
                        crate::session_holder::trash_deleter_process_use_snapshot(budget);
                    crate::phase_telemetry::add(
                        "checkout_trash_process_snapshot",
                        started.elapsed(),
                    );
                    observed
                });
                let path = trash.path().join(&name);
                let pinned = match crate::gc::PinnedTreeRemoval::open(&path) {
                    Ok(pinned) => pinned,
                    Err(_) => {
                        report.unrecognized += 1;
                        continue;
                    }
                };
                if pinned.object_identity().ok()
                    != Some(crate::gc::TreeObjectIdentity {
                        device: row.device,
                        inode: row.inode,
                    })
                {
                    report.unrecognized += 1;
                    crate::phase_telemetry::add("checkout_trash_unrecognized", Duration::ZERO);
                    continue;
                }
                if !still_in_trash() {
                    report.unrecognized += 1;
                    continue;
                }
                if let crate::reclaim::OpenFileSnapshot::Incomplete { .. } = observation {
                    report.process_use_unknown = true;
                    crate::phase_telemetry::add(
                        "checkout_trash_process_use_unknown",
                        Duration::ZERO,
                    );
                    break 'dirs;
                }
                if crate::reclaim::open_file_snapshot_blocker_for_worktree(observation, &path)
                    .is_some()
                {
                    report.entries_in_use += 1;
                    if report.in_use_names.len() < TRASH_IN_USE_NAMES_MAX {
                        report.in_use_names.push(name.clone());
                    }
                    crate::phase_telemetry::add("checkout_trash_entry_in_use", Duration::ZERO);
                    if let crate::reclaim::OpenFileSnapshot::Complete(uses) = observation
                        && uses.iter().any(|open| {
                            open.pid == std::process::id() && open.path.starts_with(&path)
                        })
                    {
                        report.in_use_by_deleter += 1;
                    }
                    continue;
                }
                let left_trash = std::cell::Cell::new(false);
                let yielded = std::cell::Cell::new(false);
                limiter.restart();
                let mut since_check = 0_u32;
                let available_before = volume_available_bytes(trash_fd);
                // Listing types, no per-file `stat`: the trash is private
                // to the broker and nothing else writes into an entry.
                let removed =
                    pinned.remove_trusting_listing_types_with_guard(Some(deadline), || {
                        since_check += 1;
                        if since_check >= TRASH_LOCATION_CHECK_EVERY {
                            since_check = 0;
                            if !still_in_trash() {
                                left_trash.set(true);
                                return Err(std::io::Error::other("the entry left the trash"));
                            }
                        }
                        if !limiter.before_unlink() {
                            yielded.set(true);
                            return Err(std::io::Error::other("critical memory pressure"));
                        }
                        Ok(())
                    });
                let bytes = available_before
                    .zip(volume_available_bytes(trash_fd))
                    .map_or(0, |(before, after)| after.saturating_sub(before));
                match removed.map(|(outcome, unlinks)| (outcome, unlinks, bytes)) {
                    Ok((crate::gc::TreeRemoval::Complete, unlinks, bytes)) => {
                        report.entries_removed += 1;
                        report.unlinks = report.unlinks.saturating_add(unlinks);
                        report.bytes = report.bytes.saturating_add(bytes);
                        if row.scratch {
                            report.scratch_entries_removed += 1;
                            report.scratch_bytes = report.scratch_bytes.saturating_add(bytes);
                            crate::phase_telemetry::add(
                                "session_scratch_trash_entries_removed",
                                Duration::ZERO,
                            );
                        } else if row.verification {
                            report.verification_entries_removed += 1;
                            crate::phase_telemetry::add(
                                "verification_slot_trash_entries_removed",
                                Duration::ZERO,
                            );
                        } else if row.stripped {
                            report.stripped_entries_removed += 1;
                            report.stripped_bytes = report.stripped_bytes.saturating_add(bytes);
                        }
                        entries.remove(&name);
                        crate::phase_telemetry::add(
                            "checkout_trash_entries_removed",
                            Duration::ZERO,
                        );
                    }
                    Ok((crate::gc::TreeRemoval::Interrupted, unlinks, bytes)) => {
                        report.entries_interrupted += 1;
                        report.unlinks = report.unlinks.saturating_add(unlinks);
                        report.bytes = report.bytes.saturating_add(bytes);
                        if row.scratch {
                            report.scratch_bytes = report.scratch_bytes.saturating_add(bytes);
                        } else if row.verification {
                            // Neither strip nor scratch: in `bytes` only.
                        } else if row.stripped {
                            report.stripped_bytes = report.stripped_bytes.saturating_add(bytes);
                        }
                        report.budget_stopped = true;
                        crate::phase_telemetry::add(
                            "checkout_trash_entry_interrupted",
                            Duration::ZERO,
                        );
                        break 'dirs;
                    }
                    Err(error) if yielded.get() => {
                        report.unlinks = report.unlinks.saturating_add(error.entries_reclaimed);
                        report.bytes = report.bytes.saturating_add(bytes);
                        report.yielded_to_pressure = true;
                        crate::phase_telemetry::add(
                            "checkout_trash_yielded_to_pressure",
                            Duration::ZERO,
                        );
                        break 'dirs;
                    }
                    Err(error) if left_trash.get() => {
                        report.unlinks = report.unlinks.saturating_add(error.entries_reclaimed);
                        report.unrecognized += 1;
                        entries.remove(&name);
                        crate::phase_telemetry::add(
                            "checkout_trash_entry_moved_away",
                            Duration::ZERO,
                        );
                    }
                    Err(error) => {
                        report.unlinks = report.unlinks.saturating_add(error.entries_reclaimed);
                        clear_deletion_flags(&path);
                        if let Some(row) = entries.get_mut(&name) {
                            row.failures = row.failures.saturating_add(1);
                            if row.failures >= TRASH_FAILURE_REPORT_AFTER {
                                report.reported.push(name.clone());
                            }
                        }
                        crate::phase_telemetry::add("checkout_trash_entry_failed", Duration::ZERO);
                        report.failed.push(name.clone());
                    }
                }
            }
            if entries.is_empty() {
                remove_trash_if_empty(&trash);
            }
        }
    });
    crate::phase_telemetry::add("checkout_trash_drain_time", started.elapsed());
    if !context.worker_thread {
        DRAIN_NANOS_THIS_PROCESS.fetch_add(
            u64::try_from(started.elapsed().as_nanos()).unwrap_or(u64::MAX),
            Ordering::Relaxed,
        );
    }
    if report.budget_stopped {
        crate::phase_telemetry::add("checkout_trash_budget_stops", Duration::ZERO);
    }
    report.pace_changes = limiter.pace_changes;
    report.final_pace = Some(limiter.pacer.pace());
    rows.retain(|_, entries| !entries.is_empty());
    report.entries_pending = rows_awaiting_deletion(rows);
    report
}
