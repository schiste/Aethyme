//! Selecting the commit a session starts from.

use super::*;

impl Broker {
    /// Compare a chosen start base against the fetched default branch.
    fn start_base_drift(
        &self,
        commit: &str,
        upstream: Option<&(String, String)>,
    ) -> (Option<u64>, Option<u64>, Option<String>) {
        let Some((upstream_ref, upstream_head)) = upstream else {
            return (None, None, None);
        };
        let behind = self.repo.commit_count_between(commit, upstream_head).ok();
        let ahead = self.repo.commit_count_between(upstream_head, commit).ok();
        (behind, ahead, Some(upstream_ref.clone()))
    }

    /// Choose the commit a new session's branch is cut from.
    ///
    /// An explicit `--base` skips inference entirely: the operator named the
    /// ref, so guessing on their behalf would be worse than failing. It is
    /// still measured against the default branch, because naming a base does
    /// not make its inherited commits stop landing in a pull request (#290).
    ///
    /// Without `--base`, the session is cut from the fetched default branch,
    /// and an integration branch that exists is reported as bypassed: local
    /// promotion was removed, so integration is never a session base. Nothing here
    /// fetches: `create_session_worktree` refreshes the default branch just
    /// before calling it (see `Broker::refresh_default_branch_before_start`),
    /// so the fetched tip it reads is current unless that refresh failed.
    pub(crate) fn select_session_start_base_with_promote(
        &self,
        explicit: Option<&str>,
        promote: &crate::merge::PromoteConfig,
    ) -> Result<SessionStartBase, BrokerOpError> {
        self.select_session_start_base_from_upstream(
            explicit,
            promote,
            self.repo.upstream_default(),
        )
    }

    pub(super) fn select_session_start_base_from_upstream(
        &self,
        explicit: Option<&str>,
        promote: &crate::merge::PromoteConfig,
        upstream: Option<(String, String)>,
    ) -> Result<SessionStartBase, BrokerOpError> {
        if let Some(reference) = explicit {
            let Some(commit) = self.repo.resolve_ref(reference) else {
                return Err(BrokerOpError::StartBaseUnavailable {
                    reason: format!(
                        "--base {reference} does not resolve to a commit in this repository"
                    ),
                });
            };
            let (behind_default_commits, ahead_default_commits, default_ref) =
                self.start_base_drift(&commit, upstream.as_ref());
            return Ok(SessionStartBase {
                ref_name: reference.to_string(),
                commit,
                evidence: SessionStartBaseEvidence::ExplicitBase,
                behind_default_commits,
                ahead_default_commits,
                default_ref,
                bypassed_integration: None,
                fetched: None,
                fetch_error: None,
                cached_ref_age_seconds: None,
            });
        }
        let integration_ref = format!("refs/heads/{}", promote.branch);
        let integration = self.repo.resolve_ref(&integration_ref);
        if let Some((upstream_ref, upstream_commit)) = upstream.as_ref() {
            let bypassed_integration = integration.map(|commit| {
                let (behind_default_commits, ahead_default_commits, _) =
                    self.start_base_drift(&commit, upstream.as_ref());
                BypassedIntegration {
                    ref_name: integration_ref,
                    commit,
                    reason: IntegrationBypassReason::VerifyOnly,
                    behind_default_commits,
                    ahead_default_commits,
                    recovery_command: None,
                }
            });
            return Ok(SessionStartBase {
                ref_name: format!("refs/remotes/{upstream_ref}"),
                commit: upstream_commit.clone(),
                evidence: SessionStartBaseEvidence::FetchedDefaultBranch,
                behind_default_commits: Some(0),
                ahead_default_commits: Some(0),
                default_ref: Some(upstream_ref.clone()),
                bypassed_integration,
                fetched: None,
                fetch_error: None,
                cached_ref_age_seconds: None,
            });
        }
        // No fetched default branch: the local default branch is the base.
        if let Some(remote_head) = self.repo.symbolic_ref("refs/remotes/origin/HEAD")
            && let Some(branch_name) = remote_head.strip_prefix("refs/remotes/origin/")
        {
            let local_ref = format!("refs/heads/{branch_name}");
            if let Some(commit) = self.repo.resolve_ref(&local_ref) {
                return Ok(SessionStartBase {
                    ref_name: local_ref,
                    commit,
                    evidence: SessionStartBaseEvidence::RemoteDefaultBranch,
                    behind_default_commits: None,
                    ahead_default_commits: None,
                    default_ref: None,
                    bypassed_integration: None,
                    fetched: None,
                    fetch_error: None,
                    cached_ref_age_seconds: None,
                });
            }
        }

        let main = self.repo.resolve_ref("refs/heads/main");
        let master = self.repo.resolve_ref("refs/heads/master");
        match (main, master) {
            (Some(commit), None) => Ok(SessionStartBase {
                ref_name: "refs/heads/main".into(),
                commit,
                evidence: SessionStartBaseEvidence::ConventionalMain,
                behind_default_commits: None,
                ahead_default_commits: None,
                default_ref: None,
                bypassed_integration: None,
                fetched: None,
                fetch_error: None,
                cached_ref_age_seconds: None,
            }),
            (None, Some(commit)) => Ok(SessionStartBase {
                ref_name: "refs/heads/master".into(),
                commit,
                evidence: SessionStartBaseEvidence::ConventionalMaster,
                behind_default_commits: None,
                ahead_default_commits: None,
                default_ref: None,
                bypassed_integration: None,
                fetched: None,
                fetch_error: None,
                cached_ref_age_seconds: None,
            }),
            (Some(_), Some(_)) => Err(BrokerOpError::StartBaseUnavailable {
                reason: "both refs/heads/main and refs/heads/master exist, but origin/HEAD does not select one".into(),
            }),
            (None, None) => Err(BrokerOpError::StartBaseUnavailable {
                reason: "no integration tip, origin/HEAD-backed local branch, or unambiguous main/master ref exists".into(),
            }),
        }
    }
}
