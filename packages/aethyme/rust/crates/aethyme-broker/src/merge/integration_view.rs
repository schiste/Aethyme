//! Reading the integration branch without creating or moving it.

use super::*;

/// The agent-facing conflict message (#21): machine- and human-readable,
/// dropped into the session's worktree. The Aethyme-generated AGENTS.md
/// can point agents at this path; no vendor-specific injection.
impl Broker {
    /// The commit a session's own changes should be measured against:
    /// [`session_baseline`], its merge-base with the fetched default branch
    /// or, in a promoting repository, with integration. Unlike the stored
    /// adoption-time `diff_base`, this self-heals after a conflict-rebase
    /// (#41): promoted commits brought in by the rebase move into the
    /// common ancestry instead of inflating the session's apparent diff
    /// (the phantom-lease symptom). Read-only — never refreshes the
    /// integration branch.
    pub fn session_change_base(&mut self, session_checkout: &GitRepo) -> Option<String> {
        session_baseline(session_checkout, &self.baseline_refs())
    }

    /// The refs [`session_baseline`] reads, resolved once for a pass over
    /// many sessions.
    pub(crate) fn baseline_refs(&self) -> BaselineRefs {
        BaselineRefs::resolve(self.repo_handle(), &self.main_root_path())
    }

    /// Resolve the integration view without creating or fast-forwarding its
    /// ref. Before the first promotion, a snapshot reports main as the
    /// effective integration base while leaving the ref absent.
    pub(crate) fn integration_head_snapshot(&self) -> Result<(String, String), BrokerOpError> {
        let branch = PromoteConfig::load(&self.main_root_path()).branch;
        let commit = self
            .repo_handle()
            .resolve_ref(&format!("refs/heads/{branch}"))
            .map(Ok)
            .unwrap_or_else(|| self.repo_handle().head_commit())?;
        Ok((branch, commit))
    }
}
