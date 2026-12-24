//! Memo keys and counters of the landed search and proof.

use super::*;

/// The checkout's HEAD commit, or `None` when it cannot be read.
pub(super) fn current_checkout_head(worktree: &std::path::Path) -> Option<String> {
    crate::git::GitRepo::discover(worktree)
        .ok()?
        .head_commit()
        .ok()
}

/// Meta key holding `"<head> <default-branch tip>"` for the last HEAD the
/// landing search found unlanded, so the search is not repeated every lap
/// until either moves.
pub(super) fn landed_search_memo_key(session_id: i64) -> String {
    format!("landed_lane.not_landed.{session_id}")
}

/// Why the landing-search memo did not answer: `landed_search_memo_miss_`
/// `no_record` (nothing remembered), `head_changed` (the session head moved),
/// `tip_changed` (same head, the default-branch tip moved) or `other` (a
/// remembered value that matches neither, which should not happen).
pub(super) fn landed_search_memo_miss_counter(
    recorded: Option<&str>,
    head: &str,
    upstream: &str,
) -> &'static str {
    let Some(recorded) = recorded else {
        return "landed_search_memo_miss_no_record";
    };
    let mut parts = recorded.split(' ');
    match (parts.next(), parts.next()) {
        (Some(recorded_head), _) if recorded_head != head => "landed_search_memo_miss_head_changed",
        (_, Some(recorded_tip)) if recorded_tip != upstream => {
            "landed_search_memo_miss_tip_changed"
        }
        _ => "landed_search_memo_miss_other",
    }
}

/// Meta key holding `"<head> <default-branch tip> <evidence>"` for the last
/// HEAD the landing search proved landed, so a later lap answers with one
/// ancestry check of the recorded tip instead of searching again.
pub(super) fn landed_proof_memo_key(session_id: i64) -> String {
    format!("landed_lane.landed.{session_id}")
}
