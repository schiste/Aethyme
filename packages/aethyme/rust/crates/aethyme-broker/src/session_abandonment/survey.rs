//! Applying the decision to the recorded sessions.

use super::*;

/// Judge every observed session, preserving input order.
pub fn survey(
    activities: &[SessionActivity],
    now_ms: i64,
    window_ms: i64,
) -> Vec<AbandonmentDecision> {
    activities
        .iter()
        .map(|activity| AbandonmentDecision {
            session_id: activity.session_id,
            verdict: decide(activity, now_ms, window_ms),
        })
        .collect()
}

/// The session ids whose agents the broker may treat as gone.
pub fn abandoned(activities: &[SessionActivity], now_ms: i64, window_ms: i64) -> Vec<i64> {
    survey(activities, now_ms, window_ms)
        .into_iter()
        .filter(|decision| decision.verdict.is_abandoned())
        .map(|decision| decision.session_id)
        .collect()
}
