//! The commits of a range, oldest first.

use super::*;

impl GitRepo {
    /// Commits reachable from `to` but not `from`, oldest first.
    pub fn commits_between_oldest(&self, from: &str, to: &str) -> Result<Vec<String>, GitError> {
        let range = format!("{from}..{to}");
        Ok(run_git(&self.root, &["rev-list", "--reverse", &range])?
            .lines()
            .map(str::to_string)
            .collect())
    }

    /// Commits reachable from `to` but not `from`, oldest first, with bounded
    /// process time and captured output. An incomplete listing is an error;
    /// callers must not interpret it as a complete history window.
    pub(crate) fn commits_between_oldest_bounded(
        &self,
        from: &str,
        to: &str,
        max_output_bytes: usize,
    ) -> Result<Vec<String>, GitError> {
        let range = format!("{from}..{to}");
        let args = "rev-list --reverse";
        let started = Instant::now();
        let deadline = effective_git_deadline(args, git_timeout(), started)?;
        let budget = remaining_git_budget(args, deadline)?;
        let mut command = git_command();
        command
            .args(["rev-list", "--reverse", &range])
            .current_dir(&self.root);
        let output =
            match crate::bounded_output::output_limited(&mut command, budget, max_output_bytes)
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
                            "Git command output exceeded {max_output_bytes} bytes per stream"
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
        Ok(String::from_utf8_lossy(&output.stdout)
            .lines()
            .map(str::to_string)
            .collect())
    }

    /// Commits reachable from `head` but not `excluded`, oldest first.
    /// Unlike a `from..to` range this remains meaningful when the two
    /// histories have diverged.
    pub fn commits_excluding_oldest(
        &self,
        head: &str,
        excluded: &str,
    ) -> Result<Vec<String>, GitError> {
        self.commits_excluding_all_oldest(head, &[excluded])
    }

    /// [`Self::commits_excluding_oldest`] for commits none of `excluded`
    /// reaches.
    pub(crate) fn commits_excluding_all_oldest(
        &self,
        head: &str,
        excluded: &[&str],
    ) -> Result<Vec<String>, GitError> {
        let mut args = vec!["rev-list", "--reverse", head, "--not"];
        args.extend_from_slice(excluded);
        Ok(run_git(&self.root, &args)?
            .lines()
            .map(str::to_string)
            .collect())
    }
}
