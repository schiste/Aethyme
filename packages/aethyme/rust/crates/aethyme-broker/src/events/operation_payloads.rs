//! Payloads for checkout fast forwards and coordinated operations.

use super::*;

pub fn broker_checkout_fast_forwarded_payload(
    trigger: &str,
    branch: &str,
    upstream_ref: &str,
    from: &str,
    to: &str,
) -> String {
    json!({
        "trigger": trigger,
        "branch": branch,
        "upstream_ref": upstream_ref,
        "from": from,
        "to": to,
    })
    .to_string()
}

pub fn operation_payload(
    operation_id: i64,
    provider: crate::types::OperationProvider,
    repository: &str,
    scope: &str,
    effect: crate::types::OperationEffect,
    status: crate::types::OperationStatus,
    exit_code: Option<i64>,
) -> String {
    json!({
        "operation_id": operation_id,
        "provider": provider.as_str(),
        "repository": repository,
        "scope": scope,
        "effect": effect.as_str(),
        "status": status.as_str(),
        "exit_code": exit_code,
    })
    .to_string()
}

/// Automatic evidence-based fetch reconciliation is distinct from an
/// operator's attestation, whose event kinds retain their frozen meaning.
pub fn fetch_reconciled_payload(
    operation_id: i64,
    repository: &str,
    scope: &str,
    effect: crate::types::OperationEffect,
    status: crate::types::OperationStatus,
    exit_code: Option<i64>,
) -> String {
    fetch_reconciled_payload_from(
        FETCH_RECONCILED_OBSERVED_COMPLETION,
        operation_id,
        repository,
        scope,
        effect,
        status,
        exit_code,
    )
}

/// `reconciliation_source` of a fetch settled by observed child completion.
pub const FETCH_RECONCILED_OBSERVED_COMPLETION: &str = "observed_fetch_completion";

/// `reconciliation_source` of a repeatable fetch closed without an operator
/// because fetching again is its whole recovery (added 2026-11-12).
pub const FETCH_RECONCILED_REPEATABLE_AUTO_RESOLVED: &str = "repeatable_fetch_auto_resolved";

/// [`fetch_reconciled_payload`] naming which automatic rule settled it.
pub fn fetch_reconciled_payload_from(
    source: &str,
    operation_id: i64,
    repository: &str,
    scope: &str,
    effect: crate::types::OperationEffect,
    status: crate::types::OperationStatus,
    exit_code: Option<i64>,
) -> String {
    let mut payload: serde_json::Value = serde_json::from_str(&operation_payload(
        operation_id,
        crate::types::OperationProvider::Git,
        repository,
        scope,
        effect,
        status,
        exit_code,
    ))
    .expect("operation payload is JSON");
    payload["reconciliation_source"] = json!(source);
    payload.to_string()
}
