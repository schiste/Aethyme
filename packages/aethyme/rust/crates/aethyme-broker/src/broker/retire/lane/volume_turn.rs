//! Taking the volume turn and the lane lock.

use super::*;

/// How long a lane process waits for its repository's lane lock while the
/// worker's own laps hold it (they last a few minutes at most).
#[cfg(not(test))]
const RETIRE_LANE_LOCK_WAIT: Duration = Duration::from_secs(5 * 60);

#[cfg(test)]
const RETIRE_LANE_LOCK_WAIT: Duration = Duration::from_secs(2);

/// How often a starting lane asks again for its repository's lane lock.
const RETIRE_LANE_LOCK_POLL: Duration = Duration::from_secs(1);

/// Take the host-wide turn lock at `path`, asking every
/// [`RETIRE_LANE_TURN_POLL`] until `deadline`. `None` when it stayed held
/// until then; an error when it could not be opened or asked for.
///
/// Turns are shared fairly between repositories' lanes: a waiter keeps a
/// note beside the lock, and a process about to take the turn while
/// another process's note is fresh first lets one poll go by, so a lane
/// that judges back to back cannot keep the turn from a waiting one.
pub(in super::super) fn take_volume_turn(
    path: &Path,
    deadline: Instant,
) -> std::io::Result<Option<crate::file_lock::ExclusiveFileLock>> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let note = waiter_note_path(path);
    let own_pid = std::process::id();
    let forget_note = || {
        if fresh_waiter(&note, crate::clock::epoch_ms()) == Some(own_pid) {
            crate::warn_unrecorded(
                "clear a volume turn waiter note",
                std::fs::remove_file(&note),
            );
        }
    };
    let mut yielded = false;
    loop {
        if !yielded
            && fresh_waiter(&note, crate::clock::epoch_ms()).is_some_and(|waiter| waiter != own_pid)
        {
            yielded = true;
            crate::phase_telemetry::add("checkout_retirement_volume_turn_yielded", Duration::ZERO);
            std::thread::sleep(RETIRE_LANE_TURN_POLL * 2);
        }
        let file = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(path)?;
        match crate::file_lock::ExclusiveFileLock::try_acquire(file) {
            Ok(Some(lock)) => {
                forget_note();
                return Ok(Some(lock));
            }
            Ok(None) => {}
            Err(error) => {
                forget_note();
                return Err(error);
            }
        }
        if Instant::now() + RETIRE_LANE_TURN_POLL >= deadline {
            forget_note();
            return Ok(None);
        }
        crate::warn_unrecorded(
            "note a volume turn waiter",
            std::fs::write(
                &note,
                format!("pid {own_pid} at {}\n", crate::clock::epoch_ms()),
            ),
        );
        std::thread::sleep(RETIRE_LANE_TURN_POLL);
    }
}

/// Take this repository's lane lock at `path`, waiting up to
/// [`RETIRE_LANE_LOCK_WAIT`] while it is held (the worker's own laps take it
/// for their length). `None` when it stayed held: another lane process.
pub(super) fn take_lane_lock(
    path: &Path,
    repository: &Path,
) -> std::io::Result<Option<crate::checkout_trash::CatchupLaneLock>> {
    let deadline = Instant::now() + RETIRE_LANE_LOCK_WAIT;
    loop {
        if let Some(lock) = crate::checkout_trash::try_catchup_lane_lock(path, repository)? {
            return Ok(Some(lock));
        }
        if Instant::now() + RETIRE_LANE_LOCK_POLL >= deadline {
            return Ok(None);
        }
        std::thread::sleep(RETIRE_LANE_LOCK_POLL);
    }
}

/// The 16 hex digits naming `root` in host-wide lock file names.
pub(super) fn lock_key(root: &Path) -> String {
    use sha2::{Digest, Sha256};
    let canonical = std::fs::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
    Sha256::digest(canonical.as_os_str().as_encoded_bytes())[..8]
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}
