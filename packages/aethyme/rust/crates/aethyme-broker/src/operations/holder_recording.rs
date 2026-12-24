//! Writing and reading the lock holder.

use super::*;

pub(super) fn write_lock_holder_record(
    path: &Path,
    record: &LockHolderRecord,
) -> std::io::Result<()> {
    let bytes = serde_json::to_vec(record).map_err(std::io::Error::other)?;
    let temporary = path.with_extension(format!("holder.{}.tmp", std::process::id()));
    std::fs::write(&temporary, bytes)?;
    std::fs::rename(&temporary, path)
}

/// The recorded holder of `key`'s lock, if its process is still alive.
pub(crate) fn recorded_lock_holder(main_root: &Path, key: &str) -> Option<LockHolderRecord> {
    let path = lock_holder_record_path(&repository_write_lock_path(main_root, key));
    let bytes = std::fs::read(path).ok()?;
    let record: LockHolderRecord = serde_json::from_slice(&bytes).ok()?;
    (!process_is_gone(i64::from(record.pid))).then_some(record)
}

/// Name a holder the journal could not identify from the record its process
/// wrote next to the lock.
pub(super) fn with_recorded_holder(
    holder: LockHolderInfo,
    main_root: &Path,
    key: &str,
) -> LockHolderInfo {
    if holder.operation_id.is_some() {
        return holder;
    }
    match recorded_lock_holder(main_root, key) {
        Some(record) => LockHolderInfo {
            description: record.describe(unix_now_ms()),
            operation_id: record.operation_id,
            session_id: record.session_id,
            pid: Some(i64::from(record.pid)),
            scope: Some(record.kind),
            started_at: Some(record.acquired_at_ms),
            phase: record.phase,
        },
        None => holder,
    }
}
