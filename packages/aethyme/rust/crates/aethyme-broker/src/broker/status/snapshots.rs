//! Status read from a snapshot.

use super::*;

impl Broker {
    /// Render the same status contract from persisted state and derived
    /// filesystem observations, but never reconcile that state as a side
    /// effect. Used while repository deployment compatibility is degraded.
    pub fn status_snapshot(&self, now_ms: i64) -> Result<StatusView, BrokerOpError> {
        crate::status_reads::with_context(|| self.status_snapshot_with_read_context(now_ms))
    }

    fn status_snapshot_with_read_context(&self, now_ms: i64) -> Result<StatusView, BrokerOpError> {
        let started = std::time::Instant::now();
        let deadline = crate::git::active_git_deadline()
            .unwrap_or_else(|| started + status_inspection_budget());
        let _git_deadline = crate::git::limit_git_until(deadline);
        let overlaps = self.lease_overlaps_snapshot()?;
        let agents = self.agents_snapshot(now_ms)?;
        let branch = PromoteConfig::load(&self.main_root).branch;
        let observed_integration = self.verification_head_snapshot();
        let integration = if std::time::Instant::now() >= deadline {
            (branch, String::new())
        } else {
            observed_integration?
        };
        let mut view = self.build_status(agents, overlaps, integration, now_ms, true)?;
        view.leases_refreshed = false;
        Ok(view)
    }

    /// Routine, read-only variant for degraded CLI reporting.
    pub fn status_current_snapshot(&self, now_ms: i64) -> Result<StatusView, BrokerOpError> {
        crate::status_reads::with_context(|| self.status_current_snapshot_with_read_context(now_ms))
    }

    fn status_current_snapshot_with_read_context(
        &self,
        now_ms: i64,
    ) -> Result<StatusView, BrokerOpError> {
        let started = std::time::Instant::now();
        let deadline = crate::git::active_git_deadline()
            .unwrap_or_else(|| started + status_inspection_budget());
        let _git_deadline = crate::git::limit_git_until(deadline);
        let overlaps = self.lease_overlaps_snapshot()?;
        let agents = self.agents_snapshot(now_ms)?;
        let branch = PromoteConfig::load(&self.main_root).branch;
        let observed_integration = self.verification_head_snapshot();
        let integration = if std::time::Instant::now() >= deadline {
            (branch, String::new())
        } else {
            observed_integration?
        };
        self.build_status(agents, overlaps, integration, now_ms, false)
    }
}
