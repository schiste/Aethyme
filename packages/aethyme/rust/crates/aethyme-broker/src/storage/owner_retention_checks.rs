//! Why an owner keeps a root.

use super::*;

#[derive(Debug, Clone)]
pub(super) struct OwnerSources {
    pub(super) git_registered: BTreeSet<PathBuf>,
    pub(super) ledger_claimed: BTreeMap<PathBuf, Vec<i64>>,
    pub(super) session_branch_inventory_complete: bool,
    pub(super) session_branches: Vec<StorageBranchEntry>,
    pub(super) worktree_root_binding_state:
        crate::store::repository_binding::RepositoryWorktreeBindingState,
    pub(super) worktree_root_binding_path: Option<PathBuf>,
    /// Claimed paths whose every claiming session finished its cleanup.
    pub(super) retired: BTreeSet<PathBuf>,
}

impl OwnerSources {
    /// Whether durable repository state makes this root ineligible for
    /// empty-root reclamation. Unbound owners do not prove that a discovered
    /// registered root is obsolete; interrupted reservations remain protected.
    pub(super) fn empty_root_retention_reason(&self, root: &Path) -> Option<&'static str> {
        use crate::store::repository_binding::RepositoryWorktreeBindingState;

        match self.worktree_root_binding_state {
            RepositoryWorktreeBindingState::LegacyUnbound
            | RepositoryWorktreeBindingState::FreshUnbound => {
                Some("repository has no confirmed worktree-root binding")
            }
            RepositoryWorktreeBindingState::Bound
            | RepositoryWorktreeBindingState::FreshReserved
            | RepositoryWorktreeBindingState::RecoveryRequired
                if self
                    .worktree_root_binding_path
                    .as_deref()
                    .is_some_and(|bound| normalise(bound) == normalise(root)) =>
            {
                Some("repository binding selects or reserves this root")
            }
            _ => None,
        }
    }

    /// Whether some session still holds, or means to keep, a worktree here.
    pub(super) fn has_unretired_claim(&self) -> bool {
        self.ledger_claimed
            .keys()
            .any(|path| !self.retired.contains(path))
    }
}
