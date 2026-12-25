//! Patch ids of first-parent commits and of ranges.

use super::*;

impl GitRepo {
    /// Reuse only successful, complete batches; missing IDs represent empty
    /// diffs, never errors. Callers still perform their exact tree checks.
    pub(in super::super) fn cached_first_parent_patch_ids(
        &self,
        commits: &[String],
        cache: &mut PatchIdCache,
    ) -> Result<BTreeMap<String, String>, GitError> {
        // A warm cache must not bypass the caller's inspection deadline.
        let started = Instant::now();
        effective_git_deadline("cached patch-id", git_timeout(), started)?;
        let missing = commits
            .iter()
            .filter(|commit| {
                !cache
                    .entries
                    .contains_key(&(self.root.clone(), (*commit).clone()))
            })
            .cloned()
            .collect::<Vec<_>>();
        let fresh = self.first_parent_patch_ids(&missing)?;
        let mut result = fresh.clone();
        for commit in commits {
            let key = (self.root.clone(), commit.clone());
            if let Some(value) = cache.entries.get(&key) {
                #[cfg(test)]
                {
                    cache.hits += 1;
                }
                if let Some(value) = value {
                    result.insert(commit.clone(), value.clone());
                }
            } else if cache.entries.len() < MAX_PATCH_ID_CACHE_ENTRIES {
                cache.entries.insert(key, fresh.get(commit).cloned());
            }
        }
        Ok(result)
    }

    /// Verbatim patch id (`git patch-id --verbatim`) of each commit's diff against its
    /// first parent --
    /// [`Self::patch_id_between`] for `parent..commit` -- from one `git log -p`
    /// streamed into one `git patch-id`, however many commits are named.
    /// Commits whose diff is empty have no patch id and are absent from the
    /// map. Pass only commits that have a parent: a root commit would be
    /// diffed against the empty tree.
    pub fn first_parent_patch_ids(
        &self,
        commits: &[String],
    ) -> Result<BTreeMap<String, String>, GitError> {
        let mut patch_ids = BTreeMap::new();
        if commits.is_empty() {
            return Ok(patch_ids);
        }
        let log_args = first_parent_patch_id_log_args();
        let pipeline_args = format!("{} | patch-id --verbatim", log_args.join(" "));
        let started = Instant::now();
        let deadline = effective_git_deadline(&pipeline_args, git_timeout(), started)?;
        let input = git_batch_input(commits, deadline)
            .map_err(|error| git_batch_input_error(&pipeline_args, started, deadline, error))?;
        let budget = remaining_git_budget(&pipeline_args, deadline)?;
        let mut log = git_command();
        log.args(&log_args).current_dir(&self.root);
        // The diff streams from one process into the other through a pipe,
        // so it is never held in memory however much history it covers.
        let mut patch_id = git_command();
        patch_id.args(PATCH_ID_ARGS).current_dir(&self.root);
        let output = crate::bounded_output::pipeline_with_input_limited(
            &mut log,
            input,
            &mut patch_id,
            budget,
            MAX_GIT_BATCH_OUTPUT_BYTES,
        )
        .map_err(|source| GitError::Spawn {
            args: pipeline_args.clone(),
            source,
        })?;
        let (log_status, log_stderr, output) = match output {
            crate::bounded_output::LimitedPipelineOutput::Completed {
                first_status,
                first_stderr,
                second,
            } => (first_status, first_stderr, second),
            crate::bounded_output::LimitedPipelineOutput::Deadline => {
                note_git_timeout();
                return Err(GitError::timed_out_running(
                    pipeline_args,
                    Some(&self.root),
                    started,
                    deadline_is_outer(deadline),
                    budget,
                ));
            }
            crate::bounded_output::LimitedPipelineOutput::OutputLimit => {
                return Err(GitError::Git {
                    args: pipeline_args,
                    stderr: format!(
                        "streamed Git output exceeded {MAX_GIT_BATCH_OUTPUT_BYTES} bytes per captured stream"
                    ),
                });
            }
        };
        if !log_status.success() {
            return Err(GitError::Git {
                args: log_args.join(" "),
                stderr: String::from_utf8_lossy(&log_stderr).trim().to_string(),
            });
        }
        if !output.status.success() {
            return Err(GitError::Git {
                args: "patch-id --verbatim".into(),
                stderr: String::from_utf8_lossy(&output.stderr).trim().to_string(),
            });
        }
        for line in String::from_utf8_lossy(&output.stdout).lines() {
            let mut fields = line.split_whitespace();
            if let (Some(patch), Some(commit)) = (fields.next(), fields.next()) {
                patch_ids.insert(commit.to_string(), patch.to_string());
            }
        }
        Ok(patch_ids)
    }

    /// Verbatim patch id (`git patch-id --verbatim`) for the cumulative diff
    /// `from..to`, using the same pinned diff rendering as
    /// [`Self::first_parent_patch_ids`]. Empty diffs have no patch id and
    /// return `None`.
    pub fn patch_id_between(&self, from: &str, to: &str) -> Result<Option<String>, GitError> {
        let mut diff_args = vec!["diff"];
        diff_args.extend(patch_id_diff_args());
        diff_args.extend([from, to, "--"]);
        let diff_args_display = diff_args.join(" ");
        let mut command = git_command();
        command.args(&diff_args).current_dir(&self.root);
        let diff = command.output().map_err(|source| GitError::Spawn {
            args: diff_args_display.clone(),
            source,
        })?;
        if !diff.status.success() {
            return Err(GitError::Git {
                args: diff_args_display,
                stderr: String::from_utf8_lossy(&diff.stderr).trim().to_string(),
            });
        }
        if diff.stdout.is_empty() {
            return Ok(None);
        }
        let mut child = git_command()
            .args(PATCH_ID_ARGS)
            .current_dir(&self.root)
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .map_err(|source| GitError::Spawn {
                args: "patch-id --verbatim".into(),
                source,
            })?;
        child
            .stdin
            .as_mut()
            .ok_or_else(|| GitError::Git {
                args: "patch-id --verbatim".into(),
                stderr: "failed to open patch-id stdin".into(),
            })?
            .write_all(&diff.stdout)
            .map_err(|source| GitError::Spawn {
                args: "patch-id --verbatim stdin".into(),
                source,
            })?;
        let output = child.wait_with_output().map_err(|source| GitError::Spawn {
            args: "patch-id --verbatim".into(),
            source,
        })?;
        if !output.status.success() {
            return Err(GitError::Git {
                args: "patch-id --verbatim".into(),
                stderr: String::from_utf8_lossy(&output.stderr).trim().to_string(),
            });
        }
        Ok(String::from_utf8_lossy(&output.stdout)
            .split_whitespace()
            .next()
            .map(str::to_string))
    }
}
