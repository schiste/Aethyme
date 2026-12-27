//! The command that catches a branch up.

use super::*;

impl CatchUp {
    /// The deterministic choice for one branch: merge when it exists on the
    /// remote, rebase otherwise.
    pub(crate) fn for_branch(repo: &GitRepo, remote: &str, branch: &str) -> Self {
        if repo
            .resolve_ref(&format!("refs/remotes/{remote}/{branch}"))
            .is_some()
        {
            Self::Merge
        } else {
            Self::Rebase
        }
    }

    pub(super) fn command(self, remote: &str, reference: &str) -> String {
        match self {
            Self::Merge => format!("git fetch {remote} && git merge {reference}"),
            Self::Rebase => format!("git fetch {remote} && git rebase {reference}"),
        }
    }
}
