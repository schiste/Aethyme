//! Reading the policy and judging the candidates.

use super::*;

impl Broker {
    /// The trusted `[remote_branches]` policy and the default branch it was
    /// read from.
    pub(super) fn remote_branch_policy(
        &self,
    ) -> Result<(RemoteBranchPolicy, crate::session_push::TrackedDefault), String> {
        let default = crate::session_push::tracked_default(self.repo_handle())
            .ok_or_else(|| "the main checkout tracks no fetched default branch".to_string())?;
        let text = self
            .repo_handle()
            .config_toml_at_commit(&default.commit, "config")
            .map_err(|error| error.to_string())?;
        let policy = match text {
            Some(text) => RemoteBranchPolicy::from_config_text(&text)?,
            None => RemoteBranchPolicy::default(),
        };
        Ok((policy, default))
    }

    /// Read every fact the rules need for up to `limit` candidates.
    pub(super) fn remote_branch_decisions(
        &self,
        limit: usize,
        remote: &str,
        default_branch: &str,
        repository: &str,
        reader: &dyn PullRequestReader,
    ) -> Result<Vec<(i64, String, BranchDecision)>, String> {
        let store = self.store_ref();
        let candidates = store
            .remote_branch_cleanup_candidates(limit)
            .map_err(|error| error.to_string())?;
        if candidates.is_empty() {
            return Ok(Vec::new());
        }
        let refs: Vec<String> = candidates
            .iter()
            .map(|(_, branch)| format!("refs/heads/{branch}"))
            .collect();
        let tips = self
            .repo_handle()
            .remote_ref_oids(remote, &refs)
            .map_err(|error| format!("reading remote branch tips failed: {error}"))?;
        let mut decisions = Vec::new();
        for (session_id, branch) in candidates {
            let all_sessions_cleaned = store
                .every_session_on_branch_cleaned(&branch)
                .map_err(|error| error.to_string())?;
            let stacked_open_sessions = store
                .open_sessions_stacked_on_branch(&branch)
                .map_err(|error| error.to_string())?;
            let mut facts = BranchFacts {
                session_id,
                remote_tip: tips.get(&format!("refs/heads/{branch}")).cloned().flatten(),
                all_sessions_cleaned,
                stacked_open_sessions,
                head_pull_requests: Ok(Vec::new()),
                base_pull_requests: Ok(Vec::new()),
                branch,
            };
            // Provider reads only where a local rule has not already decided.
            if facts.all_sessions_cleaned && facts.stacked_open_sessions.is_empty() {
                facts.head_pull_requests =
                    reader.pull_requests_with_head(repository, &facts.branch);
                if matches!(decide(&facts), BranchDecision::Delete { .. }) {
                    facts.base_pull_requests =
                        reader.open_pull_requests_with_base(repository, &facts.branch);
                }
            }
            let decision = match decide(&facts) {
                BranchDecision::Delete {
                    expected_oid,
                    pr_number,
                    retargets,
                } => resolve_retarget_targets(retargets, default_branch, |branch| {
                    merged_into_via(reader, repository, branch)
                })
                .map_or_else(
                    |error| keep(KeepReason::LookupFailed, Some(error)),
                    |retargets| BranchDecision::Delete {
                        expected_oid,
                        pr_number,
                        retargets,
                    },
                ),
                other => other,
            };
            decisions.push((facts.session_id, facts.branch, decision));
        }
        Ok(decisions)
    }
}
