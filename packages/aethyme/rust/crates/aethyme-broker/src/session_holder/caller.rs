//! Identifying the caller.

use super::*;

/// Identify the caller of this broker command.
pub fn caller() -> Caller {
    let Some(table) = ProcessTable::snapshot() else {
        return Caller::Unidentified;
    };
    caller_in(&table, std::env::var(AGENT_PID_ENV).ok().as_deref())
}

/// [`caller`] against a given table and override, for tests.
pub fn caller_in(table: &ProcessTable, agent_pid_override: Option<&str>) -> Caller {
    let identified = match agent_pid_override.map(str::trim) {
        Some("" | "0" | "none") => None,
        Some(value) => value.parse().ok().and_then(|pid| table.process(pid)),
        None => table.agent_root(std::process::id() as i64),
    };
    identified
        .filter(|agent| !is_shared_agent_service(&agent.command))
        .map_or(Caller::Unidentified, Caller::Agent)
}
