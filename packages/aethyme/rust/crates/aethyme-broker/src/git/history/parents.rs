//! Parents and shapes of commits.

use super::*;

/// A commit's tree and parents, in Git's stored parent order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommitShape {
    pub tree: String,
    pub parents: Vec<String>,
}

/// One commit from a `git log` walk.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct LoggedCommit {
    pub sha: String,
    /// Committer time, Unix epoch milliseconds.
    pub committed_at_ms: i64,
    pub subject: String,
}

impl GitRepo {
    /// Every parent of a commit, in Git's stored order.
    pub fn commit_parents(&self, commit: &str) -> Result<Vec<String>, GitError> {
        let line = run_git(&self.root, &["rev-list", "--parents", "-n", "1", commit])?;
        Ok(line
            .split_whitespace()
            .skip(1)
            .map(str::to_string)
            .collect())
    }

    pub(crate) fn commit_parents_until_with_limit(
        &self,
        commit: &str,
        deadline: Instant,
        max_output_bytes: usize,
    ) -> Result<Vec<String>, GitError> {
        let args = [
            "--no-replace-objects",
            "rev-list",
            "--parents",
            "-n",
            "1",
            commit,
        ];
        let deadline = active_git_deadline().map_or(deadline, |active| active.min(deadline));
        ensure_bounded_git_listing_before(deadline, &args)?;
        if std::env::vars_os().any(|(key, _)| unsafe_session_commit_git_environment_key(&key)) {
            return Err(GitError::UntrustedOutput {
                detail:
                    "inherited Git routing or configuration overrides make commit ancestry unknown"
                        .into(),
            });
        }
        let mut command = git_command();
        command.args(args).current_dir(&self.root);
        let output =
            run_git_process_output_limited(&mut command, &args, deadline, max_output_bytes)?;
        if !output.status.success() {
            return Err(GitError::Git {
                args: args.join(" "),
                stderr: String::from_utf8_lossy(&output.stderr).trim().to_owned(),
            });
        }
        ensure_bounded_git_listing_before(deadline, &args)?;
        if output.stdout.last() != Some(&b'\n')
            || output.stdout[..output.stdout.len().saturating_sub(1)].contains(&b'\n')
        {
            return Err(GitError::UntrustedOutput {
                detail: "git returned an incomplete commit ancestry record".into(),
            });
        }
        let mut fields =
            output.stdout[..output.stdout.len() - 1].split(|byte| byte.is_ascii_whitespace());
        let object = fields.next().ok_or_else(|| GitError::UntrustedOutput {
            detail: "git returned an empty commit ancestry record".into(),
        })?;
        if !valid_git_object_id(object) || object != commit.as_bytes() {
            return Err(GitError::UntrustedOutput {
                detail: "git returned a malformed commit object id".into(),
            });
        }
        let mut parents = Vec::new();
        for parent in fields.filter(|field| !field.is_empty()) {
            if !valid_git_object_id(parent) {
                return Err(GitError::UntrustedOutput {
                    detail: "git returned a malformed parent object id".into(),
                });
            }
            parents.push(String::from_utf8(parent.to_vec()).map_err(|_| {
                GitError::UntrustedOutput {
                    detail: "git returned a non-UTF-8 parent object id".into(),
                }
            })?);
        }
        Ok(parents)
    }

    /// Commits reachable from `to` that descend from `from`, excluding
    /// `from` itself (`rev-list --ancestry-path from..to`).
    pub fn descendants_towards(&self, from: &str, to: &str) -> Result<Vec<String>, GitError> {
        Ok(run_git(
            &self.root,
            &["rev-list", "--ancestry-path", &format!("{from}..{to}")],
        )?
        .lines()
        .map(str::to_string)
        .collect())
    }

    /// Tree and parents of each commit, keyed by commit, from one
    /// `git log --no-walk` however many commits are named. Every requested
    /// commit must resolve; a missing one is an error, as a per-commit
    /// `rev-parse` would have been.
    pub fn commit_shapes(
        &self,
        commits: &[String],
    ) -> Result<BTreeMap<String, CommitShape>, GitError> {
        let mut shapes = BTreeMap::new();
        if commits.is_empty() {
            return Ok(shapes);
        }
        let args = [
            "log",
            "--no-walk=unsorted",
            "--stdin",
            "--no-color",
            "--format=%H %T %P",
        ];
        let stdout = self.run_git_with_stdin(&args, commits)?;
        for line in String::from_utf8_lossy(&stdout).lines() {
            let mut fields = line.split_whitespace();
            let (Some(commit), Some(tree)) = (fields.next(), fields.next()) else {
                continue;
            };
            shapes.insert(
                commit.to_string(),
                CommitShape {
                    tree: tree.to_string(),
                    parents: fields.map(str::to_string).collect(),
                },
            );
        }
        if let Some(missing) = commits.iter().find(|commit| !shapes.contains_key(*commit)) {
            return Err(GitError::Git {
                args: args.join(" "),
                stderr: format!("no commit shape reported for {missing}"),
            });
        }
        Ok(shapes)
    }
}
