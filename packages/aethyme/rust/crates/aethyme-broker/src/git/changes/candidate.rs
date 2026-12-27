//! A patch and a commit of the working state, built aside.

use super::*;

impl GitRepo {
    pub fn working_state_commit(&self, paths: &[String]) -> Result<Option<String>, GitError> {
        let dirty = self.dirty_tracked_among(paths)?;
        if dirty.is_empty() {
            return Ok(None);
        }
        let real_index = run_git(&self.root, &["rev-parse", "--git-path", "index"])?;
        let real_index = self.root.join(real_index.trim());
        let scratch = tempfile::NamedTempFile::new().map_err(|source| GitError::Spawn {
            args: "working state index".into(),
            source,
        })?;
        std::fs::copy(&real_index, scratch.path()).map_err(|source| GitError::Spawn {
            args: "working state index".into(),
            source,
        })?;
        let index = scratch.path().to_string_lossy().into_owned();
        let mut add = vec!["add", "-u", "--"];
        add.extend(dirty.iter().map(String::as_str));
        run_git_with_index(&self.root, &index, &add)?;
        let tree = run_git_with_index(&self.root, &index, &["write-tree"])?;
        let output = git_command()
            .args([
                "commit-tree",
                tree.trim(),
                "-p",
                "HEAD",
                "-m",
                "aethyme: working state for overlap classification",
            ])
            .env("GIT_AUTHOR_NAME", "aethyme")
            .env("GIT_AUTHOR_EMAIL", "aethyme@localhost")
            .env("GIT_COMMITTER_NAME", "aethyme")
            .env("GIT_COMMITTER_EMAIL", "aethyme@localhost")
            .current_dir(&self.root)
            .output()
            .map_err(|source| GitError::Spawn {
                args: "commit-tree".into(),
                source,
            })?;
        if !output.status.success() {
            return Err(GitError::Git {
                args: "commit-tree".into(),
                stderr: String::from_utf8_lossy(&output.stderr).trim().to_string(),
            });
        }
        Ok(Some(
            String::from_utf8_lossy(&output.stdout).trim().to_string(),
        ))
    }
}

impl GitRepo {
    /// Patch from the exact commit to an isolated working copy.
    pub(crate) fn isolated_working_patch(&self, commit: &str) -> Result<Vec<u8>, GitError> {
        run_isolated_graph_git(
            &self.root,
            &[
                "diff",
                "--no-color",
                "--no-ext-diff",
                "--no-textconv",
                "--no-renames",
                "--binary",
                commit,
                "--",
            ],
        )
    }

    /// Write a synthetic commit in a disposable repository and move its
    /// detached HEAD and private index to that commit without rewriting files.
    pub(crate) fn isolated_candidate_commit(
        &self,
        base: &str,
        tree: &str,
    ) -> Result<String, GitError> {
        graph_snapshot_object_format(base)?;
        graph_snapshot_object_format(tree)?;
        let bytes = run_isolated_graph_git(
            &self.root,
            &[
                "-c",
                "user.name=Aethyme",
                "-c",
                "user.email=broker@aethyme.local",
                "commit-tree",
                tree,
                "-p",
                base,
                "-m",
                "Aethyme semantic patch preview",
            ],
        )?;
        let commit = std::str::from_utf8(&bytes)
            .map_err(|_| graph_snapshot_error("invalid candidate commit ID"))?
            .trim();
        graph_snapshot_object_format(commit)?;
        run_isolated_graph_git(&self.root, &["reset", "--quiet", "--mixed", commit])?;
        Ok(commit.to_owned())
    }
}
