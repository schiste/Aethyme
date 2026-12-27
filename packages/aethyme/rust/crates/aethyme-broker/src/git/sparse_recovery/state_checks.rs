//! That a fresh worktree holds nothing to lose.

use super::*;

impl GitRepo {
    pub(super) fn verify_fresh_sparse_recovery_worktree(
        &self,
        dest: &Path,
        branch: &str,
        base: &str,
    ) -> Result<GitRepo, GitError> {
        let worktree = self.verify_fresh_sparse_recovery_identity(dest, branch, base)?;
        let dirty_paths = worktree.dirty_paths()?;
        if !dirty_paths.is_empty() {
            return Err(GitError::UntrustedOutput {
                detail: format!(
                    "worktree at {} has tracked or untracked changes ({})",
                    dest.display(),
                    dirty_paths.len()
                ),
            });
        }
        Self::verify_sparse_worktree_has_no_untracked_or_ignored(&worktree, dest)?;
        Ok(worktree)
    }

    /// Prove that a `worktree add --no-checkout` result is still the exact
    /// fresh branch at `base`, with no index entries or user-created files.
    /// This is the precondition for sparse rules that can remove ignored paths.
    pub(in super::super) fn verify_fresh_sparse_worktree_with_empty_index(
        &self,
        dest: &Path,
        branch: &str,
        base: &str,
    ) -> Result<GitRepo, GitError> {
        let worktree = self.verify_fresh_sparse_recovery_identity(dest, branch, base)?;
        let index_entries = run_git_bytes(worktree.root(), &["ls-files", "--stage", "-z"])?;
        if !index_entries.is_empty() {
            return Err(GitError::UntrustedOutput {
                detail: format!(
                    "fresh --no-checkout worktree at {} has a non-empty index before materialization",
                    dest.display()
                ),
            });
        }
        Self::verify_sparse_worktree_has_no_untracked_or_ignored(&worktree, dest)?;
        Ok(worktree)
    }

    pub(super) fn verify_sparse_recovery_index_matches_base(
        &self,
        worktree: &GitRepo,
        base: &str,
    ) -> Result<(), GitError> {
        let expected_tree = run_git(
            &self.root,
            &["rev-parse", "--verify", &format!("{base}^{{tree}}")],
        )?;
        let index_tree = run_git(worktree.root(), &["write-tree"])?;
        if index_tree != expected_tree {
            return Err(GitError::UntrustedOutput {
                detail: format!(
                    "worktree at {} has an index tree different from expected base {base}",
                    worktree.root().display()
                ),
            });
        }
        Ok(())
    }

    pub(super) fn verify_sparse_recovery_worktree_state(
        &self,
        dest: &Path,
        branch: &str,
        base: &str,
    ) -> Result<GitRepo, GitError> {
        let worktree = self.verify_fresh_sparse_recovery_identity(dest, branch, base)?;
        let index_entries = run_git_bytes(worktree.root(), &["ls-files", "--stage", "-z"])?;
        if index_entries.is_empty() {
            Self::verify_sparse_worktree_has_no_untracked_or_ignored(&worktree, dest)?;
            return Ok(worktree);
        }

        self.verify_sparse_recovery_index_matches_base(&worktree, base)?;
        self.verify_fresh_sparse_recovery_worktree(dest, branch, base)
    }
}
