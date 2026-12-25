//! Paths relative to the main repository.

use super::*;

impl Broker {
    pub(in super::super) fn repository_worktree_key(&self) -> Result<String, BrokerOpError> {
        Ok(crate::host_state::repository_key(
            &self.main_root,
            Some(&self.main_git_common_dir()?),
        ))
    }

    /// [`GitRepo::git_common_dir`] of the main repository, cached after the
    /// first successful read; it cannot change while this broker is open.
    pub(in super::super) fn main_git_common_dir(&self) -> Result<PathBuf, GitError> {
        if let Some(dir) = self.main_common_dir.get() {
            return Ok(dir.clone());
        }
        let dir = self.repo.git_common_dir()?;
        Ok(self.main_common_dir.get_or_init(|| dir).clone())
    }

    pub(in super::super) fn path_is_inside_repository(&self, path: &Path) -> bool {
        root_path_is_inside_repository(&self.main_root, path).unwrap_or(true)
    }

    pub(in super::super) fn refuse_nested_worktree_path(
        &self,
        path: &Path,
    ) -> Result<(), BrokerOpError> {
        for owner in self.repo.worktree_paths()? {
            let owner = owner.canonicalize().unwrap_or(owner);
            if path.starts_with(&owner) {
                return Err(BrokerOpError::NestedWorktreePath {
                    path: path.to_path_buf(),
                    owner,
                });
            }
        }
        Ok(())
    }
}
