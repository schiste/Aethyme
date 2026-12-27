//! The host-wide artifact worker slot.

use super::*;

/// Outcome of taking the host-wide detached-worker lock.
pub(crate) enum HostWorkerSlot {
    /// This process is the machine's only detached artifact worker until it
    /// drops the lock.
    Held(crate::file_lock::ExclusiveFileLock),
    /// No host state directory can hold the lock; proceed as before.
    Unavailable,
    /// Another worker (any repository, a stuck one included) is alive.
    Busy,
}

/// Try, without waiting, to become the host's one detached artifact worker.
pub(crate) fn try_host_artifact_worker_slot() -> HostWorkerSlot {
    try_host_artifact_worker_slot_in(host_deleter_lock_directory())
}

/// [`try_host_artifact_worker_slot`] in a directory the caller resolved, so a
/// broker uses its own captured host state and not the process environment.
pub(crate) fn try_host_artifact_worker_slot_in(directory: Option<PathBuf>) -> HostWorkerSlot {
    let Some(directory) = directory else {
        return HostWorkerSlot::Unavailable;
    };
    if std::fs::create_dir_all(&directory).is_err() {
        return HostWorkerSlot::Unavailable;
    }
    match crate::file_lock::open_lock_file_nofollow(&directory.join(HOST_WORKER_LOCK_FILE))
        .and_then(crate::file_lock::ExclusiveFileLock::try_acquire)
    {
        Ok(Some(lock)) => HostWorkerSlot::Held(lock),
        Ok(None) => HostWorkerSlot::Busy,
        Err(_) => HostWorkerSlot::Unavailable,
    }
}

/// Whether some detached artifact worker already runs on this host. A probe:
/// the lock is dropped at once.
pub(crate) fn host_artifact_worker_is_running_in(directory: Option<PathBuf>) -> bool {
    matches!(
        try_host_artifact_worker_slot_in(directory),
        HostWorkerSlot::Busy
    )
}
