//! The broker's JJ workspace lock (`.aethyme/run/jj-workspace.lock`): held
//! while a workspace is registered or forgotten, and while the
//! operation-history trim abandons operations.
//!
//! The holder writes who it is next to the lock, so a waiter can say what it
//! waits for and tell a moving queue from a stuck holder.

use std::fs::{self, File, OpenOptions};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// What holds the lock and since when (Unix milliseconds), one line of JSON.
/// Only a waiter that finds the lock busy reads it.
const HOLDER_FILE: &str = "jj-workspace.lock.holder";
/// How often a waiter prints what it waits for.
const NOTICE_EVERY: Duration = Duration::from_secs(30);
/// A waiter of [`Patience::PerHolder`] gives up after this long however well
/// the queue moves.
const QUEUE_LIMIT: Duration = Duration::from_secs(60 * 60);

/// How long an acquisition waits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Patience {
    /// At most this long in all: for callers holding other locks.
    Total(Duration),
    /// At most this long behind any one holder.
    PerHolder(Duration),
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct Holder {
    pub(crate) pid: u32,
    /// The operation (`workspace add`), never a path or a session.
    pub(crate) purpose: String,
    pub(crate) since_ms: i64,
}

impl std::fmt::Display for Holder {
    fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let held = (crate::clock::epoch_ms() - self.since_ms).max(0) / 1_000;
        write!(out, "{} (pid {}) for {held} s", self.purpose, self.pid)
    }
}

/// The held lock; released, and its holder record removed, on drop.
#[derive(Debug)]
pub(crate) struct WorkspaceLock {
    _file: File,
    record: PathBuf,
}

impl Drop for WorkspaceLock {
    fn drop(&mut self) {
        // Before the lock itself goes, so a later holder's record stays.
        fs::remove_file(&self.record).ok();
    }
}

/// Take the lock for `purpose`, or fail with an error naming the busy lock
/// and its holder.
pub(crate) fn acquire(
    repository_root: &Path,
    purpose: &str,
    patience: Patience,
) -> Result<WorkspaceLock, String> {
    let lock_dir = repository_root.join(".aethyme/run");
    fs::create_dir_all(&lock_dir).map_err(|error| error.to_string())?;
    let lock = OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(false)
        .open(lock_dir.join("jj-workspace.lock"))
        .map_err(|error| error.to_string())?;
    let record = lock_dir.join(HOLDER_FILE);
    let _span = crate::phase_telemetry::span("jj_workspace_lock_bounded_wait");
    let started = Instant::now();
    let (limit, per_holder) = match patience {
        Patience::Total(limit) => (limit, false),
        Patience::PerHolder(limit) => (limit, true),
    };
    let mut holder = None;
    let mut holder_seen = started;
    let mut noticed = started;
    loop {
        match lock.try_lock() {
            Ok(()) => {
                // Only waiters depend on the record.
                let holder = Holder {
                    pid: std::process::id(),
                    purpose: purpose.to_string(),
                    since_ms: crate::clock::epoch_ms(),
                };
                crate::warn_unrecorded(
                    "record the JJ workspace lock holder",
                    serde_json::to_vec(&holder)
                        .map_err(std::io::Error::other)
                        .and_then(|text| fs::write(&record, text)),
                );
                return Ok(WorkspaceLock {
                    _file: lock,
                    record,
                });
            }
            Err(fs::TryLockError::WouldBlock) => {}
            Err(fs::TryLockError::Error(error)) => return Err(error.to_string()),
        }
        let now = Instant::now();
        let current = read_holder(&record);
        if current.is_some() && current != holder {
            if holder.is_some() {
                crate::phase_telemetry::add("jj_workspace_lock_holder_changed", Duration::ZERO);
            }
            holder = current;
            if per_holder {
                holder_seen = now;
            }
        }
        if now - holder_seen >= limit || now - started >= QUEUE_LIMIT.max(limit) {
            crate::phase_telemetry::add("jj_workspace_lock_busy_gave_up", Duration::ZERO);
            return Err(format!(
                "the JJ workspace lock stayed busy for {} s (a workspace add or forget, or the \
                 operation-history trim, holds .aethyme/run/jj-workspace.lock{}); try again later",
                (now - started).as_secs(),
                holder.map_or_else(String::new, |holder| format!(": {holder}")),
            ));
        }
        if now - noticed >= NOTICE_EVERY {
            noticed = now;
            let holder = holder
                .as_ref()
                .map_or_else(|| "another command".to_string(), ToString::to_string);
            eprintln!(
                "waiting {} s for the JJ workspace lock, held by {holder}",
                (now - started).as_secs()
            );
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// `None` when the holder (an older version) records nothing, and while it is
/// writing its record; the next poll reads it.
pub(crate) fn read_holder(record: &Path) -> Option<Holder> {
    serde_json::from_str(&fs::read_to_string(record).ok()?).ok()
}

#[cfg(test)]
mod tests;
