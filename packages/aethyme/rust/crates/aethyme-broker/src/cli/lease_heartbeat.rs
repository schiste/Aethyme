//! Renewing and reading a session's task lease.

use super::*;

/// These operations need to reach their domain handler for the established
/// closed-session refusal or lifecycle action. They still hold the shared
/// operation guard, and open sessions follow the normal heartbeat/downgrade
/// path below.
pub(super) fn closed_session_command_reaches_handler(subcommand: &str, parsed: &Parsed) -> bool {
    matches!(
        (subcommand, parsed.positional.first().map(String::as_str)),
        ("leases", Some("claim"))
            | ("review", Some("request" | "unlock" | "reassign"))
            | ("reclaim", Some("apply"))
    )
}

pub(super) fn heartbeat_session_task_lease(
    context: Option<&SessionOperationContext>,
) -> Result<crate::session_holder::TaskLeaseHeartbeat, UsageError> {
    let context = context.ok_or_else(|| {
        UsageError::Message("heartbeat requires a registered session in this repository".into())
    })?;
    if !crate::file_lock::session_operation_guard_supported() {
        return Ok(crate::session_holder::TaskLeaseHeartbeat::LegacyProtected);
    }
    let crate::session_holder::Caller::Agent(caller) = crate::session_holder::caller() else {
        return Ok(crate::session_holder::TaskLeaseHeartbeat::NotHolder);
    };
    let mut store = crate::BrokerStore::open_in_repo(&context.main_root)?;
    let latest = store.latest_session_holder_event(context.session_id)?;
    if latest
        .as_ref()
        .is_some_and(crate::session_holder::task_lease_binding_present)
    {
        let bound_holder = latest
            .as_ref()
            .and_then(|event| event.payload_json.as_deref())
            .and_then(|payload| {
                serde_json::from_str::<crate::session_holder::AgentProcess>(payload).ok()
            });
        if bound_holder.as_ref() != Some(&caller) {
            return Err(UsageError::Message(format!(
                "session {} has a task lease bound to a different or unreadable holder; run the command as that holder or adopt the session first",
                context.session_id
            )));
        }
    }
    store
        .heartbeat_session_task_lease(context.session_id, &caller, crate::clock::epoch_ms())
        .map_err(UsageError::from)
}

/// A read from someone other than the finite task lease's holder used to be
/// refused as uncovered session work. It now runs; count the reads that
/// would have been refused (`task_lease_read_allowed`) so the change stays
/// measurable. It reuses the holder binding the session guard's snapshot
/// already read, and identifies the caller (a process-table read) only when
/// that binding is a finite task lease.
pub(super) fn note_task_lease_read_allowed(context: Option<&SessionOperationContext>) {
    let _span = crate::phase_telemetry::span("task_lease_read_check");
    let Some(latest) = context.and_then(|context| context.read_holder_event.as_ref()) else {
        return;
    };
    if !crate::session_holder::task_lease_binding_present(latest) {
        return;
    }
    let bound_holder = latest.payload_json.as_deref().and_then(|payload| {
        serde_json::from_str::<crate::session_holder::AgentProcess>(payload).ok()
    });
    let caller = match crate::session_holder::caller() {
        crate::session_holder::Caller::Agent(caller) => Some(caller),
        crate::session_holder::Caller::Unidentified => None,
    };
    if bound_holder.is_none() || bound_holder != caller {
        crate::phase_telemetry::add("task_lease_read_allowed", std::time::Duration::ZERO);
    }
}
