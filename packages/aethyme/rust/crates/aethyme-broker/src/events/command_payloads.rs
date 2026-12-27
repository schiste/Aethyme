//! Payloads for command exits, deferrals and integrity checks.

use super::*;

pub fn session_exit_payload(exit_code: i64) -> String {
    json!({ "exit_code": exit_code }).to_string()
}

/// A submission changed gate or graph policy; it was judged by the base
/// policy, and its own change applies once it lands.
pub fn merge_policy_deferred_payload(
    base: &str,
    gates_changed: bool,
    graph_policy_changed: bool,
) -> String {
    json!({
        "base": base,
        "gates_changed": gates_changed,
        "graph_policy_changed": graph_policy_changed,
    })
    .to_string()
}

pub fn graph_integrity_checked_payload(outcome: &crate::GraphIntegrityOutcome) -> String {
    json!({
        "status": outcome.status.as_str(),
        "enforced": outcome.enforced,
        "tree": outcome.tree_hash,
        "policy": outcome.policy_digest,
        "engine_version": outcome.engine_version,
        "changed_paths": outcome.changed_paths,
    })
    .to_string()
}

/// `message` is the failure's error text, already redacted and capped by
/// the caller; it is omitted when absent so a success payload is unchanged.
pub fn broker_command_outcome_payload(
    command_surface: &str,
    exit_code: u8,
    failure_class: Option<&str>,
    operation_id: Option<i64>,
    queue_entry_id: Option<i64>,
    message: Option<&str>,
) -> String {
    let mut payload = json!({
        "command_surface": command_surface,
        "exit_code": exit_code,
        "failure_class": failure_class,
        "operation_id": operation_id,
        "queue_entry_id": queue_entry_id,
    });
    if let Some(message) = message {
        payload["message"] = json!(message);
    }
    payload.to_string()
}
