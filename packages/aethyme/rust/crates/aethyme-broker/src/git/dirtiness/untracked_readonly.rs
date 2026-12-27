//! Untracked files listed without writing to the index.

use super::*;

impl GitRepo {
    /// Untracked, non-ignored paths via `ls-files`, which never writes the
    /// index (unlike `status`, which may refresh it).
    pub fn untracked_paths_readonly(&self) -> Result<Vec<String>, GitError> {
        Ok(parse_nul_paths(&run_git(
            &self.root,
            &["ls-files", "--others", "--exclude-standard", "-z"],
        )?))
    }

    /// Narrow small overlap scans. Callers still intersect exact paths
    /// because Git expands directory arguments to their descendants.
    pub(crate) fn untracked_candidates_readonly(
        &self,
        paths: &[String],
    ) -> Result<Vec<String>, GitError> {
        if paths.is_empty() {
            return Ok(Vec::new());
        }
        if paths.len() <= 32
            && paths.iter().all(|p| {
                !p.is_empty()
                    && !p.contains(['\0', '\u{fffd}'])
                    && !Path::new(p).is_absolute()
                    && !p.split('/').any(|part| part == "..")
            })
            && paths.iter().map(|p| p.len() + 1).sum::<usize>() <= MAX_LITERAL_PATHSPEC_BATCH_BYTES
        {
            let mut args = vec![
                "--literal-pathspecs",
                "ls-files",
                "--others",
                "--exclude-standard",
                "-z",
                "--",
            ];
            args.extend(paths.iter().map(String::as_str));
            if let Ok(output) = run_git(&self.root, &args) {
                return Ok(parse_nul_paths(&output));
            }
        }
        self.untracked_paths_readonly()
    }

    pub fn untracked_paths(&self) -> Result<Vec<String>, GitError> {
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
        .filter(|(xy, _path)| is_untracked_status(*xy))
        .map(|(_xy, path)| path)
        .collect())
    }

    /// True when the checkout has uncommitted changes or untracked files —
    /// the guard `broker cleanup` consults before removing a worktree.
    ///
    /// Deliberately expressed as "are there any dirty paths" rather than "is
    /// the output non-empty". The raw-emptiness spelling was the last
    /// porcelain reader in this module that did not go through the validated
    /// grammar, and it is what made six bytes of wrapper decoration read as a
    /// dirty worktree -- every worktree on the machine, permanently
    /// ineligible for cleanup (#176).
    pub fn is_dirty(&self) -> Result<bool, GitError> {
        Ok(!self.dirty_paths()?.is_empty())
    }
}
