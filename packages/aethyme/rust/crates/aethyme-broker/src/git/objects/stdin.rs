//! Running a command with standard input.

use super::*;

impl GitRepo {
    /// Run git with `input` on stdin and return its stdout. The input is
    /// staged into an anonymous file so the child runner has no writer thread
    /// that could outlive the command deadline.
    pub(in super::super) fn run_git_with_stdin(
        &self,
        args: &[&str],
        commits: &[String],
    ) -> Result<Vec<u8>, GitError> {
        self.run_git_with_stdin_within_output_limit(args, commits)?
            .ok_or_else(|| GitError::Git {
                args: args.join(" "),
                stderr: format!(
                    "Git batch output exceeded {MAX_GIT_BATCH_OUTPUT_BYTES} bytes per stream"
                ),
            })
    }

    /// [`Self::run_git_with_stdin`], with `None` for output past the batch
    /// limit so a caller holding a fallback can take it.
    pub(in super::super) fn run_git_with_stdin_within_output_limit(
        &self,
        args: &[&str],
        commits: &[String],
    ) -> Result<Option<Vec<u8>>, GitError> {
        let args_display = args.join(" ");
        let started = Instant::now();
        let deadline = effective_git_deadline(&args_display, git_timeout(), started)?;
        let input = git_batch_input(commits, deadline)
            .map_err(|error| git_batch_input_error(&args_display, started, deadline, error))?;
        let budget = remaining_git_budget(&args_display, deadline)?;
        let mut command = git_command();
        command
            .args(args)
            .current_dir(&self.root)
            .env("GIT_OPTIONAL_LOCKS", "0");
        let output = crate::bounded_output::output_with_input_limited(
            &mut command,
            input,
            budget,
            MAX_GIT_BATCH_OUTPUT_BYTES,
        )
        .map_err(|source| GitError::Spawn {
            args: args_display.clone(),
            source,
        })?;
        let output = match output {
            crate::bounded_output::LimitedOutput::Completed(output) => output,
            crate::bounded_output::LimitedOutput::Deadline => {
                note_git_timeout();
                return Err(GitError::timed_out_running(
                    args_display,
                    Some(&self.root),
                    started,
                    deadline_is_outer(deadline),
                    budget,
                ));
            }
            crate::bounded_output::LimitedOutput::OutputLimit => return Ok(None),
        };
        if !output.status.success() {
            return Err(GitError::Git {
                args: args_display,
                stderr: String::from_utf8_lossy(&output.stderr).trim().to_string(),
            });
        }
        Ok(Some(output.stdout))
    }
}
