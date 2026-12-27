//! Diffs without context lines.

use super::*;

impl GitRepo {
    /// The committed change `from..to` as a zero-context unified diff, with
    /// rename detection off so a moved file reads as a removal plus an
    /// addition. Colour and external diff drivers are disabled explicitly: a
    /// decorated diff cannot be parsed into line ranges.
    pub fn unified_diff_zero(&self, from: &str, to: &str) -> Result<String, GitError> {
        run_git(
            &self.root,
            &[
                "diff",
                "--no-color",
                "--no-ext-diff",
                "--no-renames",
                "-U0",
                from,
                to,
                "--",
            ],
        )
    }
}

/// Hunk-level views of one path, for telling two sessions' edits apart.
impl GitRepo {
    /// Whether `path` exists in the working tree as an untracked,
    /// non-ignored file: a new file no diff against a commit reports.
    /// The patch of `paths` from `from` to `to`, or to the working tree when
    /// `to` is `None`, with paths taken literally and taking no index lock in a
    /// worktree another session is using.
    pub(crate) fn overlap_diff(
        &self,
        from: &str,
        to: Option<&str>,
        paths: &[String],
    ) -> Result<String, GitError> {
        let mut args = vec![
            "--no-optional-locks",
            "--literal-pathspecs",
            "diff",
            "--no-color",
            "--no-ext-diff",
            "--unified=2",
            from,
        ];
        args.extend(to);
        args.push("--");
        args.extend(paths.iter().map(String::as_str));
        run_git(&self.root, &args)
    }

    /// Zero-context patch of `path` from `base` to `head`. Callers parse only
    /// the `@@` headers, so the old-side line ranges are the whole answer.
    pub(crate) fn zero_context_diff(
        &self,
        base: &str,
        head: &str,
        path: &str,
    ) -> Result<String, GitError> {
        run_git(
            &self.root,
            &[
                "diff",
                "--no-color",
                "--no-ext-diff",
                "--unified=0",
                base,
                head,
                "--",
                path,
            ],
        )
    }

    /// Zero-context patch of `path` from `base` to the working tree, so
    /// uncommitted edits count. Read by the agent hook to describe where
    /// another session is changing a file; only the `@@` headers are used.
    pub(crate) fn working_zero_context_diff(
        &self,
        base: &str,
        path: &str,
    ) -> Result<String, GitError> {
        run_git(
            &self.root,
            &[
                "diff",
                "--no-color",
                "--no-ext-diff",
                "--unified=0",
                base,
                "--",
                path,
            ],
        )
    }
}
