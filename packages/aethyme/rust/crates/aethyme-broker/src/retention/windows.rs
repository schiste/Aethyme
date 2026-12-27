//! Retention windows derived from the policy.

use super::*;

impl RetentionPolicy {
    /// The no-work window in milliseconds: never longer than the abandonment
    /// window, and `0` (disabled) when either is zero.
    pub(crate) fn no_work_abandonment_window_ms(&self) -> i64 {
        if self.session_abandoned_after_hours == 0 {
            return 0;
        }
        i64::from(
            self.session_no_work_abandoned_after_hours
                .min(self.session_abandoned_after_hours),
        )
        .saturating_mul(3_600_000)
    }

    /// State-only close retains a checkout for inspection. Both reviewed GC
    /// and unattended removal must honor that same window; explicit cleanup
    /// remains an operator decision. Missing close times use the row update
    /// time, and future timestamps conservatively remain within the window.
    /// Compact archives preserve recovery for at least 15 days and never
    /// for less than the configured full-checkout grace. The duration is
    /// copied into each archive so a later policy reduction cannot shorten
    /// already-promised recovery.
    pub(crate) fn compact_archive_minimum_retention_ms(&self) -> u64 {
        MIN_RECOVERY_ARCHIVE_RETENTION_MS
            .max(u64::from(self.closed_worktree_grace_hours).saturating_mul(60 * 60 * 1_000))
    }

    pub(crate) fn closed_worktree_in_grace(
        &self,
        session: &crate::Session,
        evaluated_at_ms: i64,
    ) -> bool {
        self.closed_worktree_grace_hours > 0
            && session.cleanup_state == crate::SessionCleanupState::Closed
            && session.cleanup_completed_at.is_none()
            && evaluated_at_ms.saturating_sub(session.closed_at.unwrap_or(session.updated_at))
                < i64::from(self.closed_worktree_grace_hours).saturating_mul(3_600_000)
    }
}
