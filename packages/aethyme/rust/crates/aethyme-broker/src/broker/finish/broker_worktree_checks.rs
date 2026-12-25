//! Whether a worktree is one the broker owns.

use super::*;

impl Broker {
    // ── cleanup ───────────────────────────────────────────────────────

    pub(in super::super) fn legacy_broker_worktree_root(&self) -> PathBuf {
        self.main_root.join(".aethyme/worktrees")
    }

    pub(crate) fn is_broker_owned_worktree(&self, session: &Session, path: &Path) -> bool {
        self.is_broker_owned_worktree_checked(session, path)
            .unwrap_or(false)
    }

    // The root marker identifies the repository, but does not by itself prove
    // that an existing checkout is owned. Callers must also verify Git or an
    // exact durable interrupted-cleanup proof before acting on the path.
    pub(in super::super) fn is_broker_owned_worktree_root_checked(
        &self,
        session: &Session,
        path: &Path,
    ) -> Result<bool, GitError> {
        if session.origin != SessionOrigin::Spawned {
            return Ok(false);
        }
        self.is_broker_pool_child_checked(path)
    }

    /// Check worktree ownership without collapsing Git or filesystem
    /// uncertainty into the same `false` result as a known non-owned path.
    /// Callers doing bounded maintenance must hold `limit_git_until` around
    /// this method so all nested Git invocations share their pass deadline.
    pub(crate) fn is_broker_owned_worktree_checked(
        &self,
        session: &Session,
        path: &Path,
    ) -> Result<bool, GitError> {
        if session.origin != SessionOrigin::Spawned {
            return Ok(false);
        }
        self.is_broker_pool_checkout_checked(path)
    }
}
