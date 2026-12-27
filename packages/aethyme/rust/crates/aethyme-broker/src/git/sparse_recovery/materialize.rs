//! Writing the files of a fresh sparse worktree.

use super::*;

impl GitRepo {
    /// Populate the sparse index from the exact branch head without asking
    /// Git to update the worktree. Sparse paths are selected with Git's own
    /// matcher, then `checkout-index` copies only missing included paths with
    /// no force option so a racing file cannot be overwritten.
    pub(in super::super) fn materialize_fresh_sparse_worktree(
        &self,
        dest: &Path,
        branch: &str,
        base: &str,
    ) -> Result<GitRepo, GitError> {
        let worktree = self.verify_fresh_sparse_worktree_with_empty_index(dest, branch, base)?;
        let expected_base = self.resolve_commit_checked(base)?;
        let tracked_paths = run_git_bytes(
            worktree.root(),
            &["ls-tree", "-r", "--name-only", "-z", &expected_base],
        )?;
        let tracked_paths = nul_terminated_paths(&tracked_paths, "ls-tree HEAD")?;
        let included_paths = run_git_bytes_with_stdin(
            worktree.root(),
            &["sparse-checkout", "check-rules", "-z"],
            &nul_path_list(&tracked_paths),
        )?;
        let included_paths = nul_terminated_paths(&included_paths, "sparse-checkout check-rules")?;
        let tracked = tracked_paths.iter().copied().collect::<BTreeSet<_>>();
        let included = included_paths.iter().copied().collect::<BTreeSet<_>>();
        if included.iter().any(|path| !tracked.contains(path)) {
            return Err(GitError::UntrustedOutput {
                detail: "sparse-checkout matcher returned a path outside the target tree".into(),
            });
        }
        let mut excluded_bytes = Vec::new();
        for path in &tracked_paths {
            if !included.contains(path) {
                excluded_bytes.extend_from_slice(path);
                excluded_bytes.push(0);
            }
        }

        // A plain read-tree only changes the index. In particular, it does
        // not perform the ignored-file overwrites that read-tree -u permits.
        self.verify_fresh_sparse_worktree_with_empty_index(dest, branch, base)?;
        run_git(worktree.root(), &["read-tree", &expected_base])?;
        if !excluded_bytes.is_empty() {
            run_git_bytes_with_stdin(
                worktree.root(),
                &["update-index", "--skip-worktree", "-z", "--stdin"],
                &excluded_bytes,
            )?;
        }
        self.verify_fresh_sparse_recovery_identity(dest, branch, base)?;
        self.verify_sparse_recovery_index_matches_base(&worktree, &expected_base)?;
        let missing_included = missing_worktree_path_list(worktree.root(), &included_paths)?;
        if !missing_included.is_empty() {
            run_git_bytes_with_stdin(
                worktree.root(),
                &["checkout-index", "-z", "--stdin"],
                &missing_included,
            )?;
        }
        self.verify_fresh_sparse_recovery_worktree(dest, branch, base)
    }

    pub(super) fn disable_sparse_checkout_config_after_materialization(
        &self,
        worktree: &GitRepo,
    ) -> Result<(), GitError> {
        let sparse_checkout = git_config_bool_or_unset(worktree.root(), "core.sparseCheckout")?;
        if sparse_checkout != Some(true) {
            return Ok(());
        }
        if git_config_bool_or_unset(worktree.root(), "extensions.worktreeConfig")? != Some(true) {
            return Err(GitError::UntrustedOutput {
                detail: "refusing to change shared sparse-checkout config without worktree-specific config".into(),
            });
        }
        run_git(
            worktree.root(),
            &["config", "--worktree", "core.sparseCheckout", "false"],
        )?;
        Ok(())
    }
}
