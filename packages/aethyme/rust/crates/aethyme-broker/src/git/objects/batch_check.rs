//! Which objects exist, asked in one child.

use super::*;

impl GitRepo {
    /// One bounded `cat-file --batch-check` over queries that hold no line
    /// breaks.
    pub(super) fn batch_check_objects(
        &self,
        queries: &[(&str, &str)],
    ) -> Result<Vec<Option<String>>, GitError> {
        if queries.is_empty() {
            return Ok(Vec::new());
        }
        let args = "cat-file --batch-check=%(objectname) %(objecttype)";
        if queries.len() > MAX_GIT_BATCH_QUERY_COUNT {
            return Err(GitError::Git {
                args: args.into(),
                stderr: format!("Git batch exceeded {MAX_GIT_BATCH_QUERY_COUNT} queries"),
            });
        }
        let started = Instant::now();
        let deadline = effective_git_deadline(args, git_timeout(), started)?;
        let input = git_batch_check_input(queries, deadline)
            .map_err(|error| git_batch_input_error(args, started, deadline, error))?;
        let budget = remaining_git_budget(args, deadline)?;
        let mut command = git_command();
        command
            .args(["cat-file", "--batch-check=%(objectname) %(objecttype)"])
            .current_dir(&self.root);
        let output = match crate::bounded_output::output_with_input_limited(
            &mut command,
            input,
            budget,
            MAX_GIT_BATCH_OUTPUT_BYTES,
        )
        .map_err(|source| GitError::Spawn {
            args: args.into(),
            source,
        })? {
            crate::bounded_output::LimitedOutput::Completed(output) => output,
            crate::bounded_output::LimitedOutput::Deadline => {
                note_git_timeout();
                return Err(GitError::timed_out_running(
                    args,
                    Some(&self.root),
                    started,
                    deadline_is_outer(deadline),
                    budget,
                ));
            }
            crate::bounded_output::LimitedOutput::OutputLimit => {
                return Err(GitError::Git {
                    args: args.into(),
                    stderr: format!(
                        "Git batch output exceeded {MAX_GIT_BATCH_OUTPUT_BYTES} bytes per stream"
                    ),
                });
            }
        };
        if !output.status.success() {
            return Err(GitError::Git {
                args: args.into(),
                stderr: String::from_utf8_lossy(&output.stderr).trim().to_string(),
            });
        }
        let stdout = String::from_utf8_lossy(&output.stdout);
        let answers = stdout
            .lines()
            .map(|line| {
                // "<oid> <kind>" for an entry, "<input> missing" (or
                // "ambiguous") when the path does not resolve. The input is
                // echoed only on those, so the last field is always the kind.
                let mut fields = line.rsplitn(2, ' ');
                let kind = fields.next().unwrap_or_default();
                let oid = fields.next().unwrap_or_default();
                matches!(kind, "blob" | "tree" | "submodule" | "commit" | "tag")
                    .then(|| oid.to_string())
            })
            .collect::<Vec<_>>();
        if answers.len() != queries.len() {
            return Err(GitError::Git {
                args: args.into(),
                stderr: format!("expected {} answers, read {}", queries.len(), answers.len()),
            });
        }
        if Instant::now() >= deadline {
            note_git_timeout();
            return Err(GitError::timed_out_running(
                args,
                Some(&self.root),
                started,
                deadline_is_outer(deadline),
                deadline.saturating_duration_since(started),
            ));
        }
        Ok(answers)
    }
}
