//! Binding and admitting a session holder.

use super::*;

/// Record `caller` as the session's holder, unconditionally. For `start` and
/// `start --adopt`, which create the session from the calling agent.
pub fn bind(
    store: &mut crate::BrokerStore,
    session_id: i64,
    caller: &Caller,
    why: &'static str,
) -> Result<HolderCheck, crate::BrokerOpError> {
    let Caller::Agent(agent) = caller else {
        return Ok(HolderCheck::Unidentified);
    };
    if is_shared_agent_service(&agent.command) {
        return Ok(HolderCheck::Unidentified);
    }
    let previous = recorded_holder(store, session_id)?;
    if previous.as_ref() == Some(agent) {
        return Ok(HolderCheck::Held);
    }
    record(store, session_id, agent, why, previous.as_ref())?;
    Ok(HolderCheck::Bound { reason: why })
}

/// Admit `caller` to act for the session, or refuse it because another live
/// agent holds it. `take_over` moves the session to the caller instead.
pub fn admit(
    store: &mut crate::BrokerStore,
    session_id: i64,
    caller: &Caller,
    table: &ProcessTable,
    take_over: bool,
) -> Result<HolderCheck, crate::BrokerOpError> {
    let Caller::Agent(agent) = caller else {
        return Ok(HolderCheck::Unidentified);
    };
    if is_shared_agent_service(&agent.command) {
        return Ok(HolderCheck::Unidentified);
    }
    let latest = store.latest_session_holder_event(session_id)?;
    let holder = match latest.as_ref() {
        None => None,
        Some(event) => {
            let Some(payload_text) = event.payload_json.as_deref() else {
                return Ok(HolderCheck::UnknownBinding);
            };
            let Ok(payload) = serde_json::from_str::<serde_json::Value>(payload_text) else {
                return Ok(HolderCheck::UnknownBinding);
            };
            let Ok(holder) = serde_json::from_value::<AgentProcess>(payload.clone()) else {
                return Ok(HolderCheck::UnknownBinding);
            };
            // An unsupported task-lease extension is legacy ownership, not
            // authority to replace the process identity check. Keep the
            // holder's existing process-lifetime protection.
            Some(holder)
        }
    };
    let Some(holder) = holder else {
        record(store, session_id, agent, reason::FIRST_USE, None)?;
        return Ok(HolderCheck::Bound {
            reason: reason::FIRST_USE,
        });
    };
    if &holder == agent {
        return Ok(HolderCheck::Held);
    }
    // Command class does not override process identity: a shared app-server
    // that is still the recorded process requires explicit takeover, while
    // one whose PID/start pair is gone may be replaced like any dead holder.
    let why = if !table.is_alive(&holder) {
        reason::HOLDER_GONE
    } else if take_over {
        reason::TAKE_OVER
    } else {
        let session = store.session(session_id)?;
        let mut holder_context = String::new();
        if let Some(identity) = session.agent_identity.as_deref() {
            holder_context.push_str(&format!(", agent {identity}"));
        }
        if let Some(tab) = session.tab_name.as_deref() {
            holder_context.push_str(&format!(", tab {tab:?}"));
        }
        return Err(crate::BrokerOpError::SessionHeldByAnotherAgent {
            session_id,
            holder_pid: holder.pid,
            holder_command: abbreviate(&holder.command),
            holder_context,
        });
    };
    record(store, session_id, agent, why, Some(&holder))?;
    Ok(HolderCheck::Bound { reason: why })
}

fn record(
    store: &mut crate::BrokerStore,
    session_id: i64,
    holder: &AgentProcess,
    why: &str,
    previous: Option<&AgentProcess>,
) -> Result<(), crate::BrokerOpError> {
    store.append_event(
        crate::events::SESSION_HOLDER_BOUND,
        Some(session_id),
        Some(&crate::events::session_holder_bound_payload(
            holder, why, previous,
        )),
    )?;
    // Transcript archiving (on by default) links this session to the
    // holder's agent session; a no-op when the host turned it off.
    crate::transcripts::note_holder_bound(store.db_path(), session_id, holder);
    Ok(())
}

/// A command line short enough for a refusal message.
pub(super) fn abbreviate(command: &str) -> String {
    const LIMIT: usize = 80;
    if command.chars().count() <= LIMIT {
        return command.to_string();
    }
    let kept: String = command.chars().take(LIMIT - 1).collect();
    format!("{kept}…")
}
