//! Quiet periods and deadlines of the close lanes.

use super::*;

/// How long a `starting`/`running` receipt must have been quiet before a
/// keep decision may ignore it: at least 24 h (the idle strip's artifact max
/// age), and never less than the guarded-exec timeout.
pub(super) fn stale_receipt_quiet_ms(artifact_max_age_ms: Option<i64>) -> i64 {
    const DAY_MS: i64 = 24 * 3_600_000;
    let timeout_ms =
        i64::try_from(crate::inline_exec_supervisor::DEFAULT_GUARDED_EXEC_TIMEOUT.as_millis())
            .unwrap_or(i64::MAX);
    DAY_MS.max(artifact_max_age_ms.unwrap_or(0)).max(timeout_ms)
}

/// Whether a session's quiet receipts may be left out of its keep decision
/// at all: not when a recorded session pid is alive. That pid is usually NULL
/// for agent-held sessions, so this is a narrow extra guard, not the proof;
/// the quiet period and each lane's artifact-use and process-use checks are
/// (see [`Broker::session_operations_unresolved_ignoring_dead_receipts`]).
pub(super) fn stale_receipt_keep_ignorable(session_pid: Option<i64>) -> bool {
    !session_pid.is_some_and(crate::broker::session_pid_alive)
}

/// The session deadline of one judgement: the earlier of the pass deadline
/// and `budget` from now; unbudgeted callers stay unbounded.
pub(super) fn session_deadline_within(
    pass: Option<std::time::Instant>,
    budget: std::time::Duration,
) -> Option<std::time::Instant> {
    pass.map(|pass| {
        std::time::Instant::now()
            .checked_add(budget)
            .map_or(pass, |end| pass.min(end))
    })
}

/// The decline of a listing that failed: the pass ran out
/// (`budget_exhausted`), only this session's budget did (`proof_timed_out`),
/// or neither (`otherwise`).
pub(super) fn stopped_listing_decline(
    pass: Option<std::time::Instant>,
    session: Option<std::time::Instant>,
    otherwise: LandedSessionDecline,
) -> LandedSessionDecline {
    let now = std::time::Instant::now();
    if pass.is_some_and(|pass| now >= pass) {
        LandedSessionDecline::BudgetExhausted
    } else if session.is_some_and(|session| now >= session) {
        LandedSessionDecline::ProofTimedOut
    } else {
        otherwise
    }
}
