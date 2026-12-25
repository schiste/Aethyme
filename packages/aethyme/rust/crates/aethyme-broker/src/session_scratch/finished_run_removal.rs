//! Moving a finished run to the trash and removing an empty container.

use super::*;

/// Move one finished run from `record`'s live container into the pool's
/// checkout trash with one exclusive same-volume rename, exactly as
/// [`move_to_trash`] moves a whole scratch directory: the scratch directory
/// verifies, the live container is private and on the pool's device, the
/// run is a real directory (never a link, which is not followed) with the
/// identity its marker recorded, the row is recorded pending first, and the
/// identity is checked again right before the rename. Nothing is unlinked.
pub(crate) fn move_finished_run_to_trash(
    record: &ScratchRecord,
    run: &FinishedRun,
    record_pending: &mut dyn FnMut(
        &Path,
        &str,
        crate::checkout_trash::TrashRow,
    ) -> Result<(), String>,
) -> Result<TrashedScratch, Refusal> {
    let _span = crate::phase_telemetry::span("command_temp_move");
    if !crate::command_temp::is_run_name(&run.name) {
        return Err(Refusal::NotARecordedScratch);
    }
    let live = open_run_container(record, crate::command_temp::LIVE_CONTAINER)?;
    let identity = (run.marker.device, run.marker.inode);
    let check = |live: RawFd| match fstatat_nofollow(live, &run.name) {
        Err(error) if error.raw_os_error() == Some(libc::ENOENT) => Err(Refusal::Missing),
        Err(error) => Err(Refusal::Failed(MoveFailure::io(MoveStep::Inspect, &error))),
        Ok(stat) if !is_directory(&stat) => Err(Refusal::NotARealDirectory),
        Ok(stat) => {
            #[allow(clippy::unnecessary_cast)]
            let found = (stat.st_dev as u64, stat.st_ino as u64);
            if found == identity {
                Ok(())
            } else {
                Err(Refusal::IdentityChanged)
            }
        }
    };
    check(live.as_raw_fd())?;
    if run.marker.device != record.device {
        return Err(Refusal::CrossesDevice);
    }
    let trash = open_trash_for_move(&record.pool)?;
    if trash.device != record.device {
        return Err(Refusal::CrossesDevice);
    }
    let trash = trash.trash;
    let entry = crate::checkout_trash::new_entry_name(record.session_id);
    let (creator_pid, creator_started_ms) = crate::checkout_trash::this_process_identity();
    let mut row = crate::checkout_trash::TrashRow {
        device: run.marker.device,
        inode: run.marker.inode,
        session_id: record.session_id,
        failures: 0,
        pending: true,
        creator_pid,
        creator_started_ms,
        stripped: true,
        scratch: true,
        verification: false,
        identity_mismatch: None,
        environments_pending: false,
    };
    record_pending(trash.path(), &entry, row).map_err(|_| Refusal::Failed(STORE_FAILURE))?;
    check(live.as_raw_fd())?;
    exclusive_rename(live.as_raw_fd(), &run.name, trash.trash_fd(), &entry)?;
    row.pending = false;
    Ok(TrashedScratch {
        trash_dir: trash.path().to_path_buf(),
        entry,
        row,
    })
}

/// Remove a container that holds nothing but its marker (and finished-run
/// signals, whose scratch entries are then gone), so an emptied pool is left
/// as it was found. `rmdir` refuses a container that gained an entry
/// meanwhile (and a link in its place); the marker is then written again.
pub(super) fn remove_container_if_empty(pool: &Path, container: RawFd) {
    let path = pool.join(SCRATCH_CONTAINER);
    let Some(listing) = read_container(pool) else {
        return;
    };
    if !listing.entries.is_empty() {
        return;
    }
    for entry in &listing.signals {
        unlink_signal(container, entry);
    }
    let Ok(marker) = c_name(SCRATCH_MARKER) else {
        return;
    };
    // SAFETY: `marker` is NUL-terminated and `container` is an open
    // directory; `unlinkat` without flags removes only a non-directory.
    unsafe {
        libc::unlinkat(container, marker.as_ptr(), 0);
    }
    if std::fs::remove_dir(&path).is_err() {
        crate::warn_unrecorded("mark the scratch container again", write_marker(container));
    }
}
