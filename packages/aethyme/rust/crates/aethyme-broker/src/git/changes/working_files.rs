//! The files a checkout has changed.

use super::*;

impl GitRepo {
    /// Tracked-file changes (committed + staged + unstaged) against
    /// `base`, plus untracked files: the diff surface implicit leases are
    /// derived from. NUL-separated output because shim-decorated
    /// line output was observed minting leases named `""` and
    /// `"--- Changes ---"` (2026-07-17 operational data).
    pub fn changed_files(&self, base: &str) -> Result<Vec<String>, GitError> {
        let mut files =
            parse_nul_paths(&run_git(&self.root, &["diff", "--name-only", "-z", base])?);
        let untracked = run_git(
            &self.root,
            &["ls-files", "--others", "--exclude-standard", "-z"],
        )?;
        files.extend(parse_nul_paths(&untracked));
        files.sort();
        files.dedup();
        Ok(files)
    }

    /// Every file the checkout's working state consists of: tracked paths
    /// plus untracked, non-ignored ones, relative to the root. It is the
    /// same surface `working_tree_hash` hashes, so it names exactly the
    /// sources a gate verdict claims to be about. A tracked path deleted
    /// in the worktree is still listed; callers must tolerate its absence.
    pub fn working_state_files(&self) -> Result<Vec<String>, GitError> {
        let listed = run_git(
            &self.root,
            &[
                "ls-files",
                "--cached",
                "--others",
                "--exclude-standard",
                "-z",
            ],
        )?;
        let mut files = parse_nul_paths(&listed);
        files.sort();
        files.dedup();
        Ok(files)
    }

    /// Paths staged for the next commit (`git diff --cached --name-only`)
    /// — the selection surface of the derived pre-commit hook. Inherits
    /// GIT_INDEX_FILE when git set one, so partial commits see exactly
    /// what will be committed.
    pub fn staged_files(&self) -> Result<Vec<String>, GitError> {
        Ok(run_git(&self.root, &["diff", "--cached", "--name-only"])?
            .lines()
            .map(str::to_string)
            .collect())
    }

    /// Files changed by the HEAD commit — what the post-commit conflict
    /// radar compares against other sessions' leases. `--root` makes the
    /// initial commit report its files too.
    pub fn head_changed_files(&self) -> Result<Vec<String>, GitError> {
        Ok(parse_path_lines(&run_git(
            &self.root,
            &[
                "diff-tree",
                "--no-commit-id",
                "--name-only",
                "-r",
                "--root",
                "HEAD",
            ],
        )?))
    }
}
