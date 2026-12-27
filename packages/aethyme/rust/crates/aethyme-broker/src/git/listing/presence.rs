//! Whether something exists or is tracked under a path.

use super::*;

impl GitRepo {
    /// Whether `treeish` has an entry at `path` (a file or a directory):
    /// one `ls-tree` lookup, no checkout read.
    pub(crate) fn tree_has_path(&self, treeish: &str, path: &str) -> Result<bool, GitError> {
        let listed = run_git(&self.root, &["ls-tree", "--name-only", treeish, "--", path])?;
        Ok(!listed.trim().is_empty())
    }

    /// Whether the index or the working tree holds any path under `path`
    /// that Git would hash: tracked entries and untracked, non-ignored files.
    pub(crate) fn index_or_untracked_under(&self, path: &str) -> Result<bool, GitError> {
        let listed = run_git(
            &self.root,
            &[
                "ls-files",
                "-c",
                "-o",
                "--exclude-standard",
                "-z",
                "--",
                path,
            ],
        )?;
        Ok(!listed.trim_matches('\0').trim().is_empty())
    }

    /// Whether one repository-relative path is present in the committed/staged
    /// index. An untracked gate definition cannot exist in a spawned worktree.
    pub fn is_tracked(&self, path: &str) -> Result<bool, GitError> {
        Ok(!run_git(&self.root, &["ls-files", "--cached", "-z", "--", path])?.is_empty())
    }
}

impl GitRepo {
    pub(crate) fn path_is_untracked(&self, path: &str) -> Result<bool, GitError> {
        let listed = run_git(
            &self.root,
            &["ls-files", "--others", "--exclude-standard", "--", path],
        )?;
        Ok(!listed.trim().is_empty())
    }
}
