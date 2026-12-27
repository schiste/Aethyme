//! The counter of each keep code and which keeps are remembered.

/// The phase counter of one keep, by code.
pub(super) fn kept_counter(code: &'static str) -> &'static str {
    match code {
        "not_closed" => "checkout_retirement_kept_not_closed",
        "adopted" => "checkout_retirement_kept_adopted",
        "adopted_recent" => "checkout_retirement_kept_adopted_recent",
        "adopted_foreign_tool" => "checkout_retirement_kept_adopted_foreign_tool",
        "adopted_outside_pool" => "checkout_retirement_kept_adopted_outside_pool",
        "adopted_unregistered" => "checkout_retirement_kept_adopted_unregistered",
        "adopted_nested_worktree" => "checkout_retirement_kept_adopted_nested_worktree",
        "adopted_nested_repository" => "checkout_retirement_kept_adopted_nested_repository",
        "adopted_pinned" => "checkout_retirement_kept_adopted_pinned",
        "checkout_missing" => "checkout_retirement_kept_checkout_missing",
        "not_owned" => "checkout_retirement_kept_not_owned",
        "ownership_unknown" => "checkout_retirement_kept_ownership_unknown",
        "open_session" => "checkout_retirement_kept_open_session",
        "open_session_unknown" => "checkout_retirement_kept_open_session_unknown",
        "lease_held" => "checkout_retirement_kept_lease_held",
        "lease_unknown" => "checkout_retirement_kept_lease_unknown",
        "gate_running" => "checkout_retirement_kept_gate_running",
        "gates_unknown" => "checkout_retirement_kept_gates_unknown",
        "operation_unresolved" => "checkout_retirement_kept_operation_unresolved",
        "operations_unknown" => "checkout_retirement_kept_operations_unknown",
        "operation_in_progress" => "checkout_retirement_kept_operation_in_progress",
        "operation_state_unknown" => "checkout_retirement_kept_operation_state_unknown",
        "process_using_checkout" => "checkout_retirement_kept_process_using_checkout",
        "process_use_unknown" => "checkout_retirement_kept_process_use_unknown",
        "lifecycle_busy" => "checkout_retirement_kept_lifecycle_busy",
        "changed_session" => "checkout_retirement_kept_changed_session",
        "changed_head" => "checkout_retirement_kept_changed_head",
        "trash_refused" => "checkout_retirement_kept_trash_refused",
        "workspace_lock_busy" => "checkout_retirement_kept_workspace_lock_busy",
        "deadline" => "checkout_retirement_kept_deadline",
        "volume_turn_error" => "checkout_retirement_kept_volume_turn_error",
        "volume_turn_unavailable" => "checkout_retirement_kept_volume_turn_unavailable",
        "holder_alive" => "checkout_retirement_kept_holder_alive",
        "holder_unknown" => "checkout_retirement_kept_holder_unknown",
        "leftover_superseded" => "checkout_retirement_kept_leftover_superseded",
        "artifact_use_contended" => "checkout_retirement_kept_artifact_use_contended",
        "artifact_use_unknown" => "checkout_retirement_kept_artifact_use_unknown",
        "artifact_use_unproven" => "checkout_retirement_kept_artifact_use_unproven",
        "worktree_locked" => "checkout_retirement_kept_worktree_locked",
        "snapshot_nested_repository" => "checkout_retirement_kept_snapshot_nested_repository",
        "snapshot_index_flags" => "checkout_retirement_kept_snapshot_index_flags",
        "snapshot_submodule_unsaved" => "checkout_retirement_kept_snapshot_submodule_unsaved",
        "snapshot_too_large" => "checkout_retirement_kept_snapshot_too_large",
        "snapshot_deadline" => "checkout_retirement_kept_snapshot_deadline",
        "snapshot_failed" => "checkout_retirement_kept_snapshot_failed",
        "snapshot_environment_denied" => "checkout_retirement_kept_snapshot_environment_denied",
        "sandboxed_context" => "checkout_retirement_kept_sandboxed_context",
        "changed_tree" => "checkout_retirement_kept_changed_tree",
        "environments_unavailable" => "checkout_retirement_kept_environments_unavailable",
        "would_force" => "checkout_retirement_kept_would_force",
        "would_remove_dirty" => "checkout_retirement_kept_would_remove_dirty",
        "force_paced" => "checkout_retirement_kept_force_paced",
        _ => "checkout_retirement_kept_other",
    }
}

/// Keeps about the checkout's content or ownership, which only a change to
/// its HEAD or index (or time) lifts: remembered, so the next lap does not
/// plan them again. Every other keep (a process, a lease, a gate, an open
/// session, contention, time) is asked again on the next run.
pub(super) fn remembered_keep(code: &str) -> bool {
    matches!(
        code,
        // Conditions that hold run after run until the checkout or its
        // records change (0.8.146 on the busiest repository re-examined 16
        // to 18 `operation_state_unknown`, 2 to 3 `ownership_unknown`, one
        // `lease_held` and one `operation_unresolved` every run), shown by
        // `broker status` while remembered.
        "operation_state_unknown"
            | "ownership_unknown"
            | "lease_held"
            | "operation_unresolved"
            | "operation_in_progress"
            | "not_owned"
            | "adopted"
            | "adopted_recent"
            | "adopted_foreign_tool"
            | "adopted_outside_pool"
            | "adopted_unregistered"
            | "adopted_nested_worktree"
            | "adopted_nested_repository"
            | "adopted_pinned"
            | "trash_refused"
            // Contention, not a verdict: remembered only for
            // [`WORKSPACE_LOCK_BUSY_BACKOFF_MS`].
            | "workspace_lock_busy"
            // A report-only deadline verdict and a snapshot that cannot be
            // taken cost a whole judgement each; they back off like the rest.
            | "would_force"
            | "would_remove_dirty"
            | "worktree_locked"
            | "snapshot_nested_repository"
            | "snapshot_index_flags"
            | "snapshot_submodule_unsaved"
            | "snapshot_too_large"
            | "snapshot_failed"
            // The environment refused the snapshot's write: judged again
            // after the back-off, from whatever context runs next.
            | "snapshot_environment_denied"
    )
}
