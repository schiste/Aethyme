//! Recovering an interrupted reconcile and assessing drift.

use super::*;

impl Broker {
    /// Complete or cancel an interrupted two-phase reconciliation. Called
    /// on every broker open before any command can observe queue/ref drift.
    pub(crate) fn recover_prepared_reconciliation(&mut self) -> Result<(), BrokerOpError> {
        let Some(prepared) = self.store().prepared_integration_reconciliation()? else {
            return Ok(());
        };
        let actual = self
            .repo_handle()
            .resolve_ref(&prepared.branch)
            .unwrap_or_else(|| "<missing>".into());
        if actual == prepared.new_integration {
            self.store().finalize_integration_reconciliation()?;
            crate::warn_unrecorded(
                "refresh the advisory projection",
                self.refresh_advisory_projection(),
            );
            return Ok(());
        }
        if actual == prepared.old_integration {
            self.store().abort_integration_reconciliation()?;
            return Ok(());
        }
        Err(BrokerOpError::ReconciliationRecoveryRequired {
            branch: prepared.branch,
            actual,
            old: prepared.old_integration,
            new: prepared.new_integration,
        })
    }

    /// Classify only conclusive landing evidence without changing refs,
    /// queue rows, worktrees, or remote state.
    pub fn assess_integration_drift(
        &self,
        upstream_ref: &str,
        upstream_head: &str,
        integration_head: &str,
    ) -> Result<IntegrationDriftAssessment, BrokerOpError> {
        // Without a deadline the assessment always completes.
        Ok(self
            .assess_integration_drift_within(upstream_ref, upstream_head, integration_head, None)?
            .unwrap_or_else(|| unreachable!("an assessment without a deadline cannot expire")))
    }

