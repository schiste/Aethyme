//! Whether two commits agree on given paths.

use super::*;

impl GitRepo {
    /// Whether two commits have identical content for the supplied paths.
    ///
    /// Reads a path list, not an exit code, and that shape is the substance
    /// (#178). `git diff --quiet` answers in a status, and the #176 probe
    /// cannot audit a status -- it proves what a candidate writes to stdout,
    /// and an exit code is not stdout. A wrapper returning 0 where git
    /// returns 1 therefore passed that probe while telling this function that
    /// differing content was identical.
    ///
    /// That matters more here than at most call sites: this answer is the
    /// sole automatic evidence for classifying a promoted entry
    /// `SupersededUpstream`, and an unattended post-merge cleanup discards
    /// local work on the strength of it. So it is read the way `is_dirty` is
    /// read -- through the validated NUL grammar, and only once the machine's
    /// git has been believed.
    pub fn paths_equal(&self, left: &str, right: &str, paths: &[String]) -> Result<bool, GitError> {
        if paths.is_empty() {
            return Ok(true);
        }
        require_trustworthy_porcelain()?;
        // The sole automatic evidence for discarding a superseded promotion:
        // never answered on a cached probe verdict.
        ensure_fresh_git_verdict()?;
        const DIFF_ARGS: &str = "diff --literal-pathspecs --name-only --no-renames";
        const DIFF_COMMAND: &[&str] = &[
            "--literal-pathspecs",
            "diff",
            "--name-only",
            "--no-renames",
            "--no-ext-diff",
            "--no-textconv",
            "--ignore-submodules=none",
            "-z",
        ];
        let started = Instant::now();
        let deadline = effective_git_deadline(DIFF_ARGS, git_timeout(), started)?;
        let _deadline = limit_git_until(deadline);

        let mut total_input_bytes = 0_usize;
        for path in paths {
            remaining_git_budget(DIFF_ARGS, deadline)?;
            let Some(path_bytes) = path.len().checked_add(1) else {
                return Err(GitError::Git {
                    args: DIFF_ARGS.into(),
                    stderr: "pathspec byte count overflowed".into(),
                });
            };
            let Some(next_total) = total_input_bytes.checked_add(path_bytes) else {
                return Err(GitError::Git {
                    args: DIFF_ARGS.into(),
                    stderr: "pathspec byte count overflowed".into(),
                });
            };
            if paths.len() > MAX_GIT_BATCH_QUERY_COUNT || next_total > MAX_GIT_BATCH_INPUT_BYTES {
                return Err(GitError::Git {
                    args: DIFF_ARGS.into(),
                    stderr: format!(
                        "pathspec input exceeded {MAX_GIT_BATCH_QUERY_COUNT} paths or {MAX_GIT_BATCH_INPUT_BYTES} bytes"
                    ),
                });
            }
            total_input_bytes = next_total;
        }

        let mut start = 0;
        while start < paths.len() {
            remaining_git_budget(DIFF_ARGS, deadline)?;
            let mut end = start;
            let mut batch_bytes = 0_usize;
            while end < paths.len() && end - start < MAX_LITERAL_PATHSPEC_BATCH_COUNT {
                let path_bytes = paths[end].len().saturating_add(1);
                if path_bytes > MAX_LITERAL_PATHSPEC_BATCH_BYTES {
                    return Err(GitError::Git {
                        args: DIFF_ARGS.into(),
                        stderr: format!(
                            "one pathspec exceeded {MAX_LITERAL_PATHSPEC_BATCH_BYTES} bytes"
                        ),
                    });
                }
                if batch_bytes.saturating_add(path_bytes) > MAX_LITERAL_PATHSPEC_BATCH_BYTES {
                    break;
                }
                batch_bytes += path_bytes;
                end += 1;
            }
            if end == start {
                return Err(GitError::Git {
                    args: DIFF_ARGS.into(),
                    stderr: "could not make progress while batching pathspecs".into(),
                });
            }

            let mut args = vec![
                "--literal-pathspecs",
                "diff",
                "--name-only",
                "--no-renames",
                "--no-ext-diff",
                "--no-textconv",
                "--ignore-submodules=none",
                "-z",
                left,
                right,
                "--",
            ];
            args.extend(paths[start..end].iter().map(String::as_str));
            let out = run_git_bytes(&self.root, &args)?;
            if !parse_nul_paths_strict(&out, DIFF_COMMAND)?.is_empty() {
                return Ok(false);
            }
            start = end;
        }
        Ok(true)
    }
}
