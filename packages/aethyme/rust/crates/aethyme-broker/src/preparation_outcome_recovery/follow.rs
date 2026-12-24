//! Following a cache holder and retrying.

use super::*;

/// What a preparation whose `--wait` ran out on a busy shared cache does.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(in super::super) enum FollowDecision {
    /// The holder is another session making progress: keep waiting for it,
    /// printing this line once per wait window.
    Follow { line: String },
    /// Report the conflict.
    GiveUp,
}

/// Keep waiting while the holder of the shared cache reports live progress.
///
/// `--wait 0s` still fails fast, a holder with no fresh progress record (an
/// older broker, a cache sweep, a stalled or dead process) is not followed,
/// and following stops after [`SHARED_CACHE_FOLLOW_MAX`].
pub(in super::super) fn follow_holder_decision(
    wait: Duration,
    followed_for: Duration,
    holder: Option<&PreparationCacheActivity>,
    now_ms: i64,
) -> FollowDecision {
    if wait.is_zero() || followed_for >= SHARED_CACHE_FOLLOW_MAX {
        return FollowDecision::GiveUp;
    }
    let Some(holder) = holder else {
        return FollowDecision::GiveUp;
    };
    let silent_ms = now_ms.saturating_sub(holder.updated_at_ms);
    if silent_ms > STALE_AFTER_MS {
        return FollowDecision::GiveUp;
    }
    let since = holder
        .lease_acquired_at_ms
        .unwrap_or(holder.operation_started_at_ms);
    FollowDecision::Follow {
        line: format!(
            "waiting for session {}'s {} (running {}s, last progress {}s ago); this prepare \
             goes on when it finishes and reuses the filled cache; `--wait 0s` fails fast instead",
            holder.session_id,
            holder.operation.as_str(),
            now_ms.saturating_sub(since).max(0) / 1_000,
            silent_ms.max(0) / 1_000,
        ),
    }
}

/// The structured next step an agent gets when the shared cache stayed busy,
/// so it schedules one retry instead of polling `prepare status`.
pub(in super::super) fn busy_cache_retry_action(
    session_id: i64,
    holder: Option<&PreparationCacheActivity>,
) -> serde_json::Value {
    let (retry_after, holder_session) = match holder {
        Some(holder) => (RETRY_AFTER_HOLDER_WORKING_SECONDS, Some(holder.session_id)),
        None => (RETRY_AFTER_HOLDER_SILENT_SECONDS, None),
    };
    serde_json::json!({
        "kind": "retry_prepare",
        "reason": "shared_cache_busy",
        "retry_after_seconds": retry_after,
        "holder_session_id": holder_session,
        "command": super::super::prepare_command(session_id),
    })
}

/// The structured next step after a step whose outcome could not be
/// confirmed: retry now; steps the run recorded as finished are verified,
/// not run again.
pub(in super::super) fn uncertain_outcome_retry_action(session_id: i64) -> serde_json::Value {
    serde_json::json!({
        "kind": "retry_prepare",
        "reason": "outcome_unconfirmed",
        "retry_after_seconds": 0,
        "command": super::super::prepare_command(session_id),
        "note": "steps the interrupted run recorded as finished are verified against their outputs and not run again",
    })
}

/// How long a `prepare status` reader should wait before reading again, or
/// `None` when nothing is running and the answer will not change by itself.
pub(in super::super) fn status_retry_after_seconds(
    state: PreparationState,
    waiting_on_another_session: bool,
) -> Option<u64> {
    if waiting_on_another_session {
        Some(RETRY_AFTER_HOLDER_WORKING_SECONDS)
    } else if state == PreparationState::InProgress {
        Some(RETRY_AFTER_HOLDER_SILENT_SECONDS)
    } else {
        None
    }
}
