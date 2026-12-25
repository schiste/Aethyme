//! That the worktree is the fresh one this call made.

use super::*;

impl GitRepo {
    pub(super) fn verify_fresh_sparse_recovery_identity(
        &self,
        dest: &Path,
        branch: &str,
        base: &str,
    ) -> Result<GitRepo, GitError> {
        let expected_base = self.resolve_commit_checked(base)?;
        let expected_branch = format!("refs/heads/{branch}");
        let destination = dest.canonicalize().map_err(|source| GitError::Spawn {
            args: format!("canonicalize sparse recovery path {}", dest.display()),
            source,
        })?;
        let inventory = self.worktree_inventory()?;
        let matching = inventory
            .iter()
            .filter(|entry| {
                entry.path == dest
                    || entry.path.canonicalize().ok().as_deref() == Some(destination.as_path())
            })
            .collect::<Vec<_>>();
        if matching.len() != 1 {
            return Err(GitError::UntrustedOutput {
                detail: format!(
                    "expected one registered worktree at {}, found {}",
                    dest.display(),
                    matching.len()
                ),
            });
        }
        let entry = matching[0];
        if entry.prunable
            || entry.bare
            || entry.detached
            || entry.locked
            || entry.branch.as_deref() != Some(expected_branch.as_str())
            || entry.head.as_deref() != Some(expected_base.as_str())
        {
            return Err(GitError::UntrustedOutput {
                detail: format!(
                    "worktree at {} no longer has branch {expected_branch} at {expected_base}",
                    dest.display()
                ),
            });
        }
        let branch_tip = run_git(&self.root, &["rev-parse", "--verify", &expected_branch])?;
        if branch_tip != expected_base {
            return Err(GitError::UntrustedOutput {
                detail: format!(
                    "branch {expected_branch} moved from {expected_base} to {branch_tip}"
                ),
            });
        }

        let worktree = GitRepo::discover(dest)?;
        let discovered_root = worktree
            .root()
            .canonicalize()
            .map_err(|source| GitError::Spawn {
                args: format!(
                    "canonicalize discovered worktree {}",
                    worktree.root().display()
                ),
                source,
            })?;
        if discovered_root != destination {
            return Err(GitError::UntrustedOutput {
                detail: format!(
                    "Git discovered {} for sparse recovery path {}",
                    discovered_root.display(),
                    dest.display()
                ),
            });
        }
        let expected_common =
            self.git_common_dir()?
                .canonicalize()
                .map_err(|source| GitError::Spawn {
                    args: "canonicalize repository git common directory".into(),
                    source,
                })?;
        let actual_common = worktree
            .git_common_dir()?
            .canonicalize()
            .map_err(|source| GitError::Spawn {
                args: "canonicalize sparse worktree git common directory".into(),
                source,
            })?;
        if actual_common != expected_common
            || worktree.current_branch()? != branch
            || worktree.head_commit()? != expected_base
        {
            return Err(GitError::UntrustedOutput {
                detail: format!(
                    "discovered checkout at {} is not the expected branch {expected_branch} at {expected_base}",
                    dest.display()
                ),
            });
        }

        Ok(worktree)
    }

    pub(super) fn verify_sparse_worktree_has_no_untracked_or_ignored(
        worktree: &GitRepo,
        dest: &Path,
    ) -> Result<(), GitError> {
        let untracked_paths = worktree.untracked_paths_readonly()?;
        if !untracked_paths.is_empty() {
            return Err(GitError::UntrustedOutput {
                detail: format!(
                    "worktree at {} has untracked files ({})",
                    dest.display(),
                    untracked_paths.len()
                ),
            });
        }
        let ignored_paths = worktree.ignored_paths_readonly()?;
        if !ignored_paths.is_empty() {
            return Err(GitError::UntrustedOutput {
                detail: format!(
                    "worktree at {} has ignored files that recovery could overwrite ({})",
                    dest.display(),
                    ignored_paths.len()
                ),
            });
        }
        Ok(())
    }
}
