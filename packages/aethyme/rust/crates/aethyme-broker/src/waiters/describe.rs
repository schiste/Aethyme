//! One wait as a line.

use super::*;

/// `waiting for the coordinated write lock on schiste/aethyme: held by …`.
pub(crate) fn describe(waiter: &CurrentWaiter) -> String {
    let who = match waiter.session_id {
        Some(session) => format!("session {session}"),
        None => format!("process {}", waiter.pid),
    };
    let mut line = format!(
        "{who} waiting {} for {} {}: {}",
        crate::submit_progress::duration_label(waiter.waited_ms),
        kind_label(&waiter.kind),
        waiter.resource,
        waiter.holder
    );
    if !waiter.alive {
        line.push_str(" -- process gone");
    }
    line
}

fn kind_label(kind: &str) -> &str {
    match kind {
        WAIT_COORDINATED_WRITE_LOCK => "the coordinated write lock on",
        WAIT_GATE_OWNER_LOCK => "the gate owner lock",
        WAIT_LEASE => "the lease on",
        other => other,
    }
}
