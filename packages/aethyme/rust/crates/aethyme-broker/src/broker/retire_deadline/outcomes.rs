//! The keep code of a snapshot failure or a refused move.

use super::*;

/// The keep code of a snapshot failure. Most are hard stops; the two a
/// different context could avoid (`sandboxed_context`,
/// `snapshot_environment_denied`) are transient, and none is overridden by
/// the deadline.
pub(in super::super) fn snapshot_keep_code(
    error: &super::super::snapshot::SnapshotError,
) -> &'static str {
    match error.cause() {
        "nested_repository" => "snapshot_nested_repository",
        "index_flags" => "snapshot_index_flags",
        "submodule_unsaved" => "snapshot_submodule_unsaved",
        "too_large" => "snapshot_too_large",
        "deadline" => "snapshot_deadline",
        "environment_denied" => "snapshot_environment_denied",
        "sandboxed" => "sandboxed_context",
        _ => "snapshot_failed",
    }
}

/// The outcome of a snapshot failure of a retirement judgement. Every
/// failure keeps the checkout and none is overridden by the deadline. Most
/// are hard stops about the checkout; a snapshot this context cannot write
/// (`sandboxed_context`, `snapshot_environment_denied`) is transient and not
/// counted as a hard stop.
pub(in super::super) fn snapshot_failure_outcome(
    error: &super::super::snapshot::SnapshotError,
) -> Result<RetireOutcome, BrokerOpError> {
    let code = snapshot_keep_code(error);
    if classify(code) == CodeClass::HardStop {
        return super::super::retire::retire_hard_stop(code);
    }
    Ok(RetireOutcome::Kept(code))
}

/// The keep code of a refused move into the trash, from the refusal's words
/// (the move reports a `String`).
pub(in super::super) fn trash_refusal_code(reason: &str) -> &'static str {
    if reason.contains("a process uses the checkout")
        || reason.contains("process use of the checkout is unknown")
    {
        "process_using_checkout"
    } else if reason.contains("its lock is somebody else's protection") {
        "worktree_locked"
    } else if reason.contains("environments bound to the checkout could not be destroyed") {
        "environments_unavailable"
    } else if reason.contains("JJ workspace lock stayed busy") {
        "workspace_lock_busy"
    } else {
        "trash_refused"
    }
}
