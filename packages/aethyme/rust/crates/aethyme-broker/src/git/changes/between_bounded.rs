//! The same under limits and a rename policy.

use super::*;

impl GitRepo {
    /// Renames git detects between two commits, as `old -> new`.
    ///
    /// Computed once over the whole diff rather than per path: rename detection
    /// needs to see both sides, so a pathspec limited to the old name would hide
    /// the new one and report a plain deletion.
    pub fn renames_between(&self, from: &str, to: &str) -> Result<Vec<(String, String)>, GitError> {
        let out = run_git(
            &self.root,
            &[
                "diff",
                "-M",
                "--diff-filter=R",
                "--name-status",
                "--no-renames-empty",
                from,
                to,
            ],
        )
        .or_else(|_| {
            // Older git does not know --no-renames-empty.
            run_git(
                &self.root,
                &["diff", "-M", "--diff-filter=R", "--name-status", from, to],
            )
        })?;
        Ok(out
            .lines()
            .filter_map(|line| {
                let mut parts = line.split('\t');
                let status = parts.next()?;
                if !status.starts_with('R') {
                    return None;
                }
                let old = parts.next()?.trim().to_string();
                let new = parts.next()?.trim().to_string();
                (!old.is_empty() && !new.is_empty()).then_some((old, new))
            })
            .collect())
    }

    /// A bounded complete path census for a local commit delta. Unlike the
    /// compatibility API above, this refuses when either the byte or path
    /// count cap is reached so a commit guard never treats a partial listing
    /// as an ownership proof.
    pub(crate) fn changed_between_until_with_limits(
        &self,
        from: &str,
        to: &str,
        deadline: Instant,
        max_output_bytes: usize,
        max_path_fields: usize,
    ) -> Result<Vec<String>, GitError> {
        require_trustworthy_porcelain()?;
        let args = [
            "--no-replace-objects",
            "diff",
            "--name-only",
            "--no-renames",
            "--no-ext-diff",
            "--no-textconv",
            "--ignore-submodules=none",
            "-z",
            from,
            to,
            "--",
        ];
        let deadline = active_git_deadline().map_or(deadline, |active| active.min(deadline));
        ensure_bounded_git_listing_before(deadline, &args)?;
        if std::env::vars_os().any(|(key, _)| unsafe_session_commit_git_environment_key(&key)) {
            return Err(GitError::UntrustedOutput {
                detail: "inherited Git routing or configuration overrides make the commit path census unknown".into(),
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
        let paths = parse_nul_paths_strict(&output.stdout, &args)?;
        if paths.len() > max_path_fields {
            return Err(GitError::UntrustedOutput {
                detail: format!(
                    "git {} returned more than {max_path_fields} changed paths",
                    args.join(" ")
                ),
            });
        }
        ensure_bounded_git_listing_before(deadline, &args)?;
        Ok(paths)
    }

    pub(super) fn changed_between_with_rename_policy(
        &self,
        from: &str,
        to: &str,
        rename_policy: &str,
    ) -> Result<Vec<String>, GitError> {
        require_trustworthy_porcelain()?;
        let args = [
            "diff",
            "--name-only",
            rename_policy,
            "--no-ext-diff",
            "--no-textconv",
            "--ignore-submodules=none",
            "-z",
            from,
            to,
            "--",
        ];
        let out = run_git_bytes(&self.root, &args)?;
        parse_nul_paths_strict(&out, &args)
    }
}
