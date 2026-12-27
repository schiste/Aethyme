//! Simulating one queue entry, with the one rebuild of its plan.

use super::*;

impl Broker {
    /// Simulate (and, when clean, gate) one queue entry against the
    /// CURRENT integration head. Rebinds the entry's base if the branch
    /// moved since submission.
    pub fn simulate_and_gate(&mut self, entry_id: i64) -> Result<SubmitOutcome, BrokerOpError> {
        let session_id = self.store().merge_queue_entry(entry_id)?.session_id;
        let _submission = self.submission_guard(session_id)?;
        // Re-read under the guard. A newer head may have superseded the
        // requested entry between the first read and acquisition.
        let entry = self.store().merge_queue_entry(entry_id)?;
        if entry.session_id != session_id
            || matches!(
                entry.status,
                MergeStatus::Superseded | MergeStatus::Promoted | MergeStatus::ExternallyLanded
            )
        {
            return Err(BrokerOpError::UnsafeSubmissionPlan {
                session_id,
                reason: format!("queue entry {entry_id} is no longer available for simulation"),
            });
        }
        let pre_refresh = self.integration_tip();
        self.simulate_and_gate_with_policy(
            entry_id,
            crate::gates::CachePolicy::Use,
            pre_refresh,
            None,
            None,
            None,
        )
    }

    pub(super) fn simulate_and_gate_with_policy(
        &mut self,
        entry_id: i64,
        cache_policy: crate::gates::CachePolicy,
        pre_refresh: Option<String>,
        progress: Option<&crate::submit_progress::SubmitProgress>,
        prepared_plan: Option<PreparedSubmissionReuse>,
        coordinator: Option<i64>,
    ) -> Result<SubmitOutcome, BrokerOpError> {
        // #42: `pre_refresh` is where the integration branch stood BEFORE the
        // follows-main refresh, read by the caller before its first refresh.
        // Gate selection must diff against this —
        // for a main-checkout session the refresh fast-forwards the base
        // onto the session's own commits, and diffing against the
        // refreshed base yields an empty set (the observed `gates:[]`
        // vacuous verify). Diffing against the pre-refresh head selects
        // gates for the work actually being accepted; for worktree
        // sessions the two are equal (or the pre-refresh diff is a safe
        // superset when integration lagged main).
        let verification = self.submission_base()?;
        // The follows-main refresh only concerns integration. Verified against
        // the default branch, the base is the base: nothing was refreshed.
        let pre_refresh =
            pre_refresh.filter(|_| verification.source == VERIFIED_AGAINST_INTEGRATION);
        let base = verification.commit.clone();
        let mut outcome = self.simulate_and_gate_against(
            entry_id,
            cache_policy,
            SimulationBase { base, pre_refresh },
            progress,
            prepared_plan,
            coordinator.filter(|_| verification.source == VERIFIED_AGAINST_UPSTREAM),
        )?;
        outcome.verified_against = Some(verification);
        Ok(outcome)
    }

    /// Build or reuse the plan, replay it onto `base`, and capture the paths
    /// it changes and the base tree: everything the gates will judge.
    pub(super) fn plan_and_replay(
        &self,
        prepared_plan: Option<PreparedSubmissionPlan>,
        entry: &MergeQueueEntry,
        session: &crate::types::Session,
        base: &str,
    ) -> Result<(SubmissionPlan, SubmissionReplay, String), BrokerOpError> {
        let offered = prepared_plan.is_some();
        let rebuilt = std::cell::Cell::new(false);
        let mut submission_plan = build_or_reuse_submission_plan(
            self.repo_handle(),
            prepared_plan,
            entry,
            session,
            &entry.head_commit,
            base,
            || {
                rebuilt.set(true);
                self.build_submission_plan(session, &entry.head_commit, base)
            },
        )?;
        if offered {
            crate::phase_telemetry::add(
                if rebuilt.get() {
                    PLAN_REUSE_INPUTS_MOVED
                } else {
                    PLAN_REUSE_REUSED
                },
                std::time::Duration::ZERO,
            );
        }
        let simulation = self.replay_submission_plan(&submission_plan)?;
        if simulation.conflicts.is_empty() {
            submission_plan.merged_tree_paths =
                self.repo_handle().changed_between(base, &simulation.tree)?;
        }
        let base_tree = self.repo_handle().commit_tree_id(base)?;
        Ok((submission_plan, simulation, base_tree))
    }

    /// The one rebuild: read the view afresh, build and replay under it, and
    /// prove it unchanged afterwards. Anything short of that refuses, naming
    /// both causes; there is no further retry.
    pub(super) fn replay_once_more(
        &self,
        main_root: &Path,
        entry: &MergeQueueEntry,
        session: &crate::types::Session,
        base: &str,
        first_cause: &'static str,
    ) -> Result<(SubmissionPlan, SubmissionReplay, String), BrokerOpError> {
        let refuse = |cause: &'static str| {
            crate::phase_telemetry::add(REPLAY_VIEW_REFUSED, std::time::Duration::ZERO);
            BrokerOpError::SubmissionHistoryViewMoved {
                session_id: entry.session_id,
                first_cause,
                cause,
            }
        };
        let snapshot = match self.read_consumer_history_view(main_root) {
            HistoryViewRead::Read(snapshot) => snapshot,
            HistoryViewRead::NotApplicable(cause) | HistoryViewRead::Unavailable(cause) => {
                return Err(refuse(cause));
            }
        };
        let replayed = self.plan_and_replay(None, entry, session, base)?;
        #[cfg(test)]
        self.observe_submission_plan_test_phase(
            crate::broker::SubmissionPlanTestPhase::RebuildBaseTreeCaptured,
        );
        match validate_submission_history_view(
            main_root,
            self.repo_handle(),
            self.store_ref(),
            &snapshot,
        ) {
            Ok(()) => {
                crate::phase_telemetry::add(REPLAY_VIEW_REBUILT, std::time::Duration::ZERO);
                Ok(replayed)
            }
            Err(cause) => Err(refuse(cause)),
        }
    }
}
