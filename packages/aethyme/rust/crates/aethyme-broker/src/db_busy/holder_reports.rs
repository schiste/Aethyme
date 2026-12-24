//! Report the process that holds the write lock.

use super::*;

/// Remove a holder record (or its temporary file); an absent file is fine,
/// any other failure is counted, never fatal to the transaction.
pub(super) fn remove_record_file(path: &Path) {
    if let Err(error) = std::fs::remove_file(path)
        && error.kind() != std::io::ErrorKind::NotFound
    {
        crate::phase_telemetry::add("broker_db_holder_record_failed", Duration::ZERO);
    }
}

/// The recorded write-lock holder of `db_path`, if its record names a live
/// process. A record left by a process that died is ignored.
pub(crate) fn recorded_holder(db_path: &Path) -> Option<WriterHolder> {
    read_live_holder(&holder_path(db_path)?)
}

/// How long a write lock must be held before `broker status` reports it:
/// shorter holds are ordinary traffic, not something to act on.
const STATUS_REPORT_AFTER: Duration = Duration::from_secs(5);

/// A write lock held long enough for `broker status` to report.
#[derive(Clone, Debug, serde::Serialize)]
pub(crate) struct LongHeldWriteLock {
    pub(crate) pid: u32,
    pub(crate) command: String,
    pub(crate) held_ms: u64,
    pub(crate) message: String,
}

/// The recorded write-lock holder of `db_path` when it has held the lock for
/// at least [`STATUS_REPORT_AFTER`]. Reads one small file; takes no lock.
pub(crate) fn long_held_write_lock(db_path: &Path) -> Option<LongHeldWriteLock> {
    let holder = recorded_holder(db_path)?;
    let now_ms = crate::clock::epoch_ms();
    let held = holder.held_for(now_ms);
    (held >= STATUS_REPORT_AFTER).then(|| LongHeldWriteLock {
        pid: holder.pid,
        message: format!("Database write lock held by {}.", holder.describe(now_ms)),
        command: holder.command,
        held_ms: u64::try_from(held.as_millis()).unwrap_or(u64::MAX),
    })
}

pub(super) fn read_live_holder(path: &Path) -> Option<WriterHolder> {
    let holder = parse_holder(&read_holder_bytes(path)?)?;
    holder_process_matches(&holder).then_some(holder)
}
