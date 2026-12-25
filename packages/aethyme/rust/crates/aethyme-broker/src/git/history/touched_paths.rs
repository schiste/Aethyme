//! Paths touched along a range.

use super::*;

impl GitRepo {
    /// Every path any non-merge commit in `from..to` changed, both sides of a
    /// rename included, sorted and deduplicated. Unlike the net diff, a path
    /// one commit changed and a later one restored is still listed.
    pub(crate) fn paths_touched_between(
        &self,
        from: &str,
        to: &str,
    ) -> Result<Vec<String>, GitError> {
        let range = format!("{from}..{to}");
        let out = run_git(
            &self.root,
            &[
                "log",
                "--no-merges",
                "--no-renames",
                "--name-only",
                "--format=",
                "-z",
                &range,
            ],
        )?;
        let mut paths = out
            .split('\0')
            .map(|path| path.trim_matches('\n'))
            .filter(|path| !path.is_empty())
            .map(str::to_string)
            .collect::<Vec<_>>();
        paths.sort();
        paths.dedup();
        Ok(paths)
    }

    /// Tree object referenced by a commit.
    /// `(status, path)` for every path a commit changed, against its first
    /// parent. Status is git's name-status letter: `A`, `M`, `D`, and so on.
    pub fn commit_changed_paths(&self, commit: &str) -> Result<Vec<(String, String)>, GitError> {
        let out = run_git(
            &self.root,
            &[
                "diff-tree",
                "--no-commit-id",
                "--name-status",
                "-r",
                "-m",
                "--first-parent",
                commit,
            ],
        )?;
        Ok(parse_name_status(&out))
    }

    /// [`Self::commit_changed_paths`] of every commit, concatenated in order,
    /// from one `diff-tree` however many commits are named.
    pub(crate) fn commits_changed_paths(
        &self,
        commits: &[String],
    ) -> Result<Vec<(String, String)>, GitError> {
        if commits.is_empty() {
            return Ok(Vec::new());
        }
        let stdout = self.run_git_with_stdin(
            &[
                "diff-tree",
                "--stdin",
                "--no-commit-id",
                "--name-status",
                "-r",
                "-m",
                "--first-parent",
            ],
            commits,
        )?;
        Ok(parse_name_status(&String::from_utf8_lossy(&stdout)))
    }
}
