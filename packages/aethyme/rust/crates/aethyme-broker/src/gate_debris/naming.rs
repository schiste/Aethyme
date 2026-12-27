//! Ids, gate names and the plan digest.

use super::*;

pub(super) fn runtime_id(resource: &RuntimeResource) -> String {
    match resource.kind {
        RuntimeResourceKind::Container => {
            let short: String = resource.handle.chars().take(12).collect();
            format!("container:{short}")
        }
        RuntimeResourceKind::Volume => format!("volume:{}", resource.handle),
    }
}

pub(super) fn valid_gate_name(name: &str) -> bool {
    !name.is_empty()
        && name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.'))
        && !name.starts_with('.')
}

/// The digest binds what the operator reviewed: each item, its owner verdict
/// and its action. Free text (reasons, names) is left out, so rewording a
/// message does not invalidate a plan.
pub(super) fn plan_digest(items: &[DebrisItem]) -> String {
    let canonical: Vec<serde_json::Value> = items
        .iter()
        .map(|item| {
            serde_json::json!({
                "id": item.id,
                "kind": item.kind,
                "owner": item.owner,
                "action": item.action,
                "run": item.run,
            })
        })
        .collect();
    let text = serde_json::to_string(&canonical).unwrap_or_default();
    hex(&Sha256::digest(text.as_bytes()))
}

pub(super) fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}
