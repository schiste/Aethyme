//! Describing the lifecycle holder.

use super::*;

/// The command a live recorded holder runs, for telemetry; `None` when the
/// holder is unrecorded or gone.
pub(super) fn live_lifecycle_holder_operation(path: &Path) -> Option<String> {
    let record = read_lifecycle_holder(path)?;
    crate::blockers::process_alive(record.pid).then(|| {
        record
            .operation
            .unwrap_or_else(|| "unknown operation".into())
    })
}

/// The holder a contended lock file names, in words for the person waiting.
///
/// flock has no owner to ask, and the record is written just after locking, so
/// it can briefly name the previous holder, and a binary older than this record
/// writes none. A named process that has exited therefore says that the holder
/// is unidentified, not that the lock is free.
pub(super) fn describe_lifecycle_holder(path: &Path) -> String {
    let Some(record) = read_lifecycle_holder(path) else {
        return "the holder did not record itself (an older aethyme binary?)".into();
    };
    let pid = record.pid;
    if !crate::blockers::process_alive(pid) {
        return format!(
            "the last recorded holder, pid {pid}, has exited, so the current holder is \
             unidentified (an older aethyme binary?)"
        );
    }
    let mut what = record
        .operation
        .unwrap_or_else(|| "unknown operation".into());
    if let Some(session) = record.session {
        what.push_str(&format!(", session {session}"));
    }
    if let Some(kind) = record.kind {
        what.push_str(&format!(", {kind}"));
    }
    let held_for = (crate::clock::epoch_ms() - record.since_ms).max(0) / 1000;
    format!("pid {pid} ({what}) has held it for {held_for} s and is running")
}
