//! Revalidating the base of a reused checkout.

use super::*;

impl Broker {
    pub(super) fn revalidate_reuse_base(
        &mut self,
        checkout: &GitRepo,
        session: &Session,
        sync_integration: bool,
        prefetched: &ReusePrefetchedDefaultBranch,
    ) -> Result<ReuseFreshnessDecision, BrokerOpError> {
        if prefetched.session_id != session.id {
            return Err(reuse_freshness_refusal(
                "the session changed while its base was being checked; retry the task handoff",
            ));
        }

        let policy = crate::worktree_freshness::WorktreeFreshnessPolicy::load(&self.main_root)
            .map_err(reuse_freshness_refusal)?;
        let raw_observation = self
            .store
            .meta_get(&crate::broker::SessionBaseObservation::meta_key(session.id))?;
        let previous = raw_observation
            .and_then(|raw| {
                serde_json::from_str::<crate::broker::SessionBaseObservation>(&raw).ok()
            })
            .filter(|observation| {
                observation.schema_version == 1
                    && !observation.target_ref.trim().is_empty()
                    && is_full_commit_oid(&observation.target_commit)
            });
        let previous_observed_at = previous
            .as_ref()
            .and_then(|observation| observation.observed_at_ms);
        let now = crate::clock::epoch_ms();
        let previous_observation_age = crate::worktree_freshness::classify_prior_observation(
            previous_observed_at,
            now,
            policy.max_age_seconds,
        );

        // Require remote confirmation before any checkout movement or task
        // update. A pinned explicit base is intentionally independent of the
        // remote, unless the caller explicitly selects integration instead.
        let pinned = !sync_integration
            && previous.as_ref().is_some_and(|observation| {
                observation.evidence == Some(crate::SessionStartBaseEvidence::ExplicitBase)
            });
        let expected_default = crate::session_push::tracked_default(&self.repo)
            .map(|default| format!("{}/{}", default.remote, default.branch))
            .or_else(|| {
                previous
                    .as_ref()
                    .and_then(|observation| observation.default_ref.clone())
            });
        let confirmed_default = if pinned {
            None
        } else if let Some(display_ref) = expected_default {
            Some(self.require_fresh_default(prefetched, &display_ref)?)
        } else if self.repo.has_configured_remote_default().map_err(|error| {
            reuse_freshness_refusal(format!(
                "could not verify remote-default configuration: {error}"
            ))
        })? {
            return Err(reuse_freshness_refusal(
                "the configured remote default ref is unavailable; fetch the default branch and repair its tracking configuration before retrying",
            ));
        } else {
            None
        };

        let promote = crate::PromoteConfig::load(&self.main_root);
        let mut integration_sync = None;
        let target = if sync_integration {
            let integration_ref = format!("refs/heads/{}", promote.branch);
            let integration_head = self.repo.resolve_ref(&integration_ref).ok_or_else(|| {
                reuse_freshness_refusal(format!(
                    "configured integration ref {integration_ref} is missing; it was not created. Restore it or choose an explicit session base"
                ))
            })?;
            self.require_base_contains_default(&integration_head, confirmed_default.as_deref())?;
            let sync = self.synchronize_reuse_checkout(
                checkout,
                &promote.branch,
                &integration_head,
                &session.branch,
            )?;
            let default_ref = prefetched
                .refresh
                .as_ref()
                .map(|refresh| refresh.display_ref.clone())
                .or_else(|| {
                    previous
                        .as_ref()
                        .and_then(|observation| observation.default_ref.clone())
                });
            let target = ReuseTarget {
                reference: integration_ref,
                commit: sync.integration_head.clone(),
                evidence: Some(crate::SessionStartBaseEvidence::IntegrationTip),
                default_ref,
                promote_branch: promote.branch.clone(),
                verify_ref: true,
            };
            integration_sync = Some(sync);
            target
        } else if let Some(previous) = previous.as_ref() {
            match previous.evidence {
                Some(evidence) => {
                    self.resolve_observed_reuse_target(previous, evidence, prefetched, &promote)?
                }
                None => self.resolve_unknown_reuse_target(&promote)?,
            }
        } else {
            // Older rows have no trusted source provenance. Compare against
            // the base a new session would get, and allow the relation check
            // below to accept only a checkout that already contains it.
            self.resolve_unknown_reuse_target(&promote)?
        };

        self.require_base_contains_default(&target.commit, confirmed_default.as_deref())?;
        if target.verify_ref
            && self.repo.resolve_ref(&target.reference).as_deref() != Some(target.commit.as_str())
        {
            return Err(reuse_freshness_refusal(format!(
                "selected base {} changed before checkout validation; retry the task handoff",
                target.reference
            )));
        }

        let (relation, validated_head, checkout_moved_to) = if let Some(sync) =
            integration_sync.as_ref()
        {
            let relation = match sync.outcome {
                AdoptIntegrationSyncOutcome::AlreadyCurrent => {
                    crate::AdoptBaseFreshnessRelation::Current
                }
                AdoptIntegrationSyncOutcome::FastForwarded => {
                    crate::AdoptBaseFreshnessRelation::FastForwarded
                }
            };
            let checkout_moved_to = (sync.outcome == AdoptIntegrationSyncOutcome::FastForwarded)
                .then(|| sync.after_head.clone());
            (relation, sync.after_head.clone(), checkout_moved_to)
        } else {
            let head = checkout.head_commit()?;
            let mut validated_head = head.clone();
            let mut checkout_moved_to = None;
            let branch = checkout.current_branch()?;
            let expected_head_ref = format!("refs/heads/{branch}");
            if branch != session.branch
                || checkout.symbolic_ref("HEAD").as_deref() != Some(expected_head_ref.as_str())
            {
                return Err(reuse_freshness_refusal(
                    "the session checkout is detached or no longer on its recorded branch",
                ));
            }
            // Extra history counts are paid only when refusing a task handoff.
            // A failed count remains unknown and cannot weaken the refusal.
            let stale_refusal = |reason: String| {
                let display_count = |result: Result<u64, crate::GitError>| match result {
                    Ok(count) => count.to_string(),
                    Err(error) => format!("unknown ({error})"),
                };
                let ahead = display_count(checkout.commit_count_between(&target.commit, &head));
                let behind = display_count(checkout.commit_count_between(&head, &target.commit));
                let recorded = previous
                    .as_ref()
                    .map(|observation| observation.target_commit.as_str())
                    .unwrap_or("unknown");
                let age = previous_observation_age
                    .age_seconds
                    .map(|seconds| seconds.to_string())
                    .unwrap_or_else(|| "unknown".into());
                reuse_freshness_refusal(format!(
                    "{reason}; checkout_head={head}; recorded_base_sha={recorded}; \
                     target_ref={}; target_sha={}; ahead={ahead} behind={behind}; \
                     prior_observation_age_seconds={age}; max_age_seconds={}; \
                     next: preserve local changes, inspect and reconcile the session branch \
                     with the selected base, then retry the explicit task handoff",
                    target.reference, target.commit, policy.max_age_seconds,
                ))
            };
            let relation = if head == target.commit {
                crate::AdoptBaseFreshnessRelation::Current
            } else {
                let history_is_complete =
                    checkout
                        .has_complete_unmodified_history()
                        .map_err(|error| {
                            reuse_freshness_refusal(format!(
                                "could not verify the session history against {}: {error}",
                                target.reference
                            ))
                        })?;
                if !history_is_complete {
                    return Err(reuse_freshness_refusal(format!(
                        "the repository has shallow or replaced history, so {} cannot be checked safely; no checkout change was made",
                        target.reference
                    )));
                }
                if checkout
                    .is_ancestor_checked(&target.commit, &head)
                    .map_err(|error| {
                        reuse_freshness_refusal(format!(
                            "could not verify whether {} is contained in the session: {error}",
                            target.reference
                        ))
                    })?
                {
                    crate::AdoptBaseFreshnessRelation::TargetContained
                } else if checkout
                    .is_ancestor_checked(&head, &target.commit)
                    .map_err(|error| {
                        reuse_freshness_refusal(format!(
                            "could not verify whether the session can fast-forward to {}: {error}",
                            target.reference
                        ))
                    })?
                {
                    if !target.evidence.is_some_and(|evidence| {
                        evidence != crate::SessionStartBaseEvidence::ExplicitBase
                    }) {
                        return Err(stale_refusal(format!(
                            "the session checkout is behind the selected base {}; automatic movement is disabled for unknown or explicit base provenance. Recreate the session from that base, or explicitly use --sync-integration if integration is the intended base",
                            target.reference
                        )));
                    }
                    let dirty_paths = checkout.dirty_paths()?;
                    if !dirty_paths.is_empty() {
                        return Err(stale_refusal(format!(
                            "reuse synchronization requires a clean worktree; dirty paths: {dirty_paths:?}; no checkout change was made"
                        )));
                    }
                    let branch = checkout.current_branch()?;
                    let expected_head_ref = format!("refs/heads/{branch}");
                    if branch != session.branch
                        || checkout.symbolic_ref("HEAD").as_deref()
                            != Some(expected_head_ref.as_str())
                    {
                        return Err(reuse_freshness_refusal(
                            "the session checkout is no longer on its recorded branch; no checkout change was made",
                        ));
                    }
                    checkout.fast_forward_checkout_from(&branch, &head, &target.commit)?;
                    let after = checkout.head_commit()?;
                    if after != target.commit
                        || self.repo.resolve_ref(&target.reference).as_deref()
                            != Some(target.commit.as_str())
                    {
                        return Err(reuse_freshness_refusal(format!(
                            "the selected base {} changed during fast-forward; the checkout was moved only to the preflighted commit and must be inspected before reuse",
                            target.reference
                        )));
                    }
                    validated_head = after;
                    checkout_moved_to = Some(target.commit.clone());
                    crate::AdoptBaseFreshnessRelation::FastForwarded
                } else {
                    return Err(stale_refusal(format!(
                        "the session and selected base {} have diverged; no checkout change was made",
                        target.reference
                    )));
                }
            };
            (relation, validated_head, checkout_moved_to)
        };

        if integration_sync.is_none()
            && target.verify_ref
            && self.repo.resolve_ref(&target.reference).as_deref() != Some(target.commit.as_str())
        {
            return Err(reuse_freshness_refusal(format!(
                "selected base {} changed while reuse was being checked; retry the task handoff",
                target.reference
            )));
        }
        if let Some(sync) = integration_sync.as_ref()
            && checkout.head_commit()? != sync.after_head
        {
            return Err(reuse_freshness_refusal(
                "the session HEAD changed during explicit integration synchronization; inspect the checkout before reuse",
            ));
        }
        let final_head = checkout.head_commit()?;
        if validated_head != final_head {
            return Err(reuse_freshness_refusal(
                "the session HEAD changed while reuse freshness was being checked; retry the task boundary",
            ));
        }
        let final_branch = checkout.current_branch()?;
        let final_head_ref = format!("refs/heads/{final_branch}");
        if final_branch != session.branch
            || checkout.symbolic_ref("HEAD").as_deref() != Some(final_head_ref.as_str())
        {
            return Err(reuse_freshness_refusal(
                "the session branch changed while reuse freshness was being checked; retry the task boundary",
            ));
        }

        let checked_at_ms = crate::clock::epoch_ms();
        let observation = crate::broker::SessionBaseObservation {
            schema_version: 1,
            target_ref: target.reference.clone(),
            target_commit: target.commit.clone(),
            evidence: target.evidence,
            observed_at_ms: Some(checked_at_ms),
            promote_branch: target.promote_branch,
            default_ref: target.default_ref.clone(),
        };
        let refresh_diff_base = (relation == crate::AdoptBaseFreshnessRelation::FastForwarded
            || (relation == crate::AdoptBaseFreshnessRelation::Current
                && target.commit == final_head
                && target.evidence.is_some_and(|evidence| {
                    evidence != crate::SessionStartBaseEvidence::ExplicitBase
                })
                && session.diff_base.as_deref() != Some(target.commit.as_str())))
        .then(|| target.commit.clone());
        Ok(ReuseFreshnessDecision {
            report: crate::AdoptBaseFreshness {
                target_ref: target.reference,
                target_commit: target.commit,
                source: target.evidence,
                relation,
                previous_observation_age_seconds: previous_observation_age.age_seconds,
                previous_observation_stale: previous_observation_age.stale,
                max_age_seconds: policy.max_age_seconds,
                observed_at_ms: checked_at_ms,
            },
            observation,
            refresh_diff_base,
            checkout_moved_to,
            integration_sync,
        })
    }
}
