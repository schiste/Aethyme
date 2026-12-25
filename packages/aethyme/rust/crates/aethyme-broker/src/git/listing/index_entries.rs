//! Index, untracked and status entries under a path.

use super::*;

impl GitRepo {
    /// Index entries (mode, blob id, stage, path) under `pathspec`, NUL
    /// separated, from `git ls-files -s -z`. Read-only; content-addressed, so
    /// two checkouts holding the same files answer the same bytes.
    pub(crate) fn index_entries_under(&self, pathspec: &str) -> Result<Vec<u8>, GitError> {
        run_git_bytes(&self.root, &["ls-files", "-s", "-z", "--", pathspec])
    }

    /// Untracked, not ignored files under `pathspec`, from
    /// `git ls-files -o --exclude-standard -z`. Unlike `status` it never runs
    /// a clean filter or any other repository-configured driver.
    pub(crate) fn untracked_files_under(&self, pathspec: &str) -> Result<Vec<u8>, GitError> {
        run_git_bytes(
            &self.root,
            &["ls-files", "-o", "--exclude-standard", "-z", "--", pathspec],
        )
    }

    /// Working-tree changes under `pathspec` (untracked files included), from
    /// `git status --porcelain=v1 -z`. Read-only: optional locks are off.
    pub(crate) fn status_entries_under(&self, pathspec: &str) -> Result<Vec<u8>, GitError> {
        run_git_bytes(
            &self.root,
            &[
                "status",
                "--porcelain=v1",
                "-z",
                "--untracked-files=all",
                "--",
                pathspec,
            ],
        )
    }
}

impl GitRepo {
    /// Untracked, unignored files under `paths`.
    pub(crate) fn untracked_under(&self, paths: &[String]) -> Result<Vec<String>, GitError> {
        let mut args = vec![
            "--no-optional-locks",
            "--literal-pathspecs",
            "ls-files",
            "--others",
            "--exclude-standard",
            "--",
        ];
        args.extend(paths.iter().map(String::as_str));
        Ok(run_git(&self.root, &args)?
            .lines()
            .map(str::to_string)
            .collect())
    }
}
