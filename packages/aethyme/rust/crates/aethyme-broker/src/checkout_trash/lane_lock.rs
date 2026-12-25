//! Taking the catch-up lane lock.

use super::*;

/// Attempts to lock a lane lock file that the idle-lock reaper unlinked
/// under us before the take reports the lane busy.
pub(super) const LANE_LOCK_REOPEN_ATTEMPTS: usize = 8;

/// Runs the test hook (nothing outside tests).
pub(super) fn run_after_lane_lock_hook() {
    #[cfg(test)]
    {
        // Taken out while it runs, so a hook that itself takes a lane lock
        // does not re-enter it.
        let taken = AFTER_LANE_LOCK_HOOK.with(|hook| hook.borrow_mut().take());
        if let Some(mut run) = taken {
            run();
            AFTER_LANE_LOCK_HOOK.with(|hook| {
                let mut slot = hook.borrow_mut();
                if slot.is_none() {
                    *slot = Some(run);
                }
            });
        }
    }
}

/// Take the catch-up lane lock at `path` if nobody holds it, naming this
/// process and `repository` in its holder line ([`catchup_lane_holder`]).
///
/// The idle-lock reaper ([`reap_idle_lane_locks`]) unlinks lock files, so
/// holding a lock on an open file is not enough: the lock counts only while
/// `path` still names that file. After locking, the path is checked against
/// the open file (device and inode) and the take starts again, on the path's
/// current file, when it does not. Without that, a holder of an unlinked
/// file and a later creator of a fresh file at the same path would both
/// believe they hold the lane.
pub(crate) fn try_catchup_lane_lock(
    path: &Path,
    repository: &Path,
) -> std::io::Result<Option<CatchupLaneLock>> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    for _ in 0..LANE_LOCK_REOPEN_ATTEMPTS {
        let file = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(path)?;
        let Some(lock) = crate::file_lock::ExclusiveFileLock::try_acquire(file)? else {
            return Ok(None);
        };
        run_after_lane_lock_hook();
        if !lock.names_path(path) {
            crate::phase_telemetry::add("checkout_lane_lock_take_path_retry", Duration::ZERO);
            continue;
        }
        crate::warn_unrecorded(
            "name the checkout trash catch-up lane",
            lock.record_holder(&format!(
                "pid {} since {}\n{CATCHUP_LANE_REPOSITORY_PREFIX}{}\n",
                std::process::id(),
                crate::clock::epoch_ms(),
                repository.display()
            )),
        );
        return Ok(Some(CatchupLaneLock { lock }));
    }
    // The file kept being replaced under us: report busy, the callers poll.
    crate::phase_telemetry::add("checkout_lane_lock_take_retries_exhausted", Duration::ZERO);
    Ok(None)
}

/// A repository's host-wide lock file name: `<prefix>-<16 hex>.lock`.
/// Excludes the fixed-name host files (`checkout-trash-catchup.lock`, the
/// deleter and volume-turn locks): there is one of each, not one per
/// repository checkout key.
pub(super) fn is_per_repository_lane_lock_name(name: &str) -> bool {
    ["checkout-retirement-lane-", "checkout-trash-catchup-"]
        .iter()
        .any(|prefix| {
            name.strip_prefix(prefix)
                .and_then(|rest| rest.strip_suffix(".lock"))
                .is_some_and(|key| {
                    key.len() == 16 && key.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
                })
        })
}
