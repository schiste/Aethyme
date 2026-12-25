//! Counting why a candidate was not moved.

use super::*;

/// The phase counter of one strip refusal, by code.
pub(super) fn refused_counter(code: &str) -> &'static str {
    match code {
        "not_closed" => "checkout_strip_refused_not_closed",
        "adopted" => "checkout_strip_refused_adopted",
        "checkout_missing" => "checkout_strip_refused_checkout_missing",
        "tombstone" => "checkout_strip_refused_tombstone",
        "checkout_unreadable" => "checkout_strip_refused_checkout_unreadable",
        "not_owned" => "checkout_strip_refused_not_owned",
        "open_session" => "checkout_strip_refused_open_session",
        "open_session_unknown" => "checkout_strip_refused_open_session_unknown",
        "lease_held" => "checkout_strip_refused_lease_held",
        "lease_unknown" => "checkout_strip_refused_lease_unknown",
        "gate_running" => "checkout_strip_refused_gate_running",
        "gates_unknown" => "checkout_strip_refused_gates_unknown",
        "operation_unresolved" => "checkout_strip_refused_operation_unresolved",
        "operations_unknown" => "checkout_strip_refused_operations_unknown",
        "holder_alive" => "checkout_strip_refused_holder_alive",
        "holder_unknown" => "checkout_strip_refused_holder_unknown",
        "process_using_checkout" => "checkout_strip_refused_process_using_checkout",
        "process_use_unknown" => "checkout_strip_refused_process_use_unknown",
        "discovery_failed" => "checkout_strip_refused_discovery_failed",
        "lifecycle_busy" => "checkout_strip_refused_lifecycle_busy",
        "changed" => "checkout_strip_refused_changed",
        "not_a_real_directory" => "checkout_strip_refused_not_a_real_directory",
        "symlink" => "checkout_strip_refused_symlink",
        "crosses_device" => "checkout_strip_refused_crosses_device",
        "witness_missing" => "checkout_strip_refused_witness_missing",
        "unexpected_content" => "checkout_strip_refused_unexpected_content",
        "nested_repository" => "checkout_strip_refused_nested_repository",
        "start_reserved" => "checkout_strip_refused_start_reserved",
        "start_reservation_unknown" => "checkout_strip_refused_start_reservation_unknown",
        "created_after_close" => "checkout_strip_refused_created_after_close",
        "creation_time_unknown" => "checkout_strip_refused_creation_time_unknown",
        "leftover_superseded" => "checkout_strip_refused_leftover_superseded",
        "not_ignored" => "checkout_strip_refused_not_ignored",
        "holds_tracked" => "checkout_strip_refused_holds_tracked",
        "probe_failed" => "checkout_strip_refused_probe_failed",
        "move_failed" => "checkout_strip_refused_move_failed",
        "deadline" => "checkout_strip_refused_deadline",
        _ => "checkout_strip_refused_other",
    }
}

/// Directory refusals that say nothing lasting about the directory.
pub(in super::super) fn transient_refusals(report: &CheckoutStripReport) -> usize {
    ["probe_failed", "deadline", "move_failed"]
        .iter()
        .filter_map(|code| report.refused.get(*code))
        .sum()
}

/// Count why a directory move failed, by `<step>.<cause>`: in the report,
/// under the attachment `checkout_strip_move_failures` and as the phase
/// counter `checkout_strip_move_failed_<step>_<cause>` (fixed names, never a
/// path or an id). `move_failed` is counted separately and unchanged.
pub(super) fn note_move_failure(
    report: &mut CheckoutStripReport,
    failure: &crate::checkout_trash::StripMoveFailure,
) {
    let key = failure.key();
    *report.move_failed_causes.entry(key.clone()).or_default() += 1;
    crate::phase_telemetry::add(failure.counter(), Duration::ZERO);
    crate::phase_telemetry::add_keyed(MOVE_FAILURES_ATTACHMENT, &key, Duration::ZERO);
}

pub(super) fn note_refusal(report: &mut CheckoutStripReport, code: &'static str) {
    *report.refused.entry(code.to_string()).or_default() += 1;
    crate::phase_telemetry::add(refused_counter(code), Duration::ZERO);
}
