//! Forgetting jj workspaces, which rewrites jj history.

use super::*;

impl VcsBackend {
    pub(crate) fn forget_workspace(self, repository_root: &Path, name: &str) -> Result<(), String> {
        self.forget_workspace_within(repository_root, name, JJ_FORGET_LOCK_WAIT)
    }

    /// [`Self::forget_workspace`] giving up after `wait` for the workspace
    /// lock. Forgetting runs in cleanup and retirement while they hold the
    /// repository lifecycle lock; a `jj workspace add` of a large checkout on
    /// a slow volume holds the workspace lock for minutes, and an unbounded
    /// wait here kept every `broker start` queued behind one retirement for
    /// 40 to 50 minutes. The caller preserves the checkout and tries again on
    /// a later pass.
    pub(crate) fn forget_workspace_within(
        self,
        repository_root: &Path,
        name: &str,
        wait: Duration,
    ) -> Result<(), String> {
        if self == Self::GitOnly {
            return Ok(());
        }
        WorkspaceForget::acquire(repository_root, name, wait)?.forget()
    }

    /// Forget a broker-created colocated workspace before its Git checkout is
    /// removed. Broker workspaces use the session branch suffix as their JJ
    /// name, so cleanup never guesses from an arbitrary adopted checkout path.
    pub(crate) fn forget_session_workspace(
        self,
        repository_root: &Path,
        branch: &str,
        worktree: &Path,
    ) -> Result<(), String> {
        if self == Self::GitOnly || !worktree.join(".jj").exists() {
            return Ok(());
        }
        self.forget_session_workspace_by_branch(repository_root, branch)
    }

    pub(crate) fn forget_session_workspace_by_branch(
        self,
        repository_root: &Path,
        branch: &str,
    ) -> Result<(), String> {
        if self == Self::GitOnly {
            return Ok(());
        }
        self.forget_workspace(repository_root, session_workspace_name(branch)?)
    }
}
