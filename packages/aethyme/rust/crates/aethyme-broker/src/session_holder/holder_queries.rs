//! What the recorded holder is doing.

use super::*;

/// Whether `session_id`'s latest recorded holder is exactly `agent` (same
/// pid and start time). Anything unreadable is `false`.
pub(crate) fn recorded_holder_is(
    store: &crate::BrokerStore,
    session_id: i64,
    agent: &AgentProcess,
) -> bool {
    let Ok(Some(event)) = store.latest_session_holder_event(session_id) else {
        return false;
    };
    event
        .payload_json
        .as_deref()
        .and_then(|payload| serde_json::from_str::<AgentProcess>(payload).ok())
        .is_some_and(|holder| holder.pid == agent.pid && holder.started == agent.started)
}

/// The open sessions the calling agent process holds, newest first. This is
/// how an agent whose directory is not its session's worktree (often the main
/// checkout) is still recognized. The process table is read only when some
/// open session has a recorded holder.
pub(crate) fn held_by_caller(store: &crate::BrokerStore) -> Vec<crate::Session> {
    let _span = crate::phase_telemetry::span("hook_held_sessions");
    let mut held: Vec<_> = store
        .live_sessions()
        .unwrap_or_default()
        .into_iter()
        .filter(|session| !session.status.is_closed())
        .filter_map(|session| {
            let holder = recorded_holder(store, session.id).ok().flatten()?;
            Some((session, holder))
        })
        .collect();
    if held.is_empty() {
        return Vec::new();
    }
    let Caller::Agent(agent) = caller() else {
        return Vec::new();
    };
    held.retain(|(_, holder)| holder.pid == agent.pid && holder.started == agent.started);
    held.into_iter().rev().map(|(session, _)| session).collect()
}

/// Observe the latest recorded holder, lazily sharing one bounded process
/// table snapshot across all sessions in a caller's pass. `allow_snapshot`
/// lets a deadline-bound caller decline a new 2-second process-table read
/// when the pass cannot afford it; that session then remains protected.
pub(crate) fn recorded_holder_liveness(
    store: &crate::BrokerStore,
    session_id: i64,
    process_table: &mut RecordedHolderProcessTable,
    allow_snapshot: bool,
) -> RecordedHolderAssessment {
    let event = match store.latest_session_holder_event(session_id) {
        Ok(Some(event)) => event,
        Ok(None) => {
            return RecordedHolderAssessment {
                binding_event_id: None,
                liveness: RecordedHolderLiveness::Unbound,
            };
        }
        Err(_) => {
            return RecordedHolderAssessment {
                binding_event_id: None,
                liveness: RecordedHolderLiveness::Unknown,
            };
        }
    };
    let binding_event_id = Some(event.id);
    let Some(payload) = event.payload_json.as_deref() else {
        return RecordedHolderAssessment {
            binding_event_id,
            liveness: RecordedHolderLiveness::Unknown,
        };
    };
    let Ok(holder) = serde_json::from_str::<AgentProcess>(payload) else {
        return RecordedHolderAssessment {
            binding_event_id,
            liveness: RecordedHolderLiveness::Unknown,
        };
    };
    if is_shared_agent_service(&holder.command) {
        return RecordedHolderAssessment {
            binding_event_id,
            liveness: RecordedHolderLiveness::Unbound,
        };
    }
    let liveness = match process_table.get_or_snapshot(session_id, event.id, allow_snapshot) {
        Some(table) if table.is_alive(&holder) => RecordedHolderLiveness::Alive,
        Some(_) => RecordedHolderLiveness::Gone,
        None => RecordedHolderLiveness::Unknown,
    };
    RecordedHolderAssessment {
        binding_event_id,
        liveness,
    }
}
