//! Removing a registered worktree.

use super::*;

impl GitRepo {
    /// Remove only through Git, preserving every refusal and registration.
    /// Force requests Git's force behavior; it never authorizes a recursive
    /// filesystem deletion when Git cannot establish a successful removal.
    pub(crate) fn worktree_remove_registered(
        &self,
        worktree: &Path,
        force: bool,
    ) -> Result<(), GitError> {
        self.worktree_remove_registered_internal(worktree, force, None, true)
    }

    /// Remove a colocated JJ checkout whose workspace name is not its
    /// directory basename (integration trains use a stable prefixed name).
    pub(crate) fn worktree_remove_registered_with_jj_name(
        &self,
        worktree: &Path,
        force: bool,
        jj_workspace_name: Option<&str>,
    ) -> Result<(), GitError> {
        self.worktree_remove_registered_internal(worktree, force, jj_workspace_name, true)
    }

    /// Remove an adopted checkout without claiming ownership of its JJ
    /// workspace metadata. Broker-created workspaces use the forget path.
    pub(crate) fn worktree_remove_registered_without_jj_forget(
        &self,
        worktree: &Path,
        force: bool,
    ) -> Result<(), GitError> {
        self.worktree_remove_registered_internal(worktree, force, None, false)
    }
}
