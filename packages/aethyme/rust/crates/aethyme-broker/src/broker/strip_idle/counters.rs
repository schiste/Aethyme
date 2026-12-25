//! The counter names of an idle strip.

use super::*;

/// The telemetry kind of a candidate.
pub(super) fn kind_label(candidate: &super::super::strip::StripCandidate) -> &'static str {
    use super::super::strip::StripKind;
    match candidate.kind {
        StripKind::NodeModules if candidate.relative.contains('/') => "node_modules_member",
        StripKind::NodeModules => "node_modules",
        StripKind::PnpmStore => "pnpm_store",
        StripKind::Venv => "venv",
        StripKind::CargoTarget => "cargo_target",
    }
}

pub(super) fn removed_counter(label: &str) -> &'static str {
    match label {
        "node_modules_member" => "checkout_idle_strip_removed_node_modules_member",
        "node_modules" => "checkout_idle_strip_removed_node_modules",
        "pnpm_store" => "checkout_idle_strip_removed_pnpm_store",
        "venv" => "checkout_idle_strip_removed_venv",
        _ => "checkout_idle_strip_removed_cargo_target",
    }
}

pub(super) fn kept_counter(label: &str) -> &'static str {
    match label {
        "node_modules_member" => "checkout_idle_strip_kept_node_modules_member",
        "node_modules" => "checkout_idle_strip_kept_node_modules",
        "pnpm_store" => "checkout_idle_strip_kept_pnpm_store",
        "venv" => "checkout_idle_strip_kept_venv",
        _ => "checkout_idle_strip_kept_cargo_target",
    }
}

/// The phase counter of one checkout-level idle strip refusal.
pub(super) fn idle_refused_counter(code: &str) -> &'static str {
    match code {
        "not_owned" => "checkout_idle_strip_refused_not_owned",
        "preparation_not_configured" => "checkout_idle_strip_refused_preparation_not_configured",
        "checkout_missing" => "checkout_idle_strip_refused_checkout_missing",
        "operation_unresolved" => "checkout_idle_strip_refused_operation_unresolved",
        "operations_unknown" => "checkout_idle_strip_refused_operations_unknown",
        "gate_running" => "checkout_idle_strip_refused_gate_running",
        "gates_unknown" => "checkout_idle_strip_refused_gates_unknown",
        "start_reserved" => "checkout_idle_strip_refused_start_reserved",
        "recent_file_activity" => "checkout_idle_strip_refused_recent_file_activity",
        "activity_unknown" => "checkout_idle_strip_refused_activity_unknown",
        "activity_unknown_status_timeout" => {
            "checkout_idle_strip_refused_activity_unknown_status_timeout"
        }
        "checkout_busy" => "checkout_idle_strip_refused_checkout_busy",
        "checkout_marker_live" => "checkout_idle_strip_refused_checkout_marker_live",
        "checkout_lock_unknown" => "checkout_idle_strip_refused_checkout_lock_unknown",
        "discovery_failed" => "checkout_idle_strip_refused_discovery_failed",
        "process_using_checkout" => "checkout_idle_strip_refused_process_using_checkout",
        "process_use_unknown" => "checkout_idle_strip_refused_process_use_unknown",
        "fresh_process_use_unknown" => "checkout_idle_strip_refused_fresh_process_use_unknown",
        "lifecycle_busy" => "checkout_idle_strip_refused_lifecycle_busy",
        "changed" => "checkout_idle_strip_refused_changed",
        "deadline" => "checkout_idle_strip_refused_deadline",
        _ => "checkout_idle_strip_refused_other",
    }
}
