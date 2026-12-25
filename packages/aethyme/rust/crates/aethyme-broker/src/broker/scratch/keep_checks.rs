//! Which keeps are refusals, and their counters.

use super::*;

/// The phase counter of one keep, by reason.
pub(super) fn kept_counter(code: &str) -> &'static str {
    match code {
        "session_unknown" => "session_scratch_kept_session_unknown",
        "process_using_scratch" => "session_scratch_kept_process_using_scratch",
        "process_use_unknown" => "session_scratch_kept_process_use_unknown",
        "lifecycle_busy" => "session_scratch_kept_lifecycle_busy",
        "changed" => "session_scratch_kept_changed",
        "not_a_recorded_scratch" => "session_scratch_kept_not_a_recorded_scratch",
        "not_a_real_directory" => "session_scratch_kept_not_a_real_directory",
        "foreign_container" => "session_scratch_kept_foreign_container",
        "identity_changed" => "session_scratch_kept_identity_changed",
        "crosses_device" => "session_scratch_kept_crosses_device",
        "move_failed" => "session_scratch_kept_move_failed",
        "pool_unavailable" => "session_scratch_kept_pool_unavailable",
        _ => "session_scratch_kept_other",
    }
}

/// Keeps that no retry lifts by itself: the directory is not the one
/// recorded (or could not be re-identified after a remount).
pub(super) fn is_refusal_keep(code: &str) -> bool {
    matches!(
        code,
        "not_a_recorded_scratch"
            | "not_a_real_directory"
            | "foreign_container"
            | "identity_changed"
            | "crosses_device"
    )
}
