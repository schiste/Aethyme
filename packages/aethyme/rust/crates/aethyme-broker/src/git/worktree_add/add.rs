//! Adding a worktree.

use super::*;

impl GitRepo {
    /// Create a linked worktree at `dest` on new branch `branch` starting
    /// from `base`, returning a handle on it.
    pub fn worktree_add(&self, dest: &Path, branch: &str, base: &str) -> Result<GitRepo, GitError> {
        self.worktree_add_full(dest, Some(branch), base)
    }

    // Detached verification slots materialize the same full tree as a new
    // session. Keep both paths on the same command-local worker policy.
    pub(in super::super) fn worktree_add_full(
        &self,
        dest: &Path,
        branch: Option<&str>,
        base: &str,
    ) -> Result<GitRepo, GitError> {
        if let Some(parent) = dest.parent() {
            std::fs::create_dir_all(parent).map_err(|source| GitError::Spawn {
                args: format!("create_dir_all {}", parent.display()),
                source,
            })?;
        }
        let available_cpus = std::thread::available_parallelism().map_or(1, usize::from);
        let mut args = Vec::new();
        if let Some(default) = self.checkout_worker_default(available_cpus) {
            args.extend(["-c", default]);
        }
        args.extend(["worktree", "add"]);
        if let Some(branch) = branch {
            args.extend(["-b", branch]);
        } else {
            args.push("--detach");
        }
        args.extend([dest.to_str().unwrap_or_default(), base]);
        run_git(&self.root, &args)?;
        GitRepo::discover(dest)
    }

    /// Check that a path is a tracked directory in a specific commit. Only a
    /// tree object is accepted, so symlinks and submodules cannot be mistaken
    /// for directories when validating sparse configuration.
    pub(crate) fn commit_has_directory(
        &self,
        commit: &str,
        relative_path: &str,
    ) -> Result<bool, GitError> {
        let object = format!("{commit}:{relative_path}");
        match run_git(&self.root, &["cat-file", "-t", &object]) {
            Ok(object_type) => Ok(object_type == "tree"),
            // A missing path, symlink blob or gitlink is not a sparse root.
            // Treat Git's object lookup refusal as a safe full-checkout
            // fallback; process and timeout errors remain visible to callers.
            Err(GitError::Git { .. }) => Ok(false),
            Err(error) => Err(error),
        }
    }
}
