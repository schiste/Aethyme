//! The time budget and grant of a landed proof.

use super::*;

/// Grant `session_id` the rest of the lane's share until the guard drops.
pub(crate) fn long_proof_grant(session_id: i64) -> LongProofGrant {
    crate::phase_telemetry::add(
        "landed_proof_long_budget_granted",
        std::time::Duration::ZERO,
    );
    LongProofGrant(LONG_PROOF_GRANT.with(|cell| cell.replace(Some(session_id))))
}

/// Install a base per-session budget for this test thread until the guard
/// drops: for `session_id` only, or for every session with `None`.
#[cfg(test)]
pub(crate) fn landed_proof_session_budget_for_test(
    session_id: Option<i64>,
    budget: std::time::Duration,
) -> LandedProofSessionBudgetRestore {
    LandedProofSessionBudgetRestore(
        LANDED_PROOF_SESSION_BUDGET_FOR_TEST.with(|cell| cell.replace(Some((session_id, budget)))),
    )
}

/// The base per-session budget for `session_id`.
#[cfg(not(test))]
pub(super) fn landed_proof_base_budget(_session_id: i64) -> std::time::Duration {
    LANDED_PROOF_SESSION_BUDGET
}

/// The base per-session budget for `session_id`, or the test override.
#[cfg(test)]
pub(super) fn landed_proof_base_budget(session_id: i64) -> std::time::Duration {
    match LANDED_PROOF_SESSION_BUDGET_FOR_TEST.with(std::cell::Cell::get) {
        Some((only, budget)) if only.is_none_or(|only| only == session_id) => budget,
        _ => LANDED_PROOF_SESSION_BUDGET,
    }
}

/// `base` doubled once per consecutive `proof_timed_out`.
pub(crate) fn doubled_proof_budget(base: std::time::Duration, streak: u32) -> std::time::Duration {
    base.saturating_mul(1_u32 << streak.min(LANDED_PROOF_MAX_DOUBLINGS))
}

/// The phase counter one timeout streak of `streak` adds.
pub(super) const fn proof_timeout_streak_counter(streak: u32) -> &'static str {
    match streak {
        0 | 1 => "landed_proof_timeout_streak_1",
        2 => "landed_proof_timeout_streak_2",
        3 | 4 => "landed_proof_timeout_streak_3_4",
        _ => "landed_proof_timeout_streak_5_plus",
    }
}
