//! Payloads for session registration, abandonment and reuse.

use super::*;

// operation.<status> transition kinds derive from OperationStatus::as_str.

// ── payload constructors ─────────────────────────────────────────────
// Each returns the canonical JSON payload for its kind. Field names are
// part of the versioned contract; add fields, never rename them.

pub fn session_registered_payload(origin: &str, branch: &str, worktree_path: &str) -> String {
    json!({ "origin": origin, "branch": branch, "worktree_path": worktree_path }).to_string()
}

/// `session.abandoned`: an unattended session crossed its configured age
/// window while its recorded owner and lease evidence allowed closure.
pub fn session_abandoned_payload(
    idle_ms: i64,
    abandon_after_ms: i64,
    pid_alive: Option<bool>,
) -> String {
    json!({
        "idle_ms": idle_ms,
        "abandon_after_ms": abandon_after_ms,
        "pid_alive": pid_alive,
    })
    .to_string()
}

pub fn session_reused_payload(task: Option<&str>, diff_base: Option<&str>) -> String {
    json!({ "task": task, "diff_base": diff_base }).to_string()
}

/// `session.task_updated`: the task before and after.
pub fn session_task_updated_payload(previous: Option<&str>, task: &str) -> String {
    json!({ "previous": previous, "task": task }).to_string()
}
