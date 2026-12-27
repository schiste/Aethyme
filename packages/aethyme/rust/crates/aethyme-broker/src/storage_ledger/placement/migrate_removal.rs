//! Moving archives: copy, verify, then remove the source.

use super::*;

/// Move one archive (see the module documentation).
pub(super) fn migrate_one(
    host_state: &Path,
    destination_root: &Path,
    id: &str,
    hard_deadline: Instant,
    beat: &mut dyn FnMut(),
) -> Moved {
    let Some((key, name)) = id.split_once('/') else {
        return Moved::Failed("not an archive id".into());
    };
    if super::super::is_partial_archive_name(name) || name.starts_with('.') {
        return Moved::Skipped("being written");
    }
    let relative = format!("{RECOVERY_ARCHIVE_DIRECTORY}/{id}");
    if !evict::link_free(host_state, &relative) {
        return Moved::Failed("a symbolic link on its path".into());
    }
    let source = host_state.join(&relative);
    if !fs::symlink_metadata(&source).is_ok_and(|metadata| metadata.is_dir())
        || !fs::symlink_metadata(source.join("manifest.json"))
            .is_ok_and(|metadata| metadata.file_type().is_file())
    {
        return Moved::Skipped("incomplete (no manifest)");
    }
    // A restore, retirement or bound pass of its repository holds the
    // lifecycle lock while it reads or removes archives: never move under it.
    let _claim = match manifest_repository(&source) {
        Some(repository) if repository.join(".git").exists() => {
            match crate::file_lock::try_acquire_repository_lifecycle_lock_for_storage(&repository) {
                Ok(Some(claim)) => Some(claim),
                Ok(None) => return Moved::Skipped("its repository's lifecycle lock is busy"),
                Err(_) => return Moved::Skipped("its repository's lifecycle lock is unavailable"),
            }
        }
        // No repository there: no broker can restore from it.
        _ => None,
    };
    let destination_dir = destination_root.join(key);
    if let Err(error) = ensure_private_directory(&destination_dir) {
        return Moved::Failed(format!("destination: {error}"));
    }
    let destination = destination_dir.join(name);
    if let Err(error) = copy_markers(&source, &destination) {
        return Moved::Failed(format!("markers: {error}"));
    }
    match fs::symlink_metadata(&destination) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Ok(metadata) if metadata.is_dir() && !metadata.file_type().is_symlink() => {
            // An earlier pass stopped after placing it: the source goes only
            // once both are proven identical.
            let _span = crate::phase_telemetry::span("storage_placement_migrate_reconcile");
            return match (
                tree_entries(&source, hard_deadline),
                tree_entries(&destination, hard_deadline),
            ) {
                (Ok(Some(left)), Ok(Some(right))) if left == right => {
                    // Identical in the page cache is not durable: the pass
                    // that placed it may have stopped (or failed) before its
                    // device flush. Every copied file was submitted before
                    // that rename, so this one flush makes it durable; the
                    // source stays when it fails.
                    let flush_span =
                        crate::phase_telemetry::span("storage_placement_migrate_flush");
                    if let Err(error) = flush_device(&destination_dir) {
                        return Moved::Failed(format!("sync the destination: {error}"));
                    }
                    drop(flush_span);
                    match copy_markers(&source, &destination)
                        .and_then(|()| remove_source(host_state, id, beat))
                        .and_then(|()| remove_source_markers(&source))
                    {
                        Ok(()) => {
                            crate::phase_telemetry::add(
                                "storage_placement_archive_reconciled",
                                Duration::ZERO,
                            );
                            Moved::Done(0, 0)
                        }
                        Err(error) => Moved::Failed(format!("remove the host copy: {error}")),
                    }
                }
                (Ok(None), _) | (_, Ok(None)) => Moved::OutOfTime,
                (Ok(Some(_)), Ok(Some(_))) => {
                    Moved::Failed("a different archive of that name is already there".into())
                }
                (Err(error), _) | (_, Err(error)) => Moved::Failed(format!("compare: {error}")),
            };
        }
        Ok(_) => return Moved::Failed("its destination is not a real directory".into()),
        Err(error) => return Moved::Failed(format!("destination: {error}")),
    }
    let same_volume = super::super::device_of(source.parent().unwrap_or(&source))
        == super::super::device_of(&destination_dir);
    let renamed = same_volume && !force_copy() && {
        let _span = crate::phase_telemetry::span("storage_placement_migrate_rename");
        match fs::rename(&source, &destination) {
            Ok(()) => true,
            // Another volume after all (a bind or union mount): copy.
            Err(error) if error.raw_os_error() == Some(libc::EXDEV) => false,
            Err(error) => return Moved::Failed(format!("rename: {error}")),
        }
    };
    let (copied, files) = if renamed {
        (0, 0)
    } else {
        let staging = destination_dir.join(format!("{MIGRATING_PREFIX}{name}.partial"));
        if fs::symlink_metadata(&staging).is_ok()
            && let Err(error) = evict::delete_tree(&staging, beat, None)
        {
            return Moved::Failed(format!("remove an earlier staging copy: {error}"));
        }
        let copy_span = crate::phase_telemetry::span("storage_placement_migrate_copy");
        let copied = match copy_tree(&source, &staging, hard_deadline) {
            Ok(Some(copied)) => copied,
            Ok(None) => {
                crate::warn_unrecorded(
                    "remove an unfinished archive copy",
                    evict::delete_tree(&staging, beat, None).map(drop),
                );
                return Moved::OutOfTime;
            }
            Err(error) => {
                crate::warn_unrecorded(
                    "remove a failed archive copy",
                    evict::delete_tree(&staging, beat, None).map(drop),
                );
                return Moved::Failed(format!("copy: {error}"));
            }
        };
        drop(copy_span);
        // The copy read back once, against what was read from the source,
        // and the source listed again: unchanged since it was listed.
        let verify_span = crate::phase_telemetry::span("storage_placement_migrate_verify");
        let verdict = match (
            tree_entries(&staging, hard_deadline),
            source_unchanged(&source, &copied, hard_deadline),
        ) {
            (Ok(Some(written)), Ok(Some(true))) if written == copied.entries => None,
            (Ok(None), _) | (_, Ok(None)) => Some(Moved::OutOfTime),
            (Ok(Some(_)), Ok(Some(_))) => Some(Moved::Failed(
                "the copy differs from the source (changed while copied?)".into(),
            )),
            (Err(error), _) | (_, Err(error)) => Some(Moved::Failed(format!("verify: {error}"))),
        };
        drop(verify_span);
        if let Some(outcome) = verdict {
            crate::warn_unrecorded(
                "remove an unverified archive copy",
                evict::delete_tree(&staging, beat, None).map(drop),
            );
            return outcome;
        }
        if crashed_for_test("after_copy") {
            return Moved::Failed("stopped after the copy (test)".into());
        }
        // `rename` onto an empty directory succeeds: check it is absent.
        if fs::symlink_metadata(&destination).is_ok() {
            return Moved::Failed("its destination appeared during the copy".into());
        }
        if let Err(error) = fs::rename(&staging, &destination) {
            return Moved::Failed(format!("place the copy: {error}"));
        }
        (copied.bytes, copied.files)
    };
    // The host copy goes only once the placed one is durable: one device
    // flush covers every file and directory submitted during the copy.
    let flush_span = crate::phase_telemetry::span("storage_placement_migrate_flush");
    if let Err(error) = flush_device(&destination_dir) {
        return Moved::Failed(format!("sync the destination: {error}"));
    }
    drop(flush_span);
    if crashed_for_test("after_place") {
        return Moved::Failed("stopped after placing the copy (test)".into());
    }
    // Again, just before the source goes: a keep marker written during the
    // copy must not be lost with it.
    if let Err(error) = copy_markers(&source, &destination) {
        return Moved::Failed(format!("markers: {error}"));
    }
    let remove_span = crate::phase_telemetry::span("storage_placement_migrate_remove_source");
    if fs::symlink_metadata(&source).is_ok()
        && let Err(error) = remove_source(host_state, id, beat)
    {
        return Moved::Failed(format!("remove the host copy: {error}"));
    }
    drop(remove_span);
    // And once more after it: the markers sit beside the archive, so one
    // written while the source was removed is still there to copy.
    if let Err(error) = copy_markers(&source, &destination) {
        return Moved::Failed(format!("markers: {error}"));
    }
    if let Err(error) = remove_source_markers(&source) {
        return Moved::Failed(format!("remove the host markers: {error}"));
    }
    if let Some(parent) = source.parent() {
        crate::warn_unrecorded("sync the archive source", sync_directory(parent));
    }
    Moved::Done(copied, files)
}

