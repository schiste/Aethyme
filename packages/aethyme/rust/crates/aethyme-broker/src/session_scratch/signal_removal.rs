//! Removing finished-run signals.

use super::*;

/// Remove the finished-run signals of `entries` from `pool`'s container,
/// opened from `/` without following a link and verified as the broker's
/// (`unlinkat` without flags never removes a directory). How many went.
pub(crate) fn clear_finished_signals(pool: &Path, entries: &[String]) -> usize {
    let Ok(pool_fd) = open_path_without_links(pool) else {
        return 0;
    };
    let Ok(stat) = fstat(pool_fd.as_raw_fd()) else {
        return 0;
    };
    #[allow(clippy::unnecessary_cast)]
    let Ok(container) = open_container(pool_fd.as_raw_fd(), stat.st_dev as u64) else {
        return 0;
    };
    entries
        .iter()
        .filter(|entry| is_entry_name(entry))
        .filter(|entry| unlink_signal(container.as_raw_fd(), entry))
        .count()
}

/// Unlink the signal of `entry` in the open container `container`.
pub(super) fn unlink_signal(container: RawFd, entry: &str) -> bool {
    let Ok(name) = c_name(&format!("{FINISHED_SIGNAL_PREFIX}{entry}")) else {
        return false;
    };
    // SAFETY: `name` is NUL-terminated and `container` is an open directory;
    // `unlinkat` without flags removes only a non-directory.
    unsafe { libc::unlinkat(container, name.as_ptr(), 0) == 0 }
}

/// Remove `run`'s marker from `record`'s done container (only a regular
/// file: `unlinkat` without flags never removes a directory).
pub(crate) fn forget_finished_run(record: &ScratchRecord, run: &FinishedRun) {
    let Ok(done) = open_run_container(record, crate::command_temp::DONE_CONTAINER) else {
        return;
    };
    if !crate::command_temp::is_run_name(&run.name) {
        return;
    }
    if let Ok(name) = c_name(&run.name) {
        // SAFETY: `name` is NUL-terminated and `done` is an open directory.
        unsafe {
            libc::unlinkat(done.as_raw_fd(), name.as_ptr(), 0);
        }
    }
}
