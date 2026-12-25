//! Deciding whether a session has been abandoned.

use super::*;

/// Decide whether a single session's agent should be treated as gone.
///
/// A live agent is never abandoned regardless of how long it has been quiet:
/// an agent thinking for three hours is not an agent that left, and taking
/// its worktree would destroy work in progress. That check comes first for
/// exactly that reason.
pub fn decide(activity: &SessionActivity, now_ms: i64, window_ms: i64) -> AbandonmentVerdict {
    if activity.closed {
        return AbandonmentVerdict::AlreadyClosed;
    }
    if activity.agent_alive == Some(true) {
        return AbandonmentVerdict::AgentAlive;
    }
    // A window of zero disables the lane outright. It is the documented way
    // for a repository to keep the old unbounded-hold behaviour, so it must
    // never be read as "abandon immediately".
    if window_ms <= 0 {
        return AbandonmentVerdict::Waiting {
            remaining_ms: i64::MAX,
        };
    }
    let last_seen = activity.last_activity_at.max(activity.created_at);
    let idle_ms = now_ms.saturating_sub(last_seen);
    // A clock that runs backwards (a restored snapshot, a corrected system
    // clock) yields a negative idle time. Treating that as "very idle" would
    // reap live sessions, so it counts as inside the window.
    if idle_ms >= window_ms {
        AbandonmentVerdict::Abandoned { idle_ms }
    } else {
        AbandonmentVerdict::Waiting {
            remaining_ms: window_ms.saturating_sub(idle_ms),
        }
    }
}