/// Move host state's recovery archives to `storage_root` (see the module
/// documentation) until the deadline of the lane `lane` returns, read again
/// before each archive. `alive` refreshes the worker's heartbeat and says
/// whether the worker still holds its lock.
pub fn migrate_archives(
    host_state: &Path,
    storage_root: &Path,
    deadlines: MigrationDeadlines,
    pace: Duration,
    alive: &mut dyn FnMut() -> bool,
    lane: &mut dyn FnMut() -> MigrationLane,
    report: &mut PlacementReport,
) {
    let _span = crate::phase_telemetry::span("storage_placement_migrate");
    let started = Instant::now();
    let source_root = host_state.join(RECOVERY_ARCHIVE_DIRECTORY);
    let destination_root = storage_root.join(RECOVERY_ARCHIVE_DIRECTORY);
    // Readers learn of the root before anything is moved or written there,
    // whether or not host state holds archives to move.
    if let Err(error) = record_archive_storage_root(host_state, storage_root) {
        crate::phase_telemetry::add("storage_placement_migrate_failed", Duration::ZERO);
        report.archives_failed += 1;
        report.reason(RECOVERY_ARCHIVE_DIRECTORY, &error.to_string());
        return;
    }
    if !fs::symlink_metadata(&source_root)
        .is_ok_and(|metadata| metadata.is_dir() && !metadata.file_type().is_symlink())
    {
        report.migration_stop = Some("done".into());
        return;
    }
    if let Err(error) = ensure_private_directory(&destination_root) {
        crate::phase_telemetry::add("storage_placement_migrate_failed", Duration::ZERO);
        report.archives_failed += 1;
        report.reason(RECOVERY_ARCHIVE_DIRECTORY, &error.to_string());
        return;
    }
    let mut state = MigrationState::load(host_state);
    let ids = {
        let _span = crate::phase_telemetry::span("storage_placement_migrate_list");
        host_archive_ids(&source_root)
    };
    let start = resume_index(&ids, state.cursor.as_deref());
    let mut stop = "done";
    let mut reached = 0;
    let mut moved = 0;
    let mut current: Option<MigrationLane> = None;
    let mut ordinary_time = Duration::ZERO;
    for (index, id) in ids.iter().cycle().skip(start).take(ids.len()).enumerate() {
        let now_lane = lane();
        if current.is_some_and(|before| before != now_lane) {
            report.migration_lane_changes += 1;
        }
        current = Some(now_lane);
        let deadline = deadlines.of(now_lane);
        if Instant::now() >= deadline {
            // Throttled before the backlog budget ran out: foreground work
            // (or memory pressure) holds the migration back.
            stop = if now_lane == MigrationLane::Throttled && Instant::now() < deadlines.ordinary {
                "throttled"
            } else {
                "deadline"
            };
            break;
        }
        if moved >= now_lane.cap() {
            stop = "per_pass_cap";
            break;
        }
        if !alive() {
            stop = "lock_lost";
            break;
        }
        reached = index + 1;
        let archive_started = Instant::now();
        let outcome = migrate_one(
            host_state,
            &destination_root,
            id,
            deadline + MIGRATION_GRACE,
            &mut || {
                alive();
            },
        );
        if now_lane == MigrationLane::Ordinary {
            ordinary_time += archive_started.elapsed();
        }
        match outcome {
            Moved::Done(bytes, files) => {
                moved += 1;
                crate::phase_telemetry::add(
                    "storage_placement_archive_migrated",
                    archive_started.elapsed(),
                );
                report.archives_migrated += 1;
                report.bytes_migrated += bytes;
                report.files_migrated += files;
                if now_lane == MigrationLane::Ordinary {
                    report.archives_migrated_ordinary += 1;
                }
                report.moved.push(id.clone());
                state.archives_migrated_total += 1;
                state.bytes_migrated_total += bytes;
            }
            Moved::Skipped(why) => {
                crate::phase_telemetry::add("storage_placement_archive_skipped", Duration::ZERO);
                report.archives_skipped += 1;
                report.reason(id, why);
            }
            Moved::Failed(why) => {
                crate::phase_telemetry::add("storage_placement_archive_failed", Duration::ZERO);
                report.archives_failed += 1;
                state.archives_failed_total += 1;
                report.reason(id, &why);
            }
            Moved::OutOfTime => {
                crate::phase_telemetry::add(
                    "storage_placement_archive_out_of_time",
                    Duration::ZERO,
                );
                report.reason(id, "the pass ran out of time during the copy");
                stop = "deadline";
                break;
            }
        }
        state.cursor = Some(id.clone());
        let pause = now_lane.pace(pace);
        if !pause.is_zero() {
            std::thread::sleep(pause);
        }
    }
    if stop == "done" && reached == ids.len() {
        // A whole rotation: the next pass starts from the first name.
        state.cursor = None;
    }
    report.migration_stop = Some(stop.into());
    report.archives_left = host_archive_ids(&source_root)
        .iter()
        .filter(|id| {
            id.split_once('/')
                .is_some_and(|(_, name)| !super::super::is_partial_archive_name(name))
        })
        .count() as u64;
    let elapsed = started.elapsed();
    report.migration_elapsed_ms = u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX);
    let seconds = elapsed.as_secs_f64();
    let per_second = |count: u64| {
        if seconds > 0.0 {
            (count as f64 / seconds).round() as u64
        } else {
            0
        }
    };
    crate::phase_telemetry::attach(
        "storage_placement",
        serde_json::json!({
            "archives_migrated": report.archives_migrated,
            "archives_migrated_ordinary": report.archives_migrated_ordinary,
            "bytes_migrated": report.bytes_migrated,
            "files_migrated": report.files_migrated,
            "archives_skipped": report.archives_skipped,
            "archives_failed": report.archives_failed,
            "archives_left": report.archives_left,
            "migration_stop": stop,
            "migration_elapsed_ms": report.migration_elapsed_ms,
            "migration_ordinary_ms": u64::try_from(ordinary_time.as_millis()).unwrap_or(u64::MAX),
            "migration_lane": current.map(MigrationLane::as_str),
            "migration_lane_changes": report.migration_lane_changes,
            "bytes_per_second": per_second(report.bytes_migrated),
            "archives_per_minute": per_second(report.archives_migrated.saturating_mul(60)),
        }),
    );
    crate::warn_unrecorded("record the archive migration", state.save(host_state));
}
