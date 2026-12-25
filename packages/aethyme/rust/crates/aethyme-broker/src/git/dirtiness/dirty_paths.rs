//! The dirty paths of a checkout.

use super::*;

impl GitRepo {
    /// Paths with uncommitted or untracked changes — the submit preflight
    /// warns about these because only committed work integrates.
    ///
    /// Refuses outright when no trustworthy `git` was found: this answer
    /// decides whether a worktree may be removed and whether a push may
    /// proceed, and "clean" from a wrapper that swallowed a line is the one
    /// wrong answer that costs work rather than disk. Submodule contents are
    /// included explicitly so user ignore settings cannot make them appear clean.
    pub fn dirty_paths(&self) -> Result<Vec<String>, GitError> {
        require_trustworthy_porcelain()?;
        Ok(parse_porcelain_entries_z(&run_git_bytes(
            &self.root,
            &[
                "status",
                "--porcelain=v1",
                "-z",
                "--untracked-files=all",
                "--ignore-submodules=none",
            ],
        )?)?
        .into_iter()
        .map(|(_, path)| path)
        .collect())
    }

    /// Dirty paths and their untracked subset from one trustworthy status snapshot.
    pub(crate) fn dirty_and_untracked_paths(&self) -> Result<(Vec<String>, Vec<String>), GitError> {
        require_trustworthy_porcelain()?;
        let entries = parse_porcelain_entries_z(&run_git_bytes(
            &self.root,
            &[
                "status",
                "--porcelain=v1",
                "-z",
                "--untracked-files=all",
                "--ignore-submodules=none",
            ],
        )?)?;
        let mut dirty = Vec::with_capacity(entries.len());
        let mut untracked = Vec::new();
        for (status, path) in entries {
            if is_untracked_status(status) {
                untracked.push(path.clone());
            }
            dirty.push(path);
        }
        Ok((dirty, untracked))
    }

    /// Tracked paths whose working content differs from HEAD, limited to
    /// `paths`. Untracked files are not included.
    pub fn dirty_tracked_among(&self, paths: &[String]) -> Result<Vec<String>, GitError> {
        if paths.is_empty() {
            return Ok(Vec::new());
        }
        let mut args = vec!["diff", "--name-only", "-z", "HEAD", "--"];
        args.extend(paths.iter().map(String::as_str));
        Ok(parse_nul_paths(&run_git(&self.root, &args)?))
    }

    /// Tracked paths with staged or unstaged changes. Kept separate from
    /// untracked paths for operations that can safely tolerate unrelated
    /// local files while still refusing modifications to committed state.
    pub fn tracked_dirty_paths(&self) -> Result<Vec<String>, GitError> {
        Ok(parse_porcelain_entries_z(&run_git_bytes(
            &self.root,
            &[
                "status",
                "--porcelain=v1",
                "-z",
                "--untracked-files=all",
                "--ignore-submodules=none",
            ],
        )?)?
        .into_iter()
        .filter(|(xy, _path)| *xy != [b'?', b'?'])
        .map(|(_xy, path)| path)
        .collect())
    }
}
