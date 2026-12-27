//! The running gates of a session.

use super::*;

/// Gates running right now on behalf of `session_id`, by name, from their
/// `<session>-<gate>.pid` files. A pidfile that cannot be read counts as
/// running: a finish must not release leases a gate may still rely on (#358).
pub(crate) fn running_session_gates(main_root: &Path, session_id: i64) -> Vec<String> {
    let prefix = format!("{session_id}-");
    let mut running = Vec::new();
    let Ok(entries) = std::fs::read_dir(running_dir(main_root)) else {
        return running;
    };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let Some(gate) = name
            .strip_prefix(&prefix)
            .and_then(|rest| rest.strip_suffix(".pid"))
        else {
            continue;
        };
        let live = std::fs::read_to_string(entry.path())
            .ok()
            .and_then(|content| GatePidRecord::parse(&content))
            .is_none_or(|record| record.names_running_process());
        if live {
            running.push(gate.to_string());
        }
    }
    running.sort();
    running
}

/// Checked session-scoped gate evidence for guarded task retirement. An
/// unreadable, replaced, malformed or incomplete witness set is unknown, never
/// proof of inactivity. Signal zero probes process groups without signalling
/// their members, including children whose original group leader has exited.
/// Empty means no session PID witness was found under a stable path; callers
/// must also hold the session operation fence and check artifact producers,
/// coordinated operations, preparation state and direct process use.
pub(crate) fn checked_running_session_gates_until(
    main_root: &Path,
    session_id: i64,
    expired: impl FnMut() -> bool,
    entry_budget: usize,
) -> Option<Vec<String>> {
    if session_id <= 0 {
        return None;
    }
    checked_session_gate_inventory_until(main_root, expired, entry_budget, |session| {
        session == session_id
    })?
    .session(session_id)
}

/// The same checked evidence as [`checked_running_session_gates_until`], for
/// every session at once: one read of the run directory under one stable
/// directory version. A session whose own records are malformed, unreadable
/// or unverifiable is unknown on its own; a directory that changed, could not
/// be read, or held a name that is not UTF-8 makes the whole inventory
/// unknown (`None`).
pub(crate) fn checked_session_gate_inventory_all_until(
    main_root: &Path,
    expired: impl FnMut() -> bool,
    entry_budget: usize,
) -> Option<CheckedSessionGates> {
    checked_session_gate_inventory_until(main_root, expired, entry_budget, |_| true)
}
