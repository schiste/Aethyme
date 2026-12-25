//! Restoring a full checkout after the failure.

use super::*;

impl GitRepo {
    pub(in super::super) fn restore_full_checkout_after_sparse_failure(
        &self,
        dest: &Path,
        branch: &str,
        base: &str,
    ) -> Result<GitRepo, GitError> {
        // The fresh path is not yet handed to a caller, but hooks or another
        // process can still write there. Prove its identity and contents before
        // disabling sparsity, and retain it if the proof or recovery fails.
        // Never use reset --hard or force removal on this recovery path.
        let worktree = self
            .verify_sparse_recovery_worktree_state(dest, branch, base)
            .map_err(|error| {
                Self::sparse_recovery_retained_error(
                    dest,
                    branch,
                    base,
                    format!("refusing recovery because checkout identity or cleanliness is unproven: {error}"),
                )
            })?;
        let stage_entries = run_git_bytes(worktree.root(), &["ls-files", "--stage", "-z"])
            .map_err(|error| {
                Self::sparse_recovery_retained_error(
                    dest,
                    branch,
                    base,
                    format!("could not inspect the recovery index: {error}"),
                )
            })?;
        if stage_entries.is_empty() {
            // This is the broker-created --no-checkout state. Fill the index
            // without touching files, then copy only paths that are still
            // absent. Any content that arrived since the empty-index proof is
            // left in place and causes verification to retain the worktree.
            let expected_base = self.resolve_commit_checked(base).map_err(|error| {
                Self::sparse_recovery_retained_error(
                    dest,
                    branch,
                    base,
                    format!("could not resolve the expected recovery base: {error}"),
                )
            })?;
            run_git(worktree.root(), &["read-tree", &expected_base]).map_err(|error| {
                Self::sparse_recovery_retained_error(
                    dest,
                    branch,
                    base,
                    format!("could not populate the recovery index: {error}"),
                )
            })?;
            self.verify_fresh_sparse_recovery_identity(dest, branch, base)
                .and_then(|worktree| {
                    self.verify_sparse_recovery_index_matches_base(&worktree, &expected_base)
                })
                .map_err(|error| {
                    Self::sparse_recovery_retained_error(
                        dest,
                        branch,
                        base,
                        format!("recovery identity changed while preparing the index: {error}"),
                    )
                })?;
            let paths = run_git_bytes(worktree.root(), &["ls-files", "-z"]).map_err(|error| {
                Self::sparse_recovery_retained_error(
                    dest,
                    branch,
                    base,
                    format!("could not list full-checkout paths: {error}"),
                )
            })?;
            let paths = nul_terminated_paths(&paths, "ls-files").map_err(|error| {
                Self::sparse_recovery_retained_error(
                    dest,
                    branch,
                    base,
                    format!("could not parse full-checkout paths: {error}"),
                )
            })?;
            let missing = missing_worktree_path_list(worktree.root(), &paths).map_err(|error| {
                Self::sparse_recovery_retained_error(
                    dest,
                    branch,
                    base,
                    format!("could not prove which full-checkout paths are absent: {error}"),
                )
            })?;
            if !missing.is_empty() {
                run_git_bytes_with_stdin(
                    worktree.root(),
                    &["checkout-index", "-z", "--stdin"],
                    &missing,
                )
                .map_err(|error| {
                    Self::sparse_recovery_retained_error(
                        dest,
                        branch,
                        base,
                        format!("could not safely materialize the full checkout: {error}"),
                    )
                })?;
            }
        } else {
            let tagged_entries = run_git_bytes(worktree.root(), &["ls-files", "-t", "-z"])
                .map_err(|error| {
                    Self::sparse_recovery_retained_error(
                        dest,
                        branch,
                        base,
                        format!("could not inspect sparse index entries: {error}"),
                    )
                })?;
            let skipped_paths = tagged_index_paths(&tagged_entries, b'S').map_err(|error| {
                Self::sparse_recovery_retained_error(
                    dest,
                    branch,
                    base,
                    format!("could not parse sparse index entries: {error}"),
                )
            })?;
            let missing_skipped = missing_worktree_path_list(worktree.root(), &skipped_paths)
                .map_err(|error| {
                    Self::sparse_recovery_retained_error(
                        dest,
                        branch,
                        base,
                        format!("could not prove which sparse paths are absent: {error}"),
                    )
                })?;
            if !skipped_paths.is_empty() {
                run_git_bytes_with_stdin(
                    worktree.root(),
                    &["update-index", "--no-skip-worktree", "-z", "--stdin"],
                    &nul_path_list(&skipped_paths),
                )
                .map_err(|error| {
                    Self::sparse_recovery_retained_error(
                        dest,
                        branch,
                        base,
                        format!("could not clear sparse index entries: {error}"),
                    )
                })?;
            }
            if !missing_skipped.is_empty() {
                run_git_bytes_with_stdin(
                    worktree.root(),
                    &["checkout-index", "-z", "--stdin"],
                    &missing_skipped,
                )
                .map_err(|error| {
                    Self::sparse_recovery_retained_error(
                        dest,
                        branch,
                        base,
                        format!("could not safely materialize omitted paths: {error}"),
                    )
                })?;
            }
        }
        self.disable_sparse_checkout_config_after_materialization(&worktree)
            .map_err(|error| {
                Self::sparse_recovery_retained_error(
                    dest,
                    branch,
                    base,
                    format!("could not disable sparse-checkout configuration: {error}"),
                )
            })?;
        self.verify_full_sparse_recovery_worktree(dest, branch, base)
            .map_err(|error| {
                Self::sparse_recovery_retained_error(
                    dest,
                    branch,
                    base,
                    format!("full-checkout verification failed: {error}"),
                )
            })
    }
}
