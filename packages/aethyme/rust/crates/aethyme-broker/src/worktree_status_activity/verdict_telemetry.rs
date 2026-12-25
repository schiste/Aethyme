//! Recording how probe verdicts came out.

use super::*;

/// Record that only the probe's newer file kept the session: told apart by
/// whether the probe examined every changed path or stopped at its cap.
pub(super) fn note_probe_changed_verdict(look: &str, complete: bool) {
    count_look(
        if complete {
            "worktree_activity_probe_changed_verdict"
        } else {
            "worktree_activity_capped_probe_changed_verdict"
        },
        look,
    );
}

/// Record a probe whose newest file outranks the index, HEAD and `floor_ms`:
/// an upper bound on the looks where the probe can have mattered to anything.
fn note_probe_newest(look: &str, activity: &WorktreeActivity, floor_ms: i64) {
    if activity
        .status
        .newest_ms
        .is_some_and(|changed| changed > activity.metadata_ms.max(floor_ms))
    {
        count_look("worktree_activity_probe_newest", look);
    }
}

/// Record what decided a look that asks whether a session is recent:
/// `recent` judges a time, `session_ms` is the session's recorded activity
/// and `other_ms` the newest evidence from elsewhere (that included).
pub(crate) fn note_recent_verdict(
    look: &str,
    activity: &WorktreeActivity,
    session_ms: i64,
    other_ms: i64,
    recent: impl Fn(i64) -> bool,
) {
    // Against the evidence every reader shares: whether a holder moved on is
    // judged without the hook's or the merge's time, so a probe newer than
    // the session's own activity alone can matter there.
    note_probe_newest(look, activity, session_ms);
    // The session's own age already decides: no evidence does.
    if recent(0) {
        return;
    }
    if recent(activity.metadata_ms) {
        note_index_head_decides(look);
    } else if !recent(activity.metadata_ms.max(other_ms))
        && recent(activity.newest_ms().max(other_ms))
    {
        note_probe_changed_verdict(look, activity.status.complete);
    }
}

/// Record what decided the last look, which keeps the session when the newest
/// time differs from the `claimed` look's (asked only while HEAD is the same).
pub(crate) fn note_close_verdict(look: &str, claimed: &WorktreeActivity, now: &WorktreeActivity) {
    note_probe_newest(look, now, 0);
    if now.newest_ms() == claimed.newest_ms() {
        return;
    }
    if now.metadata_ms > claimed.newest_ms()
        || (now.metadata_ms != claimed.metadata_ms
            && now.status.newest_ms == claimed.status.newest_ms)
    {
        note_index_head_decides(look);
    } else if now.status.complete && claimed.status.complete {
        note_probe_changed_verdict(look, true);
    } else {
        // The two probes did not answer alike (one timed out, failed or
        // stopped at its cap): not necessarily a change in the checkout.
        count_look("worktree_activity_probe_answer_differs", look);
    }
}
