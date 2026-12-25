//! Details of a coordination wait.

use super::*;

pub(super) fn unidentified_lock_holder() -> LockHolderInfo {
    LockHolderInfo {
        description: "holder not identified in this repository's operation journal".into(),
        operation_id: None,
        session_id: None,
        pid: None,
        scope: None,
        started_at: None,
        phase: None,
    }
}

pub(super) fn coordination_wait_details(
    holder: &LockHolderInfo,
    enqueued_at: i64,
    waiting_started_at: i64,
) -> String {
    json!({
        "coordination_wait": {
            "schema_version": 1,
            "reason": "repository_write_lock",
            "holder_description": holder.description.as_str(),
            "holder": {
                "operation_id": holder.operation_id,
                "session_id": holder.session_id,
                "pid": holder.pid,
                "scope": holder.scope.as_deref(),
                "started_at": holder.started_at,
            },
            "enqueued_at": enqueued_at,
            "waiting_started_at": waiting_started_at,
            "waited_ms": unix_now_ms().saturating_sub(waiting_started_at).max(0),
        }
    })
    .to_string()
}
