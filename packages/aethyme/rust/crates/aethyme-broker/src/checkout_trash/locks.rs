//! The deleter lock and the catch-up lane lock.

use super::*;

/// The host-wide single-flight deleter lock. It is a kernel file lock, so a
/// holder that died releases it with its descriptors: a dead owner never
/// keeps the next deleter out. The file names the current holder.
pub(crate) struct DeleterLock {
    pub(super) _lock: crate::file_lock::ExclusiveFileLock,
}

/// Take the deleter lock at `path` if nobody holds it.
pub(crate) fn try_deleter_lock(path: &Path) -> std::io::Result<Option<DeleterLock>> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let file = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(path)?;
    let Some(lock) = crate::file_lock::ExclusiveFileLock::try_acquire(file)? else {
        return Ok(None);
    };
    crate::warn_unrecorded(
        "name the checkout trash deleter",
        lock.record_holder(&format!(
            "pid {} since {}\n",
            std::process::id(),
            crate::clock::epoch_ms()
        )),
    );
    Ok(Some(DeleterLock { _lock: lock }))
}

/// A catch-up lane lock (the host lane, or a repository's lane-process
/// lock). Its holder line names the process and repository while it is
/// held, and is emptied, still under the lock, when it is dropped: a line
/// that names a live process therefore means the lock is held, and other
/// processes read it without ever taking the lock.
pub(crate) struct CatchupLaneLock {
    pub(super) lock: crate::file_lock::ExclusiveFileLock,
}

impl Drop for CatchupLaneLock {
    fn drop(&mut self) {
        crate::warn_unrecorded("clear the catch-up lane holder", self.lock.clear_holder());
    }
}
