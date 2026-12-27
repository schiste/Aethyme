//! Payloads for holder binding and task leases.

use super::*;

/// `session.holder_bound`: the agent process that now holds the session, why
/// it does, and the holder it replaced (#393).
pub fn session_holder_bound_payload(
    holder: &crate::session_holder::AgentProcess,
    reason: &str,
    previous: Option<&crate::session_holder::AgentProcess>,
) -> String {
    session_holder_bound_payload_with_task_lease(holder, reason, previous, false)
}

/// Add or renew the task-lease extension without replacing holder-binding
/// provenance or other additive fields from the original payload.
pub(crate) fn session_holder_task_lease_heartbeat_payload(
    existing: &serde_json::Value,
) -> Option<String> {
    let mut payload = existing.clone();
    payload.as_object()?;
    payload["task_lease"] = json!(crate::session_holder::TaskLease::current());
    Some(payload.to_string())
}

/// Remove only the task-lease extension while preserving the holder binding
/// and any other additive payload fields.
pub(crate) fn session_holder_task_lease_downgraded_payload(
    existing: &serde_json::Value,
) -> Option<String> {
    let mut payload = existing.clone();
    payload.as_object_mut()?.remove("task_lease")?;
    Some(payload.to_string())
}

pub(super) fn session_holder_bound_payload_with_task_lease(
    holder: &crate::session_holder::AgentProcess,
    reason: &str,
    previous: Option<&crate::session_holder::AgentProcess>,
    task_lease: bool,
) -> String {
    let mut payload = json!({
        "pid": holder.pid,
        "started": holder.started,
        "command": holder.command,
        "reason": reason,
        "previous_pid": previous.map(|process| process.pid),
        "previous_started": previous.map(|process| process.started.as_str()),
    });
    if task_lease {
        payload["task_lease"] = json!(crate::session_holder::TaskLease::current());
    }
    payload.to_string()
}
