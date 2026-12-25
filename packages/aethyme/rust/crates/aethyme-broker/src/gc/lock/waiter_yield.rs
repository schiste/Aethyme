//! A background holder stepping aside for a waiter.

use super::*;

/// Wait, up to `limit`, while a foreground command waits for the GC lock, so
/// it can take the lock before the worker's next pass. Returns the time
/// waited, also recorded under the telemetry `phase` when it yielded.
pub(in super::super) fn wait_out_foreground_gc_lock_waiter(
    main_root: &Path,
    limit: Duration,
    phase: &'static str,
) -> Duration {
    let started = Instant::now();
    let mut yielded = false;
    while started.elapsed() < limit && foreground_gc_lock_waiter(main_root).is_some() {
        yielded = true;
        std::thread::sleep(GC_LOCK_WAIT_POLL.min(limit.saturating_sub(started.elapsed())));
    }
    if !yielded {
        return Duration::ZERO;
    }
    let waited = started.elapsed();
    crate::phase_telemetry::add(phase, waited);
    waited
}

/// The PID of a live process, other than this one, waiting for the GC lock.
/// Only an empty regular file named after a PID counts; one whose process is
/// gone, or older than `GC_LOCK_WAITER_NOTICE_MAX_AGE`, is a stale notice
/// and is removed. Anything else in the directory is left alone.
pub(crate) fn foreground_gc_lock_waiter(main_root: &Path) -> Option<i64> {
    let directory = gc_lock_waiters_dir(main_root, false)?;
    let own = i64::from(std::process::id());
    let mut live = None;
    for entry in std::fs::read_dir(&directory).ok()?.flatten() {
        let Some(pid) = entry
            .file_name()
            .to_str()
            .and_then(|name| name.parse::<i64>().ok())
            .filter(|pid| *pid > 0)
        else {
            continue;
        };
        let Ok(metadata) = std::fs::symlink_metadata(entry.path()) else {
            continue;
        };
        if !metadata.file_type().is_file() || metadata.len() != 0 || pid == own {
            continue;
        }
        let fresh = metadata
            .modified()
            .ok()
            .and_then(|modified| modified.elapsed().ok())
            .is_some_and(|age| age <= GC_LOCK_WAITER_NOTICE_MAX_AGE);
        if fresh && crate::broker::pid_alive(pid) {
            live.get_or_insert(pid);
        } else {
            // A stale notice: its waiter died or was killed mid-wait.
            std::fs::remove_file(entry.path()).ok();
        }
    }
    live
}
