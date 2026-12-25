//! Counting the looks taken at a worktree and those avoided.

use super::*;

/// Record one look: `look` names the lane and the look (a fixed set).
pub(crate) fn note_look(look: &str, elapsed: Duration, timed_out: bool) {
    crate::phase_telemetry::add_keyed("worktree_activity_look", look, elapsed);
    if timed_out {
        crate::phase_telemetry::add_keyed("worktree_activity_look_timed_out", look, elapsed);
    }
}

/// Record a first look whose probe did not run because `reason`, a cheaper
/// check, already kept the session.
pub(crate) fn note_look_avoided(look: &str, reason: &str) {
    count_look(
        "worktree_activity_look_avoided",
        &format!("{look}.{reason}"),
    );
}

pub(super) fn count_look(name: &'static str, look: &str) {
    crate::phase_telemetry::add_keyed(name, look, Duration::ZERO);
}

/// Record that the Git index or HEAD alone decided a look.
pub(crate) fn note_index_head_decides(look: &str) {
    count_look("worktree_activity_index_head_decides", look);
}
