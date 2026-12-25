//! The integration branch and the base a submission is judged against.

use super::*;

impl Broker {
    /// Ensure the integration branch exists (created from the main
    /// checkout's HEAD with an explanatory event — issue #20) and return
    /// its current commit.
    ///
    /// A repository with a fetched default branch does not maintain
    /// integration: nothing lands through it, so the ref is neither created
    /// nor moved, and an existing one is reported where it is. Without a
    /// fetched default branch, integration follows the main checkout's HEAD
    /// (sessions themselves are cut from the local default branch). A ref that
    /// holds commits HEAD lacks, left by local promotion before it was
    /// removed, is never moved.
    pub fn integration_head(&mut self) -> Result<(String, String), BrokerOpError> {
        if self.upstream_verification_head().is_some() {
            return self.integration_head_snapshot();
        }
        let config = PromoteConfig::load(&self.main_root_path());
        let repo = self.repo_handle();
        if let Some(commit) = repo.resolve_ref(&config.branch) {
            // Issue #40: the integration branch follows main. Fast-forward
            // it when it is an ancestor of the main checkout's HEAD — i.e.
            // everything it holds is already in main, so nothing promoted
            // can be lost. When it holds unmerged promotions (not
            // reachable from HEAD), it is left strictly alone.
            let head = repo.head_commit()?;
            if commit != head && repo.is_ancestor(&commit, &head) {
                repo.update_branch_ref(&config.branch, &head)?;
                let payload =
                    crate::events::integration_refreshed_payload(&config.branch, &commit, &head);
                self.store().append_event(
                    crate::events::MERGE_INTEGRATION_REFRESHED,
                    None,
                    Some(&payload),
                )?;
                return Ok((config.branch, head));
            }
            return Ok((config.branch, commit));
        }
        let head = repo.head_commit()?;
        repo.update_branch_ref(&config.branch, &head)?;
        self.store().append_event(
            crate::events::MERGE_INTEGRATION_BRANCH_CREATED,
            None,
            Some(&crate::events::integration_branch_created_payload(
                &config.branch,
                &head,
            )),
        )?;
        Ok((config.branch, head))
    }

    /// The base a submission is simulated and gated against.
    ///
    /// The fetched default branch, never the integration branch: nothing is
    /// promoted there, and a pull request merged on the provider leaves
    /// integration behind, so it would verify the change against an old copy
    /// of the default branch. Without a fetched default branch submission falls
    /// back to integration, and the outcome says why. Never fetches.
    ///
    /// The one exception: with no fetched default branch, an integration
    /// branch that holds commits the local default branch lacks (left by
    /// local promotion before it was removed) is not what sessions are cut
    /// from, so gates and conflicts judged against it would weigh work the
    /// session does not hold. Submission verifies against the local default
    /// branch instead, and the outcome says so.
    pub(crate) fn submission_base(&mut self) -> Result<VerificationBase, BrokerOpError> {
        if let Some(base) = self.upstream_verification_base() {
            return Ok(base);
        }
        if let Some(ahead) = self.integration_ahead_of_local_default() {
            return Ok(ahead.verification_base());
        }
        let (reference, commit) = self.integration_head()?;
        Ok(VerificationBase {
            source: VERIFIED_AGAINST_INTEGRATION,
            reference,
            commit,
            fallback_reason: Some(VERIFY_ONLY_FALLBACK_REASON.to_string()),
        })
    }

    /// [`IntegrationAheadOfLocalDefault`] when this repository has no fetched
    /// default branch and its integration branch holds commits the local
    /// default branch (the one sessions are cut from) lacks. `None` with a
    /// fetched default branch, without an integration ref, when no local
    /// default branch can be chosen, or when integration holds nothing the
    /// local default branch lacks. Reads refs only.
    pub(crate) fn integration_ahead_of_local_default(
        &self,
    ) -> Option<IntegrationAheadOfLocalDefault> {
        if self.upstream_verification_head().is_some() {
            return None;
        }
        let config = PromoteConfig::load(&self.main_root_path());
        let repo = self.repo_handle();
        let integration = repo.resolve_ref(&format!("refs/heads/{}", config.branch))?;
        let start = self
            .select_session_start_base_with_promote(None, &config)
            .ok()?;
        if integration == start.commit || repo.is_ancestor(&integration, &start.commit) {
            return None;
        }
        let ahead = repo
            .commit_count_between(&start.commit, &integration)
            .ok()
            .filter(|ahead| *ahead > 0)?;
        let default_branch = start
            .ref_name
            .strip_prefix("refs/heads/")
            .unwrap_or(&start.ref_name)
            .to_string();
        Some(IntegrationAheadOfLocalDefault {
            branch: config.branch,
            integration,
            default_branch,
            default_commit: start.commit,
            ahead,
        })
    }
}

/// The agent-facing conflict message (#21): machine- and human-readable,
/// dropped into the session's worktree. The Aethyme-generated AGENTS.md
/// can point agents at this path; no vendor-specific injection.
impl Broker {
    /// The integration branch's current commit, without creating or
    /// refreshing the branch (read-only, unlike [`Self::integration_head`]).
    /// Invariant across sessions — resolve once and reuse when deriving
    /// change bases in a loop (`refresh_leases` did this per session,
    /// the dominant redundant git call in `broker status`).
    pub(crate) fn integration_tip(&self) -> Option<String> {
        let branch = PromoteConfig::load(&self.main_root_path()).branch;
        self.repo_handle()
            .resolve_ref(&format!("refs/heads/{branch}"))
    }
}
