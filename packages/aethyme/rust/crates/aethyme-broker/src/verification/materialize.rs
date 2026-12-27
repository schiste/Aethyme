//! Materializing a tree in the slot.

use super::*;

impl ExactTreeVerificationSlot {
    pub(crate) fn materialize(
        &mut self,
        repository: &GitRepo,
        commit: &str,
    ) -> Result<GitRepo, BrokerOpError> {
        self.materialize_using(commit, |path, commit| {
            repository.worktree_add_detached(path, commit)
        })
    }

    pub(super) fn materialize_using(
        &mut self,
        commit: &str,
        add_worktree: impl FnOnce(&Path, &str) -> Result<GitRepo, crate::GitError>,
    ) -> Result<GitRepo, BrokerOpError> {
        ensure_slot_storage_available(&self.repository_root, &self.path).map_err(|source| {
            BrokerError::Io {
                path: self.path.clone(),
                source,
            }
        })?;
        self.cleanup_checked()?;
        Ok(add_worktree(&self.path, commit)?)
    }

    /// Best-effort cleanup for explicit completion and Drop. A retained slot is
    /// reported; the next materialization must pass the checked path below.
    pub(crate) fn cleanup(&mut self) {
        crate::warn_unrecorded(
            "remove exact-tree verification slot",
            self.cleanup_checked(),
        );
    }
}
