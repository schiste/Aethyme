//! Whether a measurement request is running, due or awaited.

use super::*;

impl SharedCacheMeasurementRequest {
    /// Whether this request is likely to produce a result soon: no failed
    /// walks, no long back-off, and not waiting for hours.
    pub(super) fn expected_soon(&self, now: i64) -> bool {
        self.consecutive_failures == 0
            && self.unanswered_deadlines == 0
            && self
                .retry_after_ms
                .is_none_or(|retry| retry <= now.saturating_add(PENDING_TRUST_MAX_RETRY_MS))
            && now.saturating_sub(self.queued_at_ms) <= PENDING_TRUST_MAX_AGE_MS
    }

    /// Whether a live worker is walking for it now.
    pub(super) fn running(&self, now: i64) -> bool {
        let Some(since) = self.running_since_ms else {
            return false;
        };
        let deadline_ms = i64::try_from(MAX_WALK_DURATION.as_millis()).unwrap_or(i64::MAX);
        let fresh = now.saturating_sub(since) < deadline_ms.saturating_add(RUNNING_STALE_SLACK_MS);
        fresh
            && self
                .running_pid
                .is_none_or(|pid| crate::blockers::process_alive(i64::from(pid)))
    }

    pub(super) fn due(&self, now: i64) -> bool {
        !self.running(now)
            && self
                .retry_after_ms
                .is_none_or(|after| !still_waiting(after, now))
    }
}

/// Whether a wait until `until` is still on. One that would last longer than
/// the longest there is was written under a clock far ahead: it is over.
pub(super) fn still_waiting(until: i64, now: i64) -> bool {
    until > now && until <= now.saturating_add(MAX_RETRY_AFTER_MS + CLOCK_STEP_SLACK_MS)
}
