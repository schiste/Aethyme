//! Planning and applying the recovery of a session checkpoint.

use super::*;

impl Broker {
    // ── checkpoint recovery and conflict-scoped repair ────────────────

    /// Recover a blocked session by applying the documented local rebase
    /// path when there is an actionable conflict, then refresh leases and
    /// return the affected gate selection. Does not submit or promote.
    pub fn plan_session_checkpoint_recovery(
        &mut self,
        session_id: i64,
    ) -> Result<SessionCheckpointRecoveryPlan, BrokerOpError> {
        let session = self.store.session(session_id)?;
        let checkout = GitRepo::discover(Path::new(&session.worktree_path))?;
        let session_head = checkout.head_commit()?;
        let integration_branch = crate::PromoteConfig::load(&self.main_root).branch;
        let integration_head = self.integration_tip();
        let old_checkpoint = session.accepted_session_head.clone();
        let preservation_branch = format!(
            "aethyme/recovery/session-{}-{}",
            session_id,
            session_head.get(..12).unwrap_or(&session_head)
        );
        let clean_worktree = !checkout.is_dirty()?;
        let mut refusals = Vec::new();
        let mut refusal_codes = Vec::new();
        if !clean_worktree {
            record_checkpoint_refusal(
                &mut refusals,
                &mut refusal_codes,
                CheckpointRefusalCode::DirtyWorktree,
                "session worktree is dirty; commit through the managed hook before planning recovery",
            );
        }
        let Some(old) = old_checkpoint.as_deref() else {
            record_checkpoint_refusal(
                &mut refusals,
                &mut refusal_codes,
                CheckpointRefusalCode::MissingAcceptedCheckpoint,
                "session has no accepted checkpoint to re-anchor",
            );
            return finish_checkpoint_recovery_plan(SessionCheckpointRecoveryPlan {
                session_id,
                old_checkpoint,
                proposed_checkpoint: integration_head.clone(),
                session_head,
                integration_branch,
                integration_head,
                integration_relation: None,
                ahead_commits: 0,
                behind_commits: 0,
                pending_commits: Vec::new(),
                submission_plan: None,
                preservation_branch,
                clean_worktree,
                safe: false,
                refusals,
                refusal_codes,
                next_actions: Vec::new(),
                digest: String::new(),
            });
        };
        if checkout.resolve_ref(old).is_none() {
            record_checkpoint_refusal(
                &mut refusals,
                &mut refusal_codes,
                CheckpointRefusalCode::MissingAcceptedCheckpointObject,
                format!("accepted checkpoint {old} is missing"),
            );
        } else if checkout.is_ancestor(old, &session_head) {
            record_checkpoint_refusal(
                &mut refusals,
                &mut refusal_codes,
                CheckpointRefusalCode::NoReanchorRequired,
                format!(
                    "accepted checkpoint {old} is still an ancestor of session HEAD; no re-anchor is required"
                ),
            );
        }

        let mut relation = None;
        let mut ahead_commits = 0;
        let mut behind_commits = 0;
        let mut pending_commits = Vec::new();
        let mut submission_plan = None;
        if let Some(integration) = integration_head.as_deref() {
            ahead_commits = checkout.commit_count_between(integration, &session_head)?;
            behind_commits = checkout.commit_count_between(&session_head, integration)?;
            let current_relation = match (ahead_commits, behind_commits) {
                (0, 0) => AdoptIntegrationRelation::Current,
                (0, _) => AdoptIntegrationRelation::Behind,
                (_, 0) => AdoptIntegrationRelation::Ahead,
                _ => AdoptIntegrationRelation::Diverged,
            };
            relation = Some(current_relation);
            if !matches!(
                current_relation,
                AdoptIntegrationRelation::Current | AdoptIntegrationRelation::Ahead
            ) {
                record_checkpoint_refusal(
                    &mut refusals,
                    &mut refusal_codes,
                    CheckpointRefusalCode::IntegrationNotAncestor,
                    format!(
                        "session HEAD is {} relative to {integration_branch}; recovery requires integration to be an ancestor of the session",
                        current_relation.as_str()
                    ),
                );
            }

            match session.accepted_integration_commit.as_deref() {
                Some(accepted_integration)
                    if checkout.resolve_ref(accepted_integration).is_none() =>
                {
                    record_checkpoint_refusal(
                        &mut refusals,
                        &mut refusal_codes,
                        CheckpointRefusalCode::MissingAcceptedIntegrationProof,
                        format!(
                            "recorded accepted integration commit {accepted_integration} is missing"
                        ),
                    );
                }
                Some(accepted_integration)
                    if !checkout.is_ancestor(accepted_integration, integration) =>
                {
                    record_checkpoint_refusal(
                        &mut refusals,
                        &mut refusal_codes,
                        CheckpointRefusalCode::AcceptedIntegrationNotContained,
                        format!(
                            "current integration {integration} does not contain the recorded accepted integration commit {accepted_integration}"
                        ),
                    );
                }
                None => record_checkpoint_refusal(
                    &mut refusals,
                    &mut refusal_codes,
                    CheckpointRefusalCode::MissingAcceptedIntegrationProof,
                    "session has no recorded accepted integration commit proving the old contribution was preserved",
                ),
                Some(_) => {}
            }

            if matches!(
                current_relation,
                AdoptIntegrationRelation::Current | AdoptIntegrationRelation::Ahead
            ) {
                let mut candidate = session.clone();
                candidate.accepted_session_head = Some(integration.to_string());
                candidate.diff_base = Some(integration.to_string());
                match self.build_submission_plan(&candidate, &session_head, integration) {
                    Ok(plan) => {
                        pending_commits = plan.pending_owned_commit_ids();
                        if let Err(error) = self.validate_submission_plan(&plan) {
                            record_checkpoint_refusal(
                                &mut refusals,
                                &mut refusal_codes,
                                CheckpointRefusalCode::SubmissionProvenanceUnsafe,
                                format!(
                                    "normalized submission provenance is not executable: {error}"
                                ),
                            );
                        }
                        submission_plan = Some(plan);
                    }
                    Err(error) => record_checkpoint_refusal(
                        &mut refusals,
                        &mut refusal_codes,
                        CheckpointRefusalCode::SubmissionProvenanceUnavailable,
                        format!("normalized submission provenance could not be built: {error}"),
                    ),
                }
            }
        } else {
            record_checkpoint_refusal(
                &mut refusals,
                &mut refusal_codes,
                CheckpointRefusalCode::MissingIntegrationRef,
                format!("integration ref refs/heads/{integration_branch} is missing"),
            );
        }

        let safe = refusals.is_empty();
        finish_checkpoint_recovery_plan(SessionCheckpointRecoveryPlan {
            session_id,
            old_checkpoint,
            proposed_checkpoint: integration_head.clone(),
            session_head,
            integration_branch,
            integration_head,
            integration_relation: relation,
            ahead_commits,
            behind_commits,
            pending_commits,
            submission_plan,
            preservation_branch,
            clean_worktree,
            safe,
            refusals,
            refusal_codes,
            next_actions: Vec::new(),
            digest: String::new(),
        })
    }

