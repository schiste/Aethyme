//! The counter names of forced removals and hard stops.

use super::*;

/// The counter of `prefix` plus `code`, from the fixed set of codes that can
/// be overridden or stop a retirement (anything else counts as `other`).
macro_rules! per_code {
    ($prefix:literal, $code:expr) => {
        match $code {
            "operation_in_progress" => concat!($prefix, "operation_in_progress"),
            "operation_unresolved" => concat!($prefix, "operation_unresolved"),
            "operations_unknown" => concat!($prefix, "operations_unknown"),
            "operation_state_unknown" => concat!($prefix, "operation_state_unknown"),
            "lease_held" => concat!($prefix, "lease_held"),
            "lease_unknown" => concat!($prefix, "lease_unknown"),
            "gate_running" => concat!($prefix, "gate_running"),
            "gates_unknown" => concat!($prefix, "gates_unknown"),
            "holder_alive" => concat!($prefix, "holder_alive"),
            "holder_unknown" => concat!($prefix, "holder_unknown"),
            "open_session_unknown" => concat!($prefix, "open_session_unknown"),
            "lifecycle_busy" => concat!($prefix, "lifecycle_busy"),
            "changed_session" => concat!($prefix, "changed_session"),
            "changed_head" => concat!($prefix, "changed_head"),
            "changed_tree" => concat!($prefix, "changed_tree"),
            "trash_refused" => concat!($prefix, "trash_refused"),
            "workspace_lock_busy" => concat!($prefix, "workspace_lock_busy"),
            "environments_unavailable" => concat!($prefix, "environments_unavailable"),
            "artifact_use_unknown" => concat!($prefix, "artifact_use_unknown"),
            "artifact_use_unproven" => concat!($prefix, "artifact_use_unproven"),
            "force_paced" => concat!($prefix, "force_paced"),
            "process_using_checkout" => concat!($prefix, "process_using_checkout"),
            "process_use_unknown" => concat!($prefix, "process_use_unknown"),
            "artifact_use_contended" => concat!($prefix, "artifact_use_contended"),
            "worktree_locked" => concat!($prefix, "worktree_locked"),
            "snapshot_nested_repository" => concat!($prefix, "snapshot_nested_repository"),
            "snapshot_index_flags" => concat!($prefix, "snapshot_index_flags"),
            "snapshot_submodule_unsaved" => concat!($prefix, "snapshot_submodule_unsaved"),
            "snapshot_too_large" => concat!($prefix, "snapshot_too_large"),
            "snapshot_deadline" => concat!($prefix, "snapshot_deadline"),
            "snapshot_failed" => concat!($prefix, "snapshot_failed"),
            _ => concat!($prefix, "other"),
        }
    };
}

/// Counter of one overridden code of a forced removal.
pub(crate) fn forced_counter(code: &str) -> &'static str {
    per_code!("checkout_retirement_forced_", code)
}

/// Counter of one code a report-only run would override.
pub(crate) fn would_force_counter(code: &str) -> &'static str {
    per_code!("checkout_retirement_would_force_", code)
}

/// Counter of one hard stop.
pub(crate) fn hard_stop_counter(code: &str) -> &'static str {
    per_code!("checkout_retirement_hard_stop_", code)
}
