//! Which commit a reused checkout should move to.

use super::*;

pub(super) fn reuse_freshness_refusal(reason: impl Into<String>) -> BrokerOpError {
    BrokerOpError::SessionSyncRefused {
        reason: reason.into(),
    }
}

pub(super) fn is_full_commit_oid(value: &str) -> bool {
    matches!(value.len(), 40 | 64) && value.bytes().all(|byte| byte.is_ascii_hexdigit())
}

impl Broker {
    pub(super) fn resolve_observed_reuse_target(
        &self,
        observation: &crate::broker::SessionBaseObservation,
        evidence: crate::SessionStartBaseEvidence,
        prefetched: &ReusePrefetchedDefaultBranch,
        promote: &crate::PromoteConfig,
    ) -> Result<ReuseTarget, BrokerOpError> {
        let branch_changed = observation.promote_branch != promote.branch;
        if evidence == crate::SessionStartBaseEvidence::IntegrationTip && branch_changed {
            return Err(reuse_freshness_refusal(format!(
                "the configured integration branch changed from {} to {}; the session base source is unknown under the new policy",
                observation.promote_branch, promote.branch
            )));
        }

        let target = match evidence {
            crate::SessionStartBaseEvidence::ExplicitBase => {
                let commit = self
                    .repo
                    .resolve_ref(&observation.target_commit)
                    .filter(|resolved| resolved == &observation.target_commit)
                    .ok_or_else(|| {
                        reuse_freshness_refusal(
                            "the pinned explicit session base commit is unavailable; it was not replaced by the current ref tip",
                        )
                    })?;
                ReuseTarget {
                    reference: observation.target_ref.clone(),
                    commit,
                    evidence: Some(evidence),
                    default_ref: observation.default_ref.clone(),
                    promote_branch: promote.branch.clone(),
                    verify_ref: false,
                }
            }
            crate::SessionStartBaseEvidence::IntegrationTip => {
                // Local promotion was removed, so integration is never a
                // session's selected base any more.
                return Err(reuse_freshness_refusal(format!(
                    "the stored integration base {} is no longer selected now that local \
                     promotion was removed; choose a new base explicitly",
                    observation.target_ref
                )));
            }
            crate::SessionStartBaseEvidence::FetchedDefaultBranch => {
                let default_ref = observation.default_ref.as_deref().ok_or_else(|| {
                    reuse_freshness_refusal(
                        "the fetched-default session base has no recorded remote ref",
                    )
                })?;
                let expected_tracking = format!("refs/remotes/{default_ref}");
                if observation.target_ref != expected_tracking {
                    return Err(reuse_freshness_refusal(
                        "the fetched-default session base ref does not match its recorded remote",
                    ));
                }
                let commit = self.require_fresh_default(prefetched, default_ref)?;
                ReuseTarget {
                    reference: expected_tracking,
                    commit,
                    evidence: Some(evidence),
                    default_ref: Some(default_ref.to_string()),
                    promote_branch: promote.branch.clone(),
                    verify_ref: true,
                }
            }
            crate::SessionStartBaseEvidence::RemoteDefaultBranch => {
                if crate::session_push::tracked_default(&self.repo).is_some() {
                    return Err(reuse_freshness_refusal(
                        "a fetched default branch is now available but the session used a local fallback; create a new session to select its base",
                    ));
                }
                let branch = observation
                    .target_ref
                    .strip_prefix("refs/heads/")
                    .ok_or_else(|| {
                        reuse_freshness_refusal("the recorded local default ref is malformed")
                    })?;
                let expected_remote_head = format!("refs/remotes/origin/{branch}");
                if self
                    .repo
                    .symbolic_ref("refs/remotes/origin/HEAD")
                    .as_deref()
                    != Some(expected_remote_head.as_str())
                    || observation.target_ref != format!("refs/heads/{branch}")
                {
                    return Err(reuse_freshness_refusal(
                        "origin/HEAD no longer selects the recorded local default branch",
                    ));
                }
                let commit = self
                    .repo
                    .resolve_ref(&observation.target_ref)
                    .ok_or_else(|| {
                        reuse_freshness_refusal(format!(
                            "the recorded local default ref {} is missing",
                            observation.target_ref
                        ))
                    })?;
                ReuseTarget {
                    reference: observation.target_ref.clone(),
                    commit,
                    evidence: Some(evidence),
                    default_ref: None,
                    promote_branch: promote.branch.clone(),
                    verify_ref: true,
                }
            }
            crate::SessionStartBaseEvidence::ConventionalMain
            | crate::SessionStartBaseEvidence::ConventionalMaster => {
                if crate::session_push::tracked_default(&self.repo).is_some()
                    || self
                        .repo
                        .symbolic_ref("refs/remotes/origin/HEAD")
                        .and_then(|reference| self.repo.resolve_ref(&reference))
                        .is_some()
                {
                    return Err(reuse_freshness_refusal(
                        "a remote default branch is now available but the session used a conventional local fallback; create a new session to select its base",
                    ));
                }
                let (expected, other) = match evidence {
                    crate::SessionStartBaseEvidence::ConventionalMain => {
                        ("refs/heads/main", "refs/heads/master")
                    }
                    crate::SessionStartBaseEvidence::ConventionalMaster => {
                        ("refs/heads/master", "refs/heads/main")
                    }
                    _ => unreachable!(),
                };
                if observation.target_ref != expected || self.repo.resolve_ref(other).is_some() {
                    return Err(reuse_freshness_refusal(
                        "the conventional local default selection is now ambiguous",
                    ));
                }
                let commit = self.repo.resolve_ref(expected).ok_or_else(|| {
                    reuse_freshness_refusal(format!(
                        "the recorded local default ref {expected} is missing"
                    ))
                })?;
                ReuseTarget {
                    reference: expected.to_string(),
                    commit,
                    evidence: Some(evidence),
                    default_ref: None,
                    promote_branch: promote.branch.clone(),
                    verify_ref: true,
                }
            }
        };
        Ok(target)
    }

    pub(super) fn resolve_unknown_reuse_target(
        &self,
        promote: &crate::PromoteConfig,
    ) -> Result<ReuseTarget, BrokerOpError> {
        // An adopted session records no base source. Check it against the
        // base a new session would get. `evidence: None` keeps this a
        // containment check: the relation below refuses to move a checkout
        // that is behind it.
        let base = self
            .select_session_start_base_with_promote(None, promote)
            .map_err(|error| {
                reuse_freshness_refusal(format!(
                    "the session base source is unknown and no base could be selected: {error}; start a new session with an explicit base"
                ))
            })?;
        Ok(ReuseTarget {
            reference: base.ref_name,
            commit: base.commit,
            evidence: None,
            default_ref: base.default_ref,
            promote_branch: promote.branch.clone(),
            verify_ref: true,
        })
    }
}
