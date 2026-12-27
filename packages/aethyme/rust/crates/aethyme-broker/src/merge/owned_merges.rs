//! Keeping owned merge history through a replay.

use super::*;

impl Broker {
    /// The newest pending owned sync merge whose whole session side (every
    /// commit it reaches that its integration parent does not) is the
    /// session's own work. Replaying it against that integration parent
    /// lands what merging the session branch would, so the commits it covers
    /// are not replayed one by one: their first-parent deltas carry
    /// integration content the sync already merged, which conflicts with, or
    /// silently undoes, integration edits made after the sync.
    ///
    /// A session side that reaches inherited, ambiguous or ancestry-integrated
    /// commits, or patch-integrated commits whose integration copy the merged
    /// parent lacks, keeps the first-parent replay: replaying from the
    /// integration parent would import that work.
    pub(super) fn covering_sync_merge(
        &self,
        plan: &SubmissionPlan,
    ) -> Result<Option<CoveringSyncMerge>, BrokerOpError> {
        if !plan.commits.iter().any(|c| c.parents.len() == 2) {
            return Ok(None);
        }
        let _span = crate::phase_telemetry::span("submission_replay_covering_sync_merge");
        let repo = self.repo_handle();
        if !repo.has_complete_unmodified_history()? {
            return Ok(None);
        }
        let by_id = plan
            .commits
            .iter()
            .map(|commit| (commit.commit.as_str(), commit))
            .collect::<BTreeMap<_, _>>();
        let pending_owned = |commit: &SubmissionCommitProvenance| {
            commit.ownership == SubmissionCommitOwnership::SessionOwned
                && commit.integration_state == SubmissionIntegrationState::Pending
        };
        'merges: for merge in plan
            .commits
            .iter()
            .rev()
            .filter(|commit| commit.parents.len() == 2 && pending_owned(commit))
        {
            let integration_parent = &merge.parents[1];
            if !repo.is_ancestor_checked(integration_parent, &plan.integration_head)? {
                continue;
            }
            let session_side = repo.commits_excluding_oldest(&merge.commit, integration_parent)?;
            for id in &session_side {
                let Some(commit) = by_id.get(id.as_str()) else {
                    continue 'merges;
                };
                // Merges on the session side must themselves be sync merges:
                // any other merge shape stays refused by the ordinary replay.
                let supported_shape = match commit.parents.as_slice() {
                    [_] => true,
                    [_, synced] => repo.is_ancestor_checked(synced, &plan.integration_head)?,
                    _ => false,
                };
                let accounted = match commit.integration_state {
                    SubmissionIntegrationState::Pending => true,
                    SubmissionIntegrationState::AlreadyIntegratedByStablePatchIdentity => {
                        let mut merged = !commit.matching_integration_commits.is_empty();
                        for copy in &commit.matching_integration_commits {
                            merged =
                                merged && repo.is_ancestor_checked(copy, integration_parent)?;
                        }
                        merged
                    }
                    _ => false,
                };
                let covered = commit.ownership == SubmissionCommitOwnership::SessionOwned
                    && supported_shape
                    && accounted;
                if !covered {
                    continue 'merges;
                }
            }
            return Ok(Some(CoveringSyncMerge {
                merge: merge.commit.clone(),
                integration_parent: integration_parent.clone(),
                session_side: session_side.into_iter().collect(),
            }));
        }
        Ok(None)
    }

    /// Retain a merge DAG only when its entire exclusive history is owned,
    /// pending, and based on the exact current integration. First-parent
    /// patch replay cannot preserve a merge's conflict-resolution edits.
    /// Missing, rewritten, inherited or patch-equivalent provenance keeps
    /// using the existing replay/refusal path instead of importing history.
    pub(super) fn can_preserve_owned_merge_history(
        &self,
        plan: &SubmissionPlan,
    ) -> Result<bool, BrokerOpError> {
        if !plan.commits.iter().any(|c| c.parents.len() == 2) {
            return Ok(false);
        }
        let repo = self.repo_handle();
        let Some(baseline) = plan.recorded_baseline.as_deref() else {
            return Ok(false);
        };
        if !plan.safe
            || !repo.has_complete_unmodified_history()?
            || !repo.is_ancestor_checked(baseline, &plan.integration_head)?
            || !repo.is_ancestor_checked(baseline, &plan.session_head)?
            || !repo.is_ancestor_checked(&plan.integration_head, &plan.session_head)?
        {
            return Ok(false);
        }
        let carried = repo
            .commits_excluding_oldest(&plan.session_head, &plan.integration_head)?
            .into_iter()
            .collect::<BTreeSet<_>>();
        let pending = plan.pending_owned_commit_ids();
        if carried.is_empty()
            || pending.len() != carried.len()
            || pending.into_iter().collect::<BTreeSet<_>>() != carried
        {
            return Ok(false);
        }
        let mut has_merge = false;
        for commit in plan.commits.iter().filter(|c| carried.contains(&c.commit)) {
            let parents = repo.commit_parents(&commit.commit)?;
            if parents != commit.parents || !(1..=2).contains(&parents.len()) {
                return Ok(false);
            }
            has_merge |= parents.len() == 2;
        }
        Ok(has_merge)
    }
}

pub(super) fn submission_planning_failure_class(error: &BrokerOpError) -> &'static str {
    match error {
        BrokerOpError::UnsafeSubmissionPlan { .. } => "unsafe_provenance",
        BrokerOpError::UnsupportedSubmissionCommit { .. } => "unsupported_commit_shape",
        _ => "planning_error",
    }
}
