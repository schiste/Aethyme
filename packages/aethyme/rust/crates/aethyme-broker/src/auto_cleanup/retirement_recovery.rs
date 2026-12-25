//! Retirement for recovery and the rest between session lanes.

use super::*;

impl Broker {
    /// Run one bounded session-retirement page without planning or applying
    /// whole-checkout cleanup. The detached retirement lane uses this while a
    /// closed checkout is still inside its independent cleanup grace period.
    pub(crate) fn retire_abandoned_sessions_for_recovery(
        &mut self,
        deadline: Option<Instant>,
    ) -> Result<AutoCleanupReport, BrokerOpError> {
        let retirement = self.retire_abandoned_sessions(deadline)?;
        let (enabled, config_error) = match AutoCleanupPolicy::load(self.main_root()) {
            Ok(policy) => (policy.auto_remove, None),
            Err(error) => (false, Some(error)),
        };
        let mut report = AutoCleanupReport {
            enabled,
            config_error,
            evaluated_at_ms: now_ms(),
            ..AutoCleanupReport::default()
        };
        report.absorb_landed_retirement(&retirement);
        report.deferred = retirement.deferred;
        report.sessions_retired = retirement.retired;
        report.retirement_deferred_reasons = retirement.reasons;
        // Closed sessions whose checkout is already gone are finished in the
        // same worker, with what is left of the pass.
        if !deadline_expired(deadline) {
            let missing = self.finish_closed_sessions_with_missing_checkout(deadline)?;
            report.missing_checkout_examined = missing.examined;
            report.missing_checkout_finished = missing.finished;
            report.missing_checkout_kept = missing
                .kept
                .into_iter()
                .map(|(code, count)| (code.to_string(), count))
                .collect();
        }
        Ok(report)
    }

    /// The worker's session lane rest, while it lasts. A stamp further away
    /// than one rest was written under another clock and is ignored.
    pub(super) fn session_lane_rest(&self, now: i64) -> Option<SessionLaneRest> {
        self.store_ref()
            .meta_get(SESSION_LANE_REST_KEY)
            .ok()
            .flatten()
            .and_then(|value| serde_json::from_str::<SessionLaneRest>(&value).ok())
            .filter(|rest| {
                rest.until_ms > now && rest.until_ms <= now.saturating_add(SESSION_LANE_REST_MS)
            })
    }
}
