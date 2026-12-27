//! The class of each keep code.

/// What a keep code means for the retirement decision.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CodeClass {
    /// Never overridden.
    HardStop,
    /// Not this lane's to remove.
    Scope,
    /// Retried until the deadline, then overridden.
    Transient,
    /// No longer on the decision path: the snapshot replaced it.
    Obsolete,
}

/// The class of one keep code of [`kept_counter`](super::retire).
pub(crate) fn classify(code: &str) -> CodeClass {
    match code {
        "process_using_checkout"
        | "process_use_unknown"
        | "artifact_use_contended"
        | "worktree_locked"
        | "snapshot_nested_repository"
        | "snapshot_index_flags"
        | "snapshot_submodule_unsaved"
        | "snapshot_too_large"
        | "snapshot_deadline"
        | "snapshot_failed" => CodeClass::HardStop,
        "not_closed"
        | "adopted"
        // The closed adopted checkouts the lane does not retire (yet).
        | "adopted_recent"
        | "adopted_foreign_tool"
        | "adopted_outside_pool"
        | "adopted_unregistered"
        | "adopted_nested_worktree"
        | "adopted_nested_repository"
        | "adopted_pinned"
        | "not_owned"
        | "ownership_unknown"
        | "open_session"
        | "leftover_superseded"
        | "checkout_missing" => CodeClass::Scope,
        "operation_in_progress"
        | "operation_unresolved"
        | "operations_unknown"
        | "operation_state_unknown"
        | "lease_held"
        | "lease_unknown"
        | "gate_running"
        | "gates_unknown"
        | "holder_alive"
        | "holder_unknown"
        | "open_session_unknown"
        | "lifecycle_busy"
        | "changed_session"
        | "changed_head"
        | "changed_tree"
        | "trash_refused"
        | "workspace_lock_busy"
        | "environments_unavailable"
        | "artifact_use_unknown"
        | "artifact_use_unproven"
        | "would_force"
        | "would_remove_dirty"
        // Not about the checkout: this process cannot write the snapshot
        // (a sandbox it inherited, or an environment that refuses the
        // write). Never overridden by the deadline (no snapshot, no
        // removal), asked again from another context.
        | "sandboxed_context"
        | "snapshot_environment_denied"
        | "force_paced"
        | "deadline"
        | "volume_turn_error"
        | "volume_turn_unavailable" => CodeClass::Transient,
        // Everything else: the plan, its limits and the regenerable-ignored
        // catalogue (`plan_refused`, `plan_context_unavailable`,
        // `inspection_failed`, `inspection_deferred`), the archive
        // (`archive_*`, `operation_archive_failed`, `changed_after_archive`),
        // the orphan proof, and the re-check's content verdicts
        // (`changed_ignored`, `changed_uncommitted`, `changed_unclean_*`,
        // `changed_stash`, `changed_operation`, `changed_policy_unavailable`).
        // None of them is produced any more.
        _ => CodeClass::Obsolete,
    }
}

/// Transient keep codes that the deadline must never override.
pub(crate) fn never_overridden(code: &str) -> bool {
    matches!(code, "sandboxed_context" | "snapshot_environment_denied")
}
