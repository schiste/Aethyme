//! Details of a lane refusal.

use super::*;

/// Journal details for a write refused while waiting for one of its locks:
/// the reason, the wait so far, the lane decision and the named holder.
pub(super) fn lane_refusal_details(
    reason: &str,
    lock_key: &str,
    lock_wait_started_at: Option<i64>,
    lanes: &LaneTelemetry,
    holder: &LockHolderInfo,
) -> serde_json::Value {
    let now = unix_now_ms();
    json!({
        "reason": reason,
        "holder": {
            "description": holder.description.as_str(),
            "operation_id": holder.operation_id,
            "session_id": holder.session_id,
            "pid": holder.pid,
            "scope": holder.scope.as_deref(),
            "started_at": holder.started_at,
            "held_ms": holder.started_at.map(|started| now.saturating_sub(started).max(0)),
            "phase": holder.phase.as_deref(),
        },
        "coordination_timing": coordination_timing_value(
            lock_key,
            lock_wait_started_at,
            None,
            false,
            None,
            lanes,
        ),
    })
}
