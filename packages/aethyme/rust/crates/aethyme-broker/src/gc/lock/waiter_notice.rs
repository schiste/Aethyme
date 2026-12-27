//! A foreground caller announcing that it waits.

use super::*;

/// How often a foreground command waiting for the GC lock tries again.
pub(in super::super) const GC_LOCK_WAIT_POLL: Duration = Duration::from_millis(250);

/// How long a foreground command that needs the GC lock (`broker start` at
/// the checkout limit, `gc apply`) waits for a holder before it refuses. It
/// covers one background removal pass; while it waits the worker does not
/// take the lock again.
pub(crate) const GC_LOCK_FOREGROUND_WAIT: Duration = Duration::from_secs(30);

/// Directory, under `.aethyme/run`, where a foreground command waiting for
/// the GC lock keeps one empty file named after its PID for as long as it
/// waits.
pub(in super::super) const GC_LOCK_WAITERS_DIR: &str = "gc-lock-waiters";

/// A waiter notice older than this is stale: no foreground command waits
/// for the GC lock longer than 30 seconds, so a file this old was left by a
/// waiter that was killed, and its PID may since belong to another process.
pub(in super::super) const GC_LOCK_WAITER_NOTICE_MAX_AGE: Duration = Duration::from_secs(90);

/// `.aethyme/run/gc-lock-waiters`, created when `create` and missing; `None`
/// when it is missing, or it or a parent is not a real directory.
pub(in super::super) fn gc_lock_waiters_dir(main_root: &Path, create: bool) -> Option<PathBuf> {
    let directory = real_broker_run_dir(main_root)
        .ok()?
        .join(GC_LOCK_WAITERS_DIR);
    match std::fs::symlink_metadata(&directory) {
        Ok(metadata) if metadata.file_type().is_dir() => Some(directory),
        Ok(_) => None,
        Err(error) if create && error.kind() == std::io::ErrorKind::NotFound => {
            match std::fs::create_dir(&directory) {
                Ok(()) => {}
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(_) => return None,
            }
            std::fs::symlink_metadata(&directory)
                .ok()
                .filter(|metadata| metadata.file_type().is_dir())
                .map(|_| directory)
        }
        Err(_) => None,
    }
}

/// A foreground command's announcement that it is waiting for the GC lock.
/// The background worker reads it before each removal pass and yields
/// instead of taking the lock again. Removed when dropped.
pub(crate) struct GcLockWaiterNotice {
    pub(in super::super) path: PathBuf,
}

impl GcLockWaiterNotice {
    /// Best effort: a waiter that cannot write the file still waits, it
    /// just is not yielded to.
    pub(crate) fn announce(main_root: &Path) -> Option<Self> {
        let directory = gc_lock_waiters_dir(main_root, true)?;
        let path = directory.join(std::process::id().to_string());
        // A file this PID left in an earlier life is replaced, never written
        // through: `create_new` refuses a symlink planted at the name.
        if std::fs::symlink_metadata(&path).is_ok_and(|metadata| metadata.file_type().is_file()) {
            std::fs::remove_file(&path).ok()?;
        }
        std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
            .ok()?;
        Some(Self { path })
    }
}

impl Drop for GcLockWaiterNotice {
    fn drop(&mut self) {
        // Best effort: a file left behind expires after
        // `GC_LOCK_WAITER_NOTICE_MAX_AGE` and is then cleared by the worker.
        std::fs::remove_file(&self.path).ok();
    }
}
