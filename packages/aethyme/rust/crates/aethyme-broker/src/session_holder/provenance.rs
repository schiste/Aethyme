//! The agent identity recorded with an operation.

use super::*;

/// A compact process identity for local operation history; never the full command line.
pub(super) fn operation_agent_identity(process: &AgentProcess) -> serde_json::Value {
    let program = process
        .command
        .split_whitespace()
        .next()
        .and_then(|command| Path::new(command).file_name())
        .and_then(|name| name.to_str())
        .filter(|name| is_plain_program_name(name))
        .unwrap_or("unknown")
        .to_string();
    serde_json::json!({
        "pid": process.pid,
        "started": process.started,
        "program": program,
    })
}

/// A process can set its own `argv[0]` to any text, so only a short name made
/// of ordinary program-name characters is persisted; anything else is stored
/// as `unknown` rather than risk keeping a token-shaped string in history.
fn is_plain_program_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-' | '+'))
}

/// Snapshot local process provenance for one coordinated-operation journal row.
/// Only the executable basename is retained from a process command line.
pub(crate) fn operation_agent_provenance(
    store: &crate::BrokerStore,
    session_id: i64,
) -> Result<serde_json::Value, crate::BrokerError> {
    let session = store.session(session_id)?;
    let process_table = ProcessTable::snapshot();
    let agent_pid_override = std::env::var(AGENT_PID_ENV).ok();
    let caller = process_table
        .as_ref()
        .map(|table| caller_in(table, agent_pid_override.as_deref()))
        .unwrap_or(Caller::Unidentified);
    let caller_process = match caller {
        Caller::Agent(process) => Some(process),
        Caller::Unidentified => None,
    };
    let caller_process_chain = process_table
        .as_ref()
        .and_then(|table| table.lineage_to_agent_root(std::process::id() as i64))
        .filter(|chain| {
            chain.last().is_some_and(|root| {
                caller_process
                    .as_ref()
                    .is_some_and(|caller| caller.pid == root.pid && caller.started == root.started)
            })
        })
        .map(|chain| {
            chain
                .iter()
                .map(operation_agent_identity)
                .collect::<Vec<_>>()
        });
    let holder_event = store.latest_session_holder_event(session_id)?;
    let holder = holder_event
        .as_ref()
        .and_then(|event| event.payload_json.as_deref())
        .and_then(|payload| serde_json::from_str::<AgentProcess>(payload).ok())
        .map(|process| operation_agent_identity(&process));
    Ok(serde_json::json!({
        "schema_version": 1,
        "caller": caller_process.as_ref().map(operation_agent_identity),
        "caller_process_chain": caller_process_chain,
        "holder": holder,
        "holder_binding_event_id": holder_event.map(|event| event.id),
        "session_agent_identity": session.agent_identity,
    }))
}
