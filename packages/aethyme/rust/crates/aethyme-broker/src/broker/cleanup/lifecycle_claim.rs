//! Claiming the repository's worktree lifecycle lock.

use super::*;

impl Broker {
    /// Claim repository-wide checkout lifecycle mutations.
    ///
    /// `Broker::open` resolves both fields from the repository's primary
    /// checkout, even when the command started inside a linked worktree. Check
    /// that invariant again before deriving the lock location so the claim is
    /// always stored in the same repository state directory, outside linked
    /// checkouts that a lifecycle operation may remove.
    pub(crate) fn claim_worktree_lifecycle(
        &self,
    ) -> Result<crate::file_lock::ExclusiveFileLock, BrokerOpError> {
        self.store.require_live_schema_compatible()?;
        let main_root = self
            .main_root
            .canonicalize()
            .map_err(|source| BrokerError::Io {
                path: self.main_root.clone(),
                source,
            })?;
        let broker_root = self
            .repo
            .root()
            .canonicalize()
            .map_err(|source| BrokerError::Io {
                path: self.repo.root().to_path_buf(),
                source,
            })?;
        let common_dir = self
            .main_git_common_dir()?
            .canonicalize()
            .map_err(|source| BrokerError::Io {
                path: self.main_root.join(".git"),
                source,
            })?;
        if broker_root != main_root || common_dir.parent() != Some(main_root.as_path()) {
            return Err(GitError::UntrustedOutput {
                detail:
                    "worktree lifecycle claim could not confirm the primary repository identity"
                        .into(),
            }
            .into());
        }
        #[cfg(test)]
        if let Some(observer) = &self.worktree_lifecycle_test_observer {
            observer(&main_root);
        }
        let claim =
            crate::file_lock::acquire_repository_lifecycle_lock(&main_root).map_err(|source| {
                BrokerError::Io {
                    path: main_root.join(".aethyme/run"),
                    source,
                }
            })?;
        // The floor may have advanced while this controller waited. Keep the
        // claim only if the currently committed markers still permit us.
        self.store.require_live_schema_compatible()?;
        Ok(claim)
    }

    /// Try to claim repository-wide checkout lifecycle mutation without
    /// waiting. Bounded maintenance uses this to skip a checkout rather than
    /// exceed its deadline while another creation, adoption, or removal runs.
    ///
    /// `lane` names the background lane asking (`retire`, `gc`, ...): its
    /// yielding to queued waiters is bounded per lane, see
    /// [`crate::file_lock::try_acquire_repository_lifecycle_lock`].
    #[track_caller]
    pub(crate) fn try_claim_worktree_lifecycle(
        &self,
        lane: &'static str,
    ) -> Result<Option<crate::file_lock::ExclusiveFileLock>, BrokerOpError> {
        self.store.require_live_schema_compatible()?;
        let main_root = self
            .main_root
            .canonicalize()
            .map_err(|source| BrokerError::Io {
                path: self.main_root.clone(),
                source,
            })?;
        let broker_root = self
            .repo
            .root()
            .canonicalize()
            .map_err(|source| BrokerError::Io {
                path: self.repo.root().to_path_buf(),
                source,
            })?;
        let common_dir = self
            .main_git_common_dir()?
            .canonicalize()
            .map_err(|source| BrokerError::Io {
                path: self.main_root.join(".git"),
                source,
            })?;
        if broker_root != main_root || common_dir.parent() != Some(main_root.as_path()) {
            return Err(GitError::UntrustedOutput {
                detail:
                    "worktree lifecycle claim could not confirm the primary repository identity"
                        .into(),
            }
            .into());
        }
        let claim = crate::file_lock::try_acquire_repository_lifecycle_lock(&main_root, lane)
            .map_err(|source| BrokerError::Io {
                path: main_root.join(".aethyme/run"),
                source,
            })?;
        if claim.is_some() {
            // The floor may have advanced while the nonblocking claim was
            // acquired. Keep it only if current committed markers permit us.
            self.store.require_live_schema_compatible()?;
        }
        Ok(claim)
    }
}