    pub fn apply_session_checkpoint_recovery(
        &mut self,
        session_id: i64,
        confirm: &str,
    ) -> Result<SessionCheckpointApplyReport, BrokerOpError> {
        if confirm.len() != 64
            || !confirm
                .chars()
                .all(|character| character.is_ascii_hexdigit())
        {
            return Err(BrokerOpError::CheckpointConfirmationNotSha256);
        }
        let plan = self.plan_session_checkpoint_recovery(session_id)?;
        if plan.digest != confirm {
            return Err(BrokerOpError::CheckpointConfirmationMismatch {
                actual: confirm.to_string(),
            });
        }
        if !plan.safe {
            return Err(BrokerOpError::UnsafeCheckpointRecovery {
                reasons: plan.refusals.join("; "),
            });
        }
        let old_checkpoint = plan
            .old_checkpoint
            .clone()
            .expect("safe recovery has an old checkpoint");
        let proposed_checkpoint = plan
            .proposed_checkpoint
            .clone()
            .expect("safe recovery has a proposed checkpoint");
        let preservation_ref = format!("refs/heads/{}", plan.preservation_branch);
        match self.repo.resolve_ref(&preservation_ref) {
            Some(actual) if actual != plan.session_head => {
                return Err(BrokerOpError::CheckpointPreservationRefConflict {
                    reference: preservation_ref,
                    actual,
                    expected: plan.session_head,
                });
            }
            Some(_) => {}
            None => self.repo.update_branch_ref_checked(
                &plan.preservation_branch,
                &plan.session_head,
                "0000000000000000000000000000000000000000",
            )?,
        }
        let event_payload = crate::events::session_checkpoint_reanchored_payload(
            &old_checkpoint,
            &proposed_checkpoint,
            &plan.session_head,
            &plan.digest,
            &preservation_ref,
        );
        self.store.reanchor_session_checkpoint(
            session_id,
            &old_checkpoint,
            &proposed_checkpoint,
            &event_payload,
        )?;
        Ok(SessionCheckpointApplyReport {
            plan,
            applied: true,
            accepted_session_head: proposed_checkpoint,
            preservation_ref,
        })
    }
}
