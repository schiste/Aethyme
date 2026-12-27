//! The plan built before a queue entry exists.

use super::*;

impl Broker {
    #[cfg(test)]
    pub(super) fn observe_submission_plan_test_phase(
        &self,
        phase: crate::broker::SubmissionPlanTestPhase,
    ) {
        if let Some(observer) = &self.submission_plan_test_observer {
            observer(phase);
        }
    }

    /// Build the exact plan used by submission before creating a queue entry
    /// or running gates. Verify-only repositories use the same fetched-default
    /// base as submit, while the plan remains read-only when falling back to
    /// the integration branch. Replaying patches can create unreachable Git
    /// objects, but this operation changes neither refs nor worktrees.
    pub fn submission_plan(&mut self, session_id: i64) -> Result<SubmissionPlan, BrokerOpError> {
        let session = self.store().session(session_id)?;
        let checkout = GitRepo::discover(Path::new(&session.worktree_path))?;
        let session_head = checkout.head_commit()?;
        let base = match (
            self.upstream_verification_base(),
            self.integration_ahead_of_local_default(),
        ) {
            (Some(base), _) => base,
            (None, Some(ahead)) => ahead.verification_base(),
            (None, None) => {
                let (reference, commit) = self.integration_head_snapshot()?;
                VerificationBase {
                    source: VERIFIED_AGAINST_INTEGRATION,
                    reference,
                    commit,
                    fallback_reason: Some(VERIFY_ONLY_FALLBACK_REASON.to_string()),
                }
            }
        };
        let mut plan = self.build_submission_plan(&session, &session_head, &base.commit)?;
        let replay = self.replay_submission_plan(&plan)?;
        if replay.conflicts.is_empty() {
            plan.merged_tree_paths = self
                .repo_handle()
                .changed_between(&base.commit, &replay.tree)?;
        }
        Ok(plan)
    }

    pub(crate) fn validate_submission_plan(
        &self,
        plan: &SubmissionPlan,
    ) -> Result<(), BrokerOpError> {
        self.replay_submission_plan(plan).map(|_| ())
    }
}
