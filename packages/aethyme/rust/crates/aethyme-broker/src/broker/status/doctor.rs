//! `doctor` and the facts it reports.

use super::*;

impl Broker {
    // ── doctor (operational health) ───────────────────────────────────

    /// Health checks an operator (or CI) can run cheaply: database
    /// integrity, live sessions whose worktree no longer exists, and
    /// orphaned gate pidfiles (whose process group is gone) — the latter
    /// are removed as part of the check.
    pub fn doctor(&mut self) -> Result<DoctorReport, BrokerOpError> {
        self.doctor_inner(false)
    }

    /// Same health checks as [`Self::doctor`], plus an explicit local CLI
    /// reinstall when the running binary is behind this checkout's
    /// integration branch. The repair installs from a detached worktree at
    /// integration, not from the operator's possibly dirty checkout.
    pub fn doctor_with_version_fix(&mut self) -> Result<DoctorReport, BrokerOpError> {
        self.doctor_inner(true)
    }

    /// The `status` leftover-work check, for `doctor`. Reads the integration
    /// ref without [`Self::integration_head`], which may fast-forward it: a
    /// health check moves no refs. A repository with no integration branch
    /// has nothing left over.
    pub(in super::super) fn leftover_integration_work(
        &self,
    ) -> Result<Option<StatusAdvice>, BrokerOpError> {
        let Some(integration_head) = self.integration_tip() else {
            return Ok(None);
        };
        let (baseline_ref, baseline_head) = self.publication_baseline()?;
        leftover_integration_advice(
            &self.repo,
            &integration_head,
            (&baseline_ref, &baseline_head),
            None,
            self.integration_ahead_of_local_default().as_ref(),
        )
    }

    /// Failed broker commands of the last day, for `doctor`.
    pub fn recent_command_failures(
        &self,
        now: i64,
    ) -> Result<Vec<RecentCommandFailure>, BrokerOpError> {
        Ok(self
            .store
            .recent_events_of_kind(
                crate::events::BROKER_COMMAND_FAILED,
                now - RECENT_COMMAND_FAILURE_WINDOW_MS,
                RECENT_COMMAND_FAILURE_LIMIT,
            )?
            .iter()
            .filter_map(recent_command_failure)
            .collect())
    }
}
