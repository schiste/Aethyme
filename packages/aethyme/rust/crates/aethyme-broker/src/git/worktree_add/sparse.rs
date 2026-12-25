//! Adding a sparse worktree.

use super::*;

impl GitRepo {
    /// Create a linked worktree, optionally materializing only the requested
    /// cone-mode directories. Sparse setup is intentionally scoped to a fresh
    /// worktree: callers must not use this for reuse or adoption.
    pub(crate) fn worktree_add_with_sparse_paths(
        &self,
        dest: &Path,
        branch: &str,
        base: &str,
        sparse_paths: &[String],
    ) -> Result<(GitRepo, Option<String>), GitError> {
        self.worktree_add_with_sparse_paths_using(
            dest,
            branch,
            base,
            sparse_paths,
            |worktree, paths| {
                let mut args = vec![
                    "sparse-checkout".to_string(),
                    "set".to_string(),
                    "--cone".to_string(),
                    "--no-sparse-index".to_string(),
                    "--".to_string(),
                ];
                args.extend(paths.iter().cloned());
                let args = args.iter().map(String::as_str).collect::<Vec<_>>();
                run_git(worktree, &args).map(|_| ())
            },
        )
    }

    pub(in super::super) fn worktree_add_with_sparse_paths_using(
        &self,
        dest: &Path,
        branch: &str,
        base: &str,
        sparse_paths: &[String],
        apply_sparse: impl FnOnce(&Path, &[String]) -> Result<(), GitError>,
    ) -> Result<(GitRepo, Option<String>), GitError> {
        if sparse_paths.is_empty() {
            return self
                .worktree_add_full(dest, Some(branch), base)
                .map(|repo| (repo, None));
        }
        if let Some(parent) = dest.parent() {
            std::fs::create_dir_all(parent).map_err(|source| GitError::Spawn {
                args: format!("create_dir_all {}", parent.display()),
                source,
            })?;
        }
        run_git(
            &self.root,
            &[
                "worktree",
                "add",
                "--no-checkout",
                "-b",
                branch,
                dest.to_str().unwrap_or_default(),
                base,
            ],
        )?;

        // `--no-checkout` must leave an empty index and no user content before
        // the sparse command is allowed to change its rules. In particular,
        // Git may remove ignored files when the cone narrows.
        self.verify_fresh_sparse_worktree_with_empty_index(dest, branch, base)
            .map_err(|error| {
                Self::sparse_recovery_retained_error(
                    dest,
                    branch,
                    base,
                    format!(
                        "refusing sparse setup because the fresh worktree is not pristine: {error}"
                    ),
                )
            })?;

        let sparse_result = apply_sparse(dest, sparse_paths)
            .and_then(|()| self.materialize_fresh_sparse_worktree(dest, branch, base));
        match sparse_result {
            Ok(worktree) => Ok((worktree, None)),
            Err(sparse_error) => {
                let reason = sparse_error.to_string();
                match self.restore_full_checkout_after_sparse_failure(dest, branch, base) {
                    Ok(repo) => Ok((repo, Some(reason))),
                    Err(recovery_error) => Err(GitError::Git {
                        args: "sparse-checkout recovery".into(),
                        stderr: format!(
                            "sparse setup failed: {sparse_error}; full-checkout recovery failed: {recovery_error}"
                        ),
                    }),
                }
            }
        }
    }
}
