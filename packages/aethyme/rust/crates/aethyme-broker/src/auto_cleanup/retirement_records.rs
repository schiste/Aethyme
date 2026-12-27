//! Ordering likely-landed sessions and counting what happened.

use super::*;

/// The order of the likely-landed queue: sessions with a merged pull
/// request first, then the rotation after the session last judged, then id.
pub(crate) fn likely_landed_order(
    session_id: i64,
    merged_pull_requests: &std::collections::BTreeSet<i64>,
    after: i64,
) -> (bool, bool, i64) {
    (
        !merged_pull_requests.contains(&session_id),
        session_id <= after,
        session_id,
    )
}

/// Whether the merged-pull-request window applies to `session`: it is
/// enabled, the broker spawned the session and the cached provider data
/// records a merged pull request for it. The close itself proves that every
/// recorded pull request merged and the work landed.
pub(super) fn merged_pull_request_lane(
    session: &Session,
    merged_pull_requests: &std::collections::BTreeSet<i64>,
    follow_ups_on_spawned_checkouts: &std::collections::BTreeSet<i64>,
    merged_window_ms: i64,
) -> bool {
    merged_window_ms > 0
        && (session.origin == SessionOrigin::Spawned
            || follow_ups_on_spawned_checkouts.contains(&session.id))
        && merged_pull_requests.contains(&session.id)
}

impl SessionRetirementSummary {
    pub(super) fn record_holder_evidence(&mut self, evidence: &'static str) {
        *self.closed_by_holder_evidence.entry(evidence).or_default() += 1;
    }

    pub(super) fn record_close(&mut self, reason: &'static str) {
        *self.closed_by_reason.entry(reason).or_default() += 1;
        crate::phase_telemetry::add(
            match reason {
                crate::session_auto_close::CLOSE_REASON_MERGED_PULL_REQUEST => {
                    "sessions_closed_merged_pull_request_landed"
                }
                crate::session_auto_close::CLOSE_REASON_LANDED => "sessions_closed_landed",
                _ => "sessions_closed_abandoned",
            },
            Duration::ZERO,
        );
    }
}
