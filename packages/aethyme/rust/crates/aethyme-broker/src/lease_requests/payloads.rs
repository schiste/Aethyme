//! Event payloads and the holder's commands.

use super::*;

pub fn request_payload(path: &str, requester: i64, holder: i64, reason: &str) -> String {
    serde_json::json!({
        "path": path,
        "requester_session_id": requester,
        "holder_session_id": holder,
        "reason": reason,
    })
    .to_string()
}

pub fn outcome_payload(request_id: i64, path: &str, reason: Option<&str>) -> String {
    serde_json::json!({
        "request_id": request_id,
        "path": path,
        "reason": reason,
    })
    .to_string()
}

/// `aethyme broker advanced leases ack|decline <id> --session <id>`, quoted.
pub fn holder_commands(request: &LeaseReleaseRequest) -> Vec<String> {
    vec![
        format!(
            "aethyme broker advanced leases ack {} --session {}",
            request.request_id, request.holder_session_id
        ),
        format!(
            "aethyme broker advanced leases decline {} --session {} --reason {}",
            request.request_id,
            request.holder_session_id,
            crate::broker::shell_quote("<why>")
        ),
    ]
}