    /// [`Self::assess_integration_drift`] for reporting surfaces: `None` when
    /// `deadline` passed before the classification finished. A caller must
    /// then report the drift as not assessed, never as resolved.
    pub fn assess_integration_drift_within(
        &self,
        upstream_ref: &str,
        upstream_head: &str,
        integration_head: &str,
        deadline: Option<std::time::Instant>,
    ) -> Result<Option<IntegrationDriftAssessment>, BrokerOpError> {
        let expired = || deadline.is_some_and(|deadline| std::time::Instant::now() >= deadline);
        if expired() {
            return Ok(None);
        }
        let queue = self.store_ref().merge_queue()?;
        // Only the integration layer decides this assessment. Building the full
        // reconciliation plan here also diffed every upstream commit, which on
        // a long history took minutes and was never read.
        let common_base = self
            .repo_handle()
            .merge_base(upstream_head, integration_head)?;
        let recorded: BTreeSet<String> = queue
            .iter()
            .filter(|entry| entry.status == MergeStatus::Promoted)
            .filter_map(promoted_commit)
            .collect();
        let unrecorded_commits: Vec<String> = self
            .repo_handle()
            .first_parent_commits_between_oldest(&common_base, integration_head)?
            .into_iter()
            .filter(|commit| !recorded.contains(commit))
            .collect();
        let CandidateLayer {
            candidates,
            described_chain_is_complete,
            ..
        } = build_candidate_layer(
            self.repo_handle(),
            &queue,
            &common_base,
            &unrecorded_commits,
            integration_head,
        )?;
        if expired() {
            return Ok(None);
        }
        let Some(classified) = classify_automatic_entries_within(
            self.repo_handle(),
            &candidates,
            upstream_head,
            deadline,
        )?
        else {
            return Ok(None);
        };

        let entries: Vec<IntegrationDriftEntry> = candidates
            .iter()
            .zip(classified)
            .map(|(candidate, classification)| {
                let (state, upstream_landing, evidence) = match classification {
                    Some(entry) => {
                        let state = match entry.classification {
                            IntegrationReconcileClassification::AlreadyLanded => {
                                IntegrationDriftEntryState::AlreadyLanded
                            }
                            IntegrationReconcileClassification::SupersededUpstream => {
                                IntegrationDriftEntryState::SupersededUpstream
                            }
                            IntegrationReconcileClassification::Ambiguous => {
                                IntegrationDriftEntryState::Ambiguous
                            }
                            IntegrationReconcileClassification::StillPending
                            | IntegrationReconcileClassification::GenuinelyConflicting => {
                                IntegrationDriftEntryState::Unresolved
                            }
                        };
                        (state, entry.upstream_landing, entry.evidence)
                    }
                    None => (
                        IntegrationDriftEntryState::Unresolved,
                        None,
                        "no conclusive upstream landing evidence; reviewed reconciliation is required"
                            .into(),
                    ),
                };
                IntegrationDriftEntry {
                    queue_entry_id: candidate.entry.id,
                    session_id: candidate.entry.session_id,
                    promotion_commit: candidate.merge_commit.clone(),
                    state,
                    upstream_landing,
                    evidence,
                }
            })
            .collect();
        let landed_entry_count = entries
            .iter()
            .filter(|entry| {
                matches!(
                    entry.state,
                    IntegrationDriftEntryState::AlreadyLanded
                        | IntegrationDriftEntryState::SupersededUpstream
                )
            })
            .count();
        let ambiguous_entry_count = entries
            .iter()
            .filter(|entry| entry.state == IntegrationDriftEntryState::Ambiguous)
            .count();
        let unresolved_entry_count = entries
            .iter()
            .filter(|entry| entry.state == IntegrationDriftEntryState::Unresolved)
            .count();
        let stale_only = described_chain_is_complete
            && !entries.is_empty()
            && unrecorded_commits.is_empty()
            && landed_entry_count == entries.len();
        // Nothing recorded and nothing unrecorded: integration holds no work of
        // its own, so there is no landing evidence that could be missing. The
        // `!entries.is_empty()` in `stale_only` made this case fall through to
        // "some promoted entries lack conclusive upstream landing evidence",
        // which names an empty set and refuses the one state that is provably
        // safe -- integration a strict ancestor of upstream (#290 phase 3.1).
        // A repository that does not promote is in this state after every
        // merge, so the refusal was permanent there.
        let carries_nothing_of_its_own = described_chain_is_complete
            && entries.is_empty()
            && unrecorded_commits.is_empty()
            && self
                .repo_handle()
                .is_ancestor(integration_head, upstream_head);
        let local_main = self.repo_handle().head_commit()?;
        let automatic_cleanup_safe = (stale_only || carries_nothing_of_its_own)
            && self.repo_handle().is_ancestor(&local_main, upstream_head);
        let explanation = if carries_nothing_of_its_own {
            if automatic_cleanup_safe {
                "integration holds nothing upstream lacks; it can be fast-forwarded without review"
                    .into()
            } else {
                "integration holds nothing of its own, but local main is not an ancestor of upstream; automatic cleanup is refused"
                    .into()
            }
        } else if stale_only {
            if automatic_cleanup_safe {
                format!(
                    "all {landed_entry_count} promoted entries have conclusive upstream landing evidence; the recorded integration layer is stale and can be cleaned automatically"
                )
            } else {
                "all promoted entries appear landed, but local main is not an ancestor of upstream; automatic cleanup is refused"
                    .into()
            }
        } else if !described_chain_is_complete || !unrecorded_commits.is_empty() {
            "integration contains work outside the complete recorded promoted layer; explicit reviewed reconciliation is required"
                .into()
        } else {
            "some promoted entries lack conclusive upstream landing evidence; explicit reviewed reconciliation is required"
                .into()
        };

        Ok(Some(IntegrationDriftAssessment {
            upstream_ref: upstream_ref.to_string(),
            upstream_head: upstream_head.to_string(),
            integration_head: integration_head.to_string(),
            entries,
            unrecorded_commits,
            chain_complete: described_chain_is_complete,
            landed_entry_count,
            ambiguous_entry_count,
            unresolved_entry_count,
            stale_only,
            automatic_cleanup_safe,
            explanation,
        }))
    }
}
