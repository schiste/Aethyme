//! Judging what a catch-up did.

use super::*;

/// What a catch-up did, judged by the branch head rather than the sync
/// result: a head that moved is applied even when a later step failed, and a
/// failure that left the head alone is a clean failure.
pub(super) fn status_by_head(sync_ok: bool, head_moved: bool) -> &'static str {
    match (sync_ok, head_moved) {
        (_, true) => "applied",
        (true, false) => "current",
        (false, false) => "failed",
    }
}

/// The operation to undo, or why there is none to undo.
pub(super) fn require_catch_up_op(
    op: Option<&crate::session_sync::MarkedJjOp>,
) -> Result<&crate::session_sync::MarkedJjOp, String> {
    op.ok_or_else(|| "the jj operation of the catch-up was not recorded".to_string())
}

pub(super) fn counter(name: &'static str) {
    crate::phase_telemetry::add(name, std::time::Duration::ZERO);
}
