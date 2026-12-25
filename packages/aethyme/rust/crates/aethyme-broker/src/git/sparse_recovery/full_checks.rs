//! That the recovered worktree is complete.

use super::*;

impl GitRepo {
    pub(super) fn verify_full_sparse_recovery_worktree(
        &self,
        dest: &Path,
        branch: &str,
        base: &str,
    ) -> Result<GitRepo, GitError> {
        let worktree = self.verify_fresh_sparse_recovery_worktree(dest, branch, base)?;
        let entries = run_git_bytes(worktree.root(), &["ls-files", "-t", "-z"])?;
        if entries
            .split(|byte| *byte == 0)
            .any(|entry| entry.starts_with(b"S "))
        {
            return Err(GitError::UntrustedOutput {
                detail: format!(
                    "worktree at {} still has sparse skip-worktree entries after full recovery",
                    dest.display()
                ),
            });
        }
        Ok(worktree)
    }

    pub(in super::super) fn sparse_recovery_retained_error(
        dest: &Path,
        branch: &str,
        base: &str,
        reason: impl std::fmt::Display,
    ) -> GitError {
        GitError::Git {
            args: "sparse-checkout recovery".into(),
            stderr: format!(
                "{reason}; partial worktree retained at {} on branch {branch} (expected base {base}); inspect it before cleanup",
                dest.display()
            ),
        }
    }
}
