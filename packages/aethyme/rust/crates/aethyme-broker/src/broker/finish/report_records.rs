//! Completing and recording a finish report.

use super::*;

impl Broker {
    pub(in super::super) fn finalize_finish_report(&self, report: &mut FinishReport) {
        report.pending_work = FinishPendingWork {
            present: !report.dirty_paths.is_empty() || report.unsubmitted_commits > 0,
            dirty_path_count: report.dirty_paths.len(),
            unsubmitted_commits: report.unsubmitted_commits,
            worktree_missing: report.pending_work.worktree_missing,
        };
        report.recommended_next_action = if report.cleanup.attempted && !report.cleanup.completed {
            report.cleanup.recovery_action.clone()
        } else {
            report.next_commands.first().cloned().or_else(|| {
                (report.delivery.published && !report.cleanup_safe)
                    .then(|| "aethyme broker status".into())
            })
        };
    }

    pub(in super::super) fn persist_finish_report(
        &mut self,
        report: &FinishReport,
        checkout_cleanup_request: Option<CheckoutCleanupRequestPolicy>,
    ) -> Result<(), BrokerOpError> {
        let payload = crate::events::session_finished_payload(report);
        self.store.finish_session_with_cleanup_request(
            report.session_id,
            &payload,
            checkout_cleanup_request.map(|request| request.grace_hours),
            checkout_cleanup_request.is_some_and(|request| request.compact_checkout),
        )?;
        Ok(())
    }

    /// Policy for a durable post-close checkout request. `None` means the
    /// caller must not create an automatic-removal obligation.
    pub(in super::super) fn checkout_cleanup_request_policy(
        &self,
        session: &Session,
    ) -> Option<CheckoutCleanupRequestPolicy> {
        let retention = crate::load_retention_policy(&self.main_root).ok()?;
        let cleanup = crate::AutoCleanupPolicy::load(&self.main_root).ok()?;
        checkout_cleanup_request_policy_for(session.origin, &retention, cleanup.auto_remove)
    }

    pub(in super::super) fn record_finished_handoff(
        &mut self,
        report: &FinishReport,
    ) -> Result<(), BrokerOpError> {
        let payload = crate::events::session_finished_payload(report);
        self.store
            .record_finished_handoff(report.session_id, &payload)?;
        Ok(())
    }
}
