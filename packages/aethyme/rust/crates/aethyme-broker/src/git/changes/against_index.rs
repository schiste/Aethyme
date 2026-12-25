//! Where the index and the working files differ.

use super::*;

impl GitRepo {
    /// `(status, path)` for every path that differs between two commits,
    /// renames reported as a deletion and an addition (`A`, `D`, `M`, `T`).
    pub(crate) fn changed_between_with_status(
        &self,
        from: &str,
        to: &str,
    ) -> Result<Vec<(u8, String)>, GitError> {
        let args = [
            "diff",
            "--name-status",
            "-z",
            "--no-renames",
            from,
            to,
            "--",
        ];
        let output = run_git_bytes(&self.root, &args)?;
        let mut fields = output.split(|byte| *byte == 0).filter(|f| !f.is_empty());
        let mut entries = Vec::new();
        while let Some(status) = fields.next() {
            let path = fields.next().ok_or_else(|| GitError::UntrustedOutput {
                detail: "git diff --name-status -z ended without a path".into(),
            })?;
            let path = std::str::from_utf8(path).map_err(|_| GitError::UntrustedOutput {
                detail: "git diff --name-status -z returned a non-UTF-8 path".into(),
            })?;
            entries.push((status.first().copied().unwrap_or(b'?'), path.to_string()));
        }
        Ok(entries)
    }

    /// Paths whose index entry differs from `commit`.
    pub(crate) fn index_paths_differing_from(
        &self,
        commit: &str,
    ) -> Result<std::collections::BTreeSet<String>, GitError> {
        Ok(parse_nul_paths(&run_git(
            &self.root,
            &[
                "diff",
                "--cached",
                "--name-only",
                "-z",
                "--no-renames",
                "--ignore-submodules=none",
                commit,
                "--",
            ],
        )?)
        .into_iter()
        .collect())
    }

    /// Tracked paths whose working file differs from its index entry.
    pub(crate) fn worktree_paths_differing_from_index(
        &self,
    ) -> Result<std::collections::BTreeSet<String>, GitError> {
        Ok(parse_nul_paths(&run_git(
            &self.root,
            &[
                "diff",
                "--name-only",
                "-z",
                "--no-renames",
                "--ignore-submodules=none",
                "--",
            ],
        )?)
        .into_iter()
        .collect())
    }
}
