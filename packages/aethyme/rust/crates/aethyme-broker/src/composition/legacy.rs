//! The candidate the legacy replay produces.

use super::*;

fn commit_oid(text: &str) -> Result<CommitOid, BrokerOpError> {
    CommitOid::parse(text).map_err(BrokerOpError::CandidateSource)
}

impl Broker {
    /// Build the candidate `submit` would gate on for `session_id`, without
    /// queueing, gating, promoting, moving a ref or recording trust.
    ///
    /// The baseline is chosen as submit chooses it: the fetched default
    /// branch under `verify-only`, otherwise the integration branch after the
    /// follows-main refresh submit would perform (computed, not performed).
    pub fn legacy_candidate(&self, session_id: i64) -> Result<CompositionOutcome, BrokerOpError> {
        let session = self.store_ref().session(session_id)?;
        let checkout = crate::git::GitRepo::discover(Path::new(&session.worktree_path))?;
        // Submit's preflight, in submit's order: checkout identity, then
        // lease ownership, then the baseline's policy.
        let session_head =
            match crate::merge::require_session_checkout_identity(&session, &checkout, None) {
                Ok(head) => head,
                Err(error @ BrokerOpError::SessionCheckoutDrift { .. }) => {
                    return Ok(CompositionOutcome::Refused {
                        reason: Refusal::CheckoutDrift,
                        detail: error.to_string(),
                    });
                }
                Err(error) => return Err(error),
            };
        let ownership = self.audit_submit_ownership_read_only(session_id)?;
        if !ownership.ok {
            return Ok(CompositionOutcome::Refused {
                reason: Refusal::OwnershipViolation,
                detail: ownership.failure_summary(),
            });
        }
        let (baseline_source, base) = self.candidate_baseline()?;

        let policy = crate::broker::gate_trust::policy_at_commit(self.repo_handle(), &base)?;
        let main_root = self.main_root_path();
        let host_state_dir = self.storage_context().host_state_dir.clone();
        match crate::broker::gate_trust::assess_trusted_for_host_state(
            &main_root,
            host_state_dir.as_deref(),
            &policy,
            Some(self.store_ref()),
        ) {
            Ok(_) => {}
            Err(error @ BrokerOpError::GatePolicyUntrusted { .. }) => {
                return Ok(CompositionOutcome::Refused {
                    reason: Refusal::UntrustedPolicy,
                    detail: error.to_string(),
                });
            }
            Err(error) => return Err(error),
        }

        let plan = self.build_submission_plan(&session, &session_head, &base)?;
        let replay = match self.replay_submission_plan(&plan) {
            Ok(replay) => replay,
            Err(BrokerOpError::UnsafeSubmissionPlan { reason, .. }) => {
                return Ok(CompositionOutcome::Refused {
                    reason: Refusal::UnsafePlan,
                    detail: reason,
                });
            }
            Err(error @ BrokerOpError::UnsupportedSubmissionCommit { parent_count, .. }) => {
                return Ok(CompositionOutcome::Unsupported {
                    reason: if parent_count == 0 {
                        Unsupported::CommitShape
                    } else {
                        Unsupported::MergeCommit
                    },
                    detail: error.to_string(),
                });
            }
            Err(error) => return Err(error),
        };
        let baseline = commit_oid(&base)?;
        if !replay.conflicts.is_empty() {
            let conflicts = replay
                .conflict_details
                .iter()
                .map(|detail| {
                    Ok(CompositionConflict {
                        path: detail.path.clone(),
                        input: commit_oid(&detail.originating_commit)?,
                        reason: ConflictReason::Content,
                    })
                })
                .collect::<Result<_, BrokerOpError>>()?;
            return Ok(CompositionOutcome::Conflict {
                baseline,
                conflicts,
            });
        }

        let repo = self.repo_handle();
        // Submit gates a primary-checkout session even when its tree equals
        // the base: the follows-main refresh already moved integration onto
        // its HEAD, and that movement is what gets verified.
        let main_checkout_session = Path::new(&session.worktree_path) == self.main_root_path();
        if replay.tree == repo.commit_tree_id(&base)? && !main_checkout_session {
            return Ok(CompositionOutcome::NoChange { baseline });
        }

        let inputs = plan
            .commits
            .iter()
            .filter(|commit| {
                commit.ownership == SubmissionCommitOwnership::SessionOwned
                    && commit.integration_state == SubmissionIntegrationState::Pending
            })
            .map(|commit| {
                Ok(CandidateInput {
                    base: commit_oid(&commit.parents[0])?,
                    result: commit_oid(&commit.commit)?,
                    base_snapshot: None,
                    result_snapshot: None,
                })
            })
            .collect::<Result<Vec<_>, BrokerOpError>>()?;
        let commit = commit_oid(&repo.commit_tree(
            &replay.tree,
            &[&base],
            &format!("chore(broker): candidate for session {session_id}"),
            &crate::attribution::Attribution::broker_only(),
        )?)?;
        let subject =
            match collaboration_archive::snapshot_of_commit(&self.main_root_path(), &commit) {
                Ok(snapshot) => snapshot.id(),
                Err(error) => {
                    let reason = match &error {
                        ArchiveError::UnsupportedEntry { .. }
                        | ArchiveError::InvalidSnapshot(_) => Unsupported::SnapshotEntry,
                        ArchiveError::UnsupportedFilter { .. } => {
                            Unsupported::TransformingAttribute
                        }
                        ArchiveError::PartialClone { .. } => Unsupported::PartialClone,
                        _ => return Err(BrokerOpError::CandidateSource(error)),
                    };
                    return Ok(CompositionOutcome::Unsupported {
                        reason,
                        detail: error.to_string(),
                    });
                }
            };
        let mode = if replay.retains_source_history() {
            CompositionMode::Preserved
        } else {
            CompositionMode::Text
        };
        Ok(CompositionOutcome::Candidate(Candidate {
            subject,
            tree: replay.tree,
            commit,
            baseline,
            baseline_source,
            inputs,
            producer: Producer::LegacyGitReplay,
            mode,
        }))
    }

    /// [`Broker::submission_base`] without its side effects: where the
    /// integration branch is missing or behind the main checkout, submit
    /// would create or fast-forward it first, so the base is the main
    /// checkout's HEAD.
    fn candidate_baseline(&self) -> Result<(&'static str, String), BrokerOpError> {
        let repo = self.repo_handle();
        if let Some((_, commit)) = repo.upstream_default() {
            return Ok((VERIFIED_AGAINST_UPSTREAM, commit));
        }
        if let Some(ahead) = self.integration_ahead_of_local_default() {
            return Ok((VERIFIED_AGAINST_LOCAL_DEFAULT, ahead.default_commit));
        }
        let config = PromoteConfig::load(&self.main_root_path());
        let head = repo.head_commit()?;
        let commit = match repo.resolve_ref(&config.branch) {
            Some(commit) if commit == head || !repo.is_ancestor(&commit, &head) => commit,
            _ => head,
        };
        Ok((VERIFIED_AGAINST_INTEGRATION, commit))
    }
}
