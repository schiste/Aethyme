//! Commits that touched given paths.

use super::*;

impl GitRepo {
    /// The newest `limit` commits in `from..to` touching any of `globs`
    /// (every commit when empty), returned oldest first.
    pub fn commits_touching(
        &self,
        from: &str,
        to: &str,
        globs: &[String],
        limit: usize,
    ) -> Result<Vec<String>, GitError> {
        let range = format!("{from}..{to}");
        let max = format!("--max-count={limit}");
        let pathspecs: Vec<String> = globs.iter().map(|glob| format!(":(glob){glob}")).collect();
        let mut args = vec!["rev-list", max.as_str(), range.as_str()];
        if !pathspecs.is_empty() {
            args.push("--");
            args.extend(pathspecs.iter().map(String::as_str));
        }
        let mut commits: Vec<String> = run_git(&self.root, &args)?
            .lines()
            .map(str::to_string)
            .collect();
        commits.reverse();
        Ok(commits)
    }

    /// The commit on `head`'s first-parent line that brought `commit` in:
    /// `commit` itself when it lies on that line, otherwise the oldest
    /// first-parent descendant of it, the merge that landed it.
    pub fn landing_commit(&self, commit: &str, head: &str) -> Result<String, GitError> {
        let commit = run_git(
            &self.root,
            &["rev-parse", "--verify", &format!("{commit}^{{commit}}")],
        )?;
        let range = format!("{commit}..{head}");
        let listed = run_git(
            &self.root,
            &["rev-list", "--first-parent", "--ancestry-path", &range],
        )?;
        let Some(oldest) = listed.lines().last() else {
            return Ok(commit);
        };
        let parents = self.commit_parents(oldest)?;
        Ok(
            if parents.first().map(String::as_str) == Some(commit.as_str()) {
                commit
            } else {
                oldest.to_string()
            },
        )
    }

    /// First-parent commits in `from..to` that changed each of `paths`,
    /// oldest first, from ONE bounded `git log` (at most `max_commits`
    /// newest first-parent commits, at most `per_path` commits kept per
    /// path). Merges are compared with their first parent, so a change a
    /// merge brought in from its side branch is attributed to the merge.
    ///
    /// This replaces a walk that spawned two Git processes per commit per
    /// path: on a merge-heavy history with an old merge base and several
    /// conflicting paths it ran for over an hour inside `broker submit`.
    pub(crate) fn first_parent_commits_touching_paths(
        &self,
        from: &str,
        to: &str,
        paths: &[String],
        max_commits: usize,
        per_path: usize,
        budget: Duration,
    ) -> Result<BTreeMap<String, Vec<String>>, GitError> {
        if paths.is_empty() || per_path == 0 {
            return Ok(BTreeMap::new());
        }
        let wanted: BTreeSet<&str> = paths.iter().map(String::as_str).collect();
        let range = format!("{from}..{to}");
        let max = format!("--max-count={max_commits}");
        let output = run_git_own_bound(
            &self.root,
            &[
                "-c",
                "core.quotePath=false",
                "log",
                "--first-parent",
                "--diff-merges=first-parent",
                "--no-renames",
                "--name-only",
                "-z",
                "--format=%x01%H",
                &max,
                &range,
            ],
            budget,
        )?;
        Ok(commits_touching_paths_from_log(&output, &wanted, per_path))
    }
}

impl GitRepo {
    /// Commit time, in seconds, of the oldest commit in `base..head` that
    /// touches `path`; `None` when no commit in the range does.
    pub(crate) fn first_commit_time_touching(
        &self,
        base: &str,
        head: &str,
        path: &str,
    ) -> Result<Option<i64>, GitError> {
        let range = format!("{base}..{head}");
        let out = run_git(
            &self.root,
            &["log", "--reverse", "--format=%ct", &range, "--", path],
        )?;
        Ok(out.lines().next().and_then(|line| line.trim().parse().ok()))
    }
}
