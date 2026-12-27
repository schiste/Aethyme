//! Reaping idle lane lock files.

use super::*;

/// What one [`reap_idle_lane_locks`] pass did.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize)]
pub(crate) struct LaneLockReap {
    pub removed: usize,
    /// Old files whose lock was held, or that were replaced or vanished
    /// before the reaper could unlink them: kept.
    pub held: usize,
    /// Files modified within the minimum age: kept without being opened.
    pub young: usize,
    /// Old files the pass did not reach because of the per-pass bound.
    pub deferred: usize,
}

/// Remove per-repository lane lock files in `host_dir` that nobody holds and
/// that were last modified at least `min_age` before `now`; they otherwise
/// accumulate without bound (2,894 in a month on one host).
///
/// A file is removed only under its own lock: the reaper takes the lock
/// without blocking (a held lock means a live lane, and keeps the file),
/// confirms the path still names the locked file, and unlinks while still
/// holding it. The path cannot change between that check and the unlink,
/// because creators open an existing path instead of creating one, and the
/// only other way to unlink it needs the lock held here. A holder that had
/// the file open but not yet locked finds it locked, or locks it after the
/// unlink and then fails [`try_catchup_lane_lock`]'s path check and starts
/// again on a fresh file, so two holders never share one lane.
///
/// At most `max_attempts` old files are opened per pass; files within the
/// minimum age cost one `stat` and do not count against it.
pub(crate) fn reap_idle_lane_locks(
    host_dir: &Path,
    now: std::time::SystemTime,
    min_age: Duration,
    max_attempts: usize,
) -> LaneLockReap {
    let mut reap = LaneLockReap::default();
    let Ok(entries) = std::fs::read_dir(host_dir) else {
        return reap;
    };
    let mut attempts = 0usize;
    for entry in entries.flatten() {
        let name = entry.file_name();
        if !name.to_str().is_some_and(is_per_repository_lane_lock_name) {
            continue;
        }
        let path = entry.path();
        let old_enough = |modified: std::io::Result<std::time::SystemTime>| {
            modified
                .ok()
                .and_then(|at| now.duration_since(at).ok())
                .is_some_and(|age| age >= min_age)
        };
        match std::fs::symlink_metadata(&path) {
            Ok(meta) if meta.file_type().is_file() && old_enough(meta.modified()) => {}
            Ok(meta) if meta.file_type().is_file() => {
                reap.young += 1;
                continue;
            }
            _ => continue,
        }
        if attempts >= max_attempts {
            reap.deferred += 1;
            continue;
        }
        attempts += 1;
        // Never creates: a file removed since the listing stays removed.
        let Ok(file) = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(&path)
        else {
            continue;
        };
        let Ok(Some(lock)) = crate::file_lock::ExclusiveFileLock::try_acquire(file) else {
            reap.held += 1;
            continue;
        };
        // Judged again under the lock: a lane that took, used and released
        // the lock since the listing wrote its holder line and made it young.
        if !old_enough(lock.modified()) || !lock.names_path(&path) {
            reap.held += 1;
            continue;
        }
        if std::fs::remove_file(&path).is_ok() {
            reap.removed += 1;
        }
        drop(lock);
    }
    reap
}
