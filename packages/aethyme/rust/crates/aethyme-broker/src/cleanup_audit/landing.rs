//! Resolving one audit target and its landing evidence.

use super::*;

impl Broker {
    /// Resolve the authoritative target and choose the proof ref.
    ///
    /// The fetched upstream is preferred whenever it exists: a local branch
    /// that trails it would call landed work unique, and one that leads it
    /// holds commits nobody else has. Either way the gap is named rather than
    /// silently adopted as the baseline. Nothing is fetched.
    pub fn cleanup_audit_target(&self) -> Result<AuditTarget, BrokerOpError> {
        let repo = self.repo_handle();
        let (branch, branch_source) = match self.origin_default_branch() {
            Some(branch) => (branch, "origin_head"),
            None => (repo.current_branch()?, "primary_checkout"),
        };
        let local_ref = format!("refs/heads/{branch}");
        let local_commit = repo.resolve_ref(&local_ref);
        let upstream_ref = format!("refs/remotes/origin/{branch}");
        let upstream_commit = repo.resolve_ref(&upstream_ref);
        let integration_branch = crate::merge::PromoteConfig::load(&self.main_root_path()).branch;
        let integration_ref = format!("refs/heads/{integration_branch}");
        let integration_commit = self.integration_tip();

        let mut warnings = Vec::new();
        let (mut behind, mut ahead) = (0, 0);
        if let (Some(local), Some(upstream)) = (&local_commit, &upstream_commit) {
            behind = repo.commit_count_between(local, upstream)?;
            ahead = repo.commit_count_between(upstream, local)?;
        }
        let (proof_ref, proof_commit) = match (&upstream_commit, &local_commit) {
            (Some(upstream), _) => (upstream_ref.clone(), upstream.clone()),
            (None, Some(local)) => {
                warnings.push(format!(
                    "no fetched {upstream_ref}; proving against local {local_ref}, which may be stale -- `git fetch origin` and re-run to prove against the remote"
                ));
                (local_ref.clone(), local.clone())
            }
            (None, None) => {
                return Err(BrokerOpError::RepresentationUnavailable {
                    reason: format!("neither {local_ref} nor {upstream_ref} resolves"),
                });
            }
        };
        if behind > 0 {
            warnings.push(format!(
                "local {branch} is {behind} commit(s) behind {upstream_ref}; the audit proves against {upstream_ref} at {}, not the stale local branch",
                short(&proof_commit)
            ));
        }
        if ahead > 0 {
            warnings.push(format!(
                "local {branch} holds {ahead} commit(s) {upstream_ref} does not; work only there is reported integration_only, not in_target"
            ));
        }
        Ok(AuditTarget {
            branch,
            branch_source,
            local_ref,
            local_commit,
            upstream_ref: upstream_commit.as_ref().map(|_| upstream_ref.clone()),
            upstream_commit,
            integration_ref,
            integration_commit,
            proof_ref,
            proof_commit,
            local_behind_upstream: behind,
            local_ahead_upstream: ahead,
            warnings,
        })
    }

    /// How `head` reached `tip`, if it did.
    ///
    /// Delegates to [`representation::work_landed`], the predicate the
    /// representation scan and the cleanup plan also use, so the audit cannot
    /// call work `in_target` while the scan it recommends calls it absent
    /// (#408).
    pub(super) fn landing_evidence(
        &self,
        head: &str,
        tip: &str,
        landing_cache: &mut LandingVerdictCache,
    ) -> Result<Option<(LandingEvidence, Option<String>)>, BrokerOpError> {
        Ok(
            match representation::work_landed_with_cache(
                self.repo_handle(),
                head,
                tip,
                None,
                LandingSearchProfile::default(),
                landing_cache,
            )? {
                LandingVerdict::Landed {
                    evidence,
                    landed_by,
                } => Some((evidence, landed_by)),
                LandingVerdict::NotLanded { .. } => None,
            },
        )
    }
}
