//! Reading the recorded holder and its task lease.

use super::*;

/// The session's current holder, from its latest holder-bound event.
/// If it never had one, or retention pruned the record, the next
/// identified caller then binds, so a lost record fails open.
pub fn recorded_holder(
    store: &crate::BrokerStore,
    session_id: i64,
) -> Result<Option<AgentProcess>, crate::BrokerOpError> {
    let Some(event) = store.latest_session_holder_event(session_id)? else {
        return Ok(None);
    };
    Ok(event
        .payload_json
        .as_deref()
        .and_then(|payload| serde_json::from_str::<AgentProcess>(payload).ok()))
}

/// Read the explicit lease on one exact holder event. Missing, malformed or
/// unknown-version records are legacy ownership and never acquire age-based
/// close authority.
pub(crate) fn task_lease(event: &crate::Event) -> Option<TaskLease> {
    task_lease_from_payload(event.payload_json.as_deref()?)
}

pub(crate) fn task_lease_from_payload(payload: &str) -> Option<TaskLease> {
    let payload = serde_json::from_str::<serde_json::Value>(payload).ok()?;
    let lease = serde_json::from_value::<TaskLease>(payload.get("task_lease")?.clone()).ok()?;
    lease.is_supported().then_some(lease)
}

/// Whether this holder event carries the versioned task-lease extension,
/// including malformed and future-version values. Unsupported values never
/// grant age-expiry authority, but still require child-use witnesses before a
/// gone holder can be retired.
pub(crate) fn task_lease_binding_present(event: &crate::Event) -> bool {
    event
        .payload_json
        .as_deref()
        .and_then(|payload| serde_json::from_str::<serde_json::Value>(payload).ok())
        .is_some_and(|payload| payload.get("task_lease").is_some())
}
