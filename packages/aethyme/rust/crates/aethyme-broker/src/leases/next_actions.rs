//! Commands for resolving a planned overlap.

use super::*;

/// Concrete, preservation-first commands for resolving a planned lease
/// conflict in the worktree that already owns the path.
pub(crate) fn planned_lease_next_actions(
    worktree_path: &str,
    session_id: i64,
    status: SessionStatus,
    requested_path: &str,
) -> Vec<String> {
    let worktree = shell_quote(worktree_path);
    let path = shell_quote(requested_path);
    let mut actions = vec![format!(
        "aethyme broker start --adopt {worktree} --reuse --path {path}"
    )];
    if status == SessionStatus::Stale {
        actions.push(format!(
            "aethyme broker start --adopt {worktree} --replace-stale --short-name \"<short name>\" --path {path}"
        ));
    }
    actions.push(format!(
        "aethyme broker advanced leases plan {path} --session {session_id} --json"
    ));
    actions
}

fn shell_quote(value: &str) -> String {
    if !value.is_empty()
        && value.bytes().all(|byte| {
            byte.is_ascii_alphanumeric() || matches!(byte, b'/' | b'.' | b'_' | b'-' | b':' | b'@')
        })
    {
        value.to_string()
    } else {
        format!("'{}'", value.replace('\'', "'\\''"))
    }
}
