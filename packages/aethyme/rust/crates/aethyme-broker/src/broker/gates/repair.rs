//! Repairing a session from a submission plan.

use super::*;

impl Broker {
    pub fn repair(&mut self, session_id: i64) -> Result<RepairReport, BrokerOpError> {
        let session = self.store.session(session_id)?;
        let worktree_path = session.worktree_path.clone();
        let checkout = GitRepo::discover(Path::new(&worktree_path))?;
        let (source, base) = self.repair_target(session_id)?;
        if source == RepairSource::None {
            return Err(BrokerOpError::RepairNotApplicable { id: session_id });
        }
        let plan_base = match base.as_deref() {
            Some(base) => base.to_string(),
            None => self.integration_head()?.1,
        };
        checkout.fetch_local_commit(&plan_base)?;
        let session_head = checkout.head_commit()?;
        let submission_plan = self.build_submission_plan(&session, &session_head, &plan_base)?;
        let pending_commits = submission_plan.pending_owned_commit_ids();
        let action = if let Some(base) = base.as_deref() {
            let dirty = checkout.dirty_paths()?;
            if !dirty.is_empty() {
                return Err(BrokerOpError::DirtyWorktree {
                    id: session_id,
                    reason: format!(
                        "worktree has uncommitted changes; commit through the managed pre-commit lane before repair, e.g. {}",
                        dirty.first().map(String::as_str).unwrap_or("-")
                    ),
                });
            }
            let repair_upstream =
                submission_plan
                    .automatic_repair_upstream()
                    .map_err(|reason| {
                        self.unsafe_repair_plan_error(
                            &session,
                            &submission_plan,
                            &session_head,
                            base,
                            reason,
                        )
                    })?;
            if let Some(repair_upstream) = repair_upstream {
                let upstream_is_integrated_session_commit = submission_plan.commits.iter().any(
                    |commit| {
                        commit.commit == repair_upstream
                            && commit.ownership
                                == crate::SubmissionCommitOwnership::SessionOwned
                            && matches!(
                                commit.integration_state,
                                crate::SubmissionIntegrationState::AlreadyIntegratedByAncestry
                                    | crate::SubmissionIntegrationState::AlreadyIntegratedByStablePatchIdentity
                            )
                    },
                );
                let upstream_is_accepted_checkpoint = session.accepted_session_head.as_deref()
                    == Some(repair_upstream.as_str())
                    && session.accepted_integration_commit.as_deref().is_some_and(
                        |accepted_integration| checkout.is_ancestor(accepted_integration, base),
                    );
                if !checkout.is_ancestor(&repair_upstream, base)
                    && !upstream_is_integrated_session_commit
                    && !upstream_is_accepted_checkpoint
                {
                    return Err(self.unsafe_repair_plan_error(
                        &session,
                        &submission_plan,
                        &session_head,
                        base,
                        format!(
                            "target integration {base} does not contain replay boundary {repair_upstream}, and SubmissionPlan does not prove that boundary already integrated"
                        ),
                    ));
                }
                checkout
                    .rebase_onto_range(base, &repair_upstream)
                    .map_err(|err| BrokerOpError::RepairRebaseFailed {
                        id: session_id,
                        base: base.to_string(),
                        message: err.to_string(),
                    })?;
                // This is the target below the replayed pending suffix, never
                // the pending tip itself. Submission provenance may use it
                // only when the older accepted session checkpoint was
                // necessarily rewritten by this broker-controlled repair.
                self.store.set_session_diff_base(session_id, base)?;
                let _ = std::fs::remove_file(
                    Path::new(&worktree_path).join(crate::ACTION_REQUIRED_RELPATH),
                );
                RepairAction::Rebased
            } else {
                RepairAction::None
            }
        } else {
            RepairAction::None
        };

        self.refresh_leases()?;
        let affected_gates = self
            .affected_gates(session_id)?
            .into_iter()
            .map(|(gate, triggered_by)| RepairGateSelection { gate, triggered_by })
            .collect();
        Ok(RepairReport {
            session_id,
            worktree_path,
            source,
            action,
            base,
            pending_commits,
            submission_plan,
            leases_refreshed: true,
            affected_gates,
            next_command: format!("aethyme broker submit --session {session_id}"),
        })
    }

    pub(in super::super) fn unsafe_repair_plan_error(
        &self,
        session: &Session,
        plan: &crate::SubmissionPlan,
        session_head: &str,
        target: &str,
        reason: String,
    ) -> BrokerOpError {
        let commits = plan.preservation_commit_ids();
        let preserve_branch = format!(
            "aethyme/preserve-session-{}-{}",
            session.id,
            &session_head[..12.min(session_head.len())]
        );
        let commits_text = if commits.is_empty() {
            format!("  - {session_head} (ownership ambiguous; preserve the complete session tip)")
        } else {
            commits
                .iter()
                .map(|commit| format!("  - {commit}"))
                .collect::<Vec<_>>()
                .join("\n")
        };
        let cherry_pick = if commits.is_empty() {
            format!("git log --reverse --oneline {target}..{preserve_branch}")
        } else {
            format!("git cherry-pick {}", commits.join(" "))
        };
        let guidance = [
            format!("  1. git branch {preserve_branch} {session_head}"),
            format!("  2. git reset --hard {target}"),
            format!(
                "  3. aethyme broker start --reuse --sync-integration --task \"continue preserved session {}\" --short-name \"Continue\"",
                session.id
            ),
            format!("  4. {cherry_pick}"),
            format!("  5. aethyme broker submit --session {}", session.id),
        ]
        .join("\n");
        BrokerOpError::UnsafeRepairPlan {
            id: session.id,
            reason,
            commits: commits_text,
            guidance,
        }
    }

    pub(in super::super) fn repair_target(
        &mut self,
        session_id: i64,
    ) -> Result<(RepairSource, Option<String>), BrokerOpError> {
        let latest = self
            .store
            .merge_queue()?
            .into_iter()
            .rfind(|entry| entry.session_id == session_id);
        if let Some(entry) = latest
            && entry.status == MergeStatus::Conflict
        {
            let base = details_string_value(entry.details_json.as_deref(), "base")
                .unwrap_or(entry.base_commit);
            return Ok((RepairSource::LatestSubmitConflict, Some(base)));
        }

        self.refresh_leases()?;
        if self
            .promoted_conflicts()?
            .iter()
            .any(|conflict| conflict.session_id == session_id)
        {
            let (_branch, head) = self.integration_head()?;
            return Ok((RepairSource::PromotedConflict, Some(head)));
        }

        Ok((RepairSource::None, None))
    }
}
