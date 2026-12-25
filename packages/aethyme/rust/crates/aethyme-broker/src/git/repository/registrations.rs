//! The worktrees a repository has registered.

use super::*;

impl GitRepo {
    /// The common directory a linked worktree's registration names, when the
    /// registration is complete: `<path>/.git` points at a Git directory that
    /// has a `HEAD`, points back at this `.git` file and names a common
    /// directory that exists. `None` leaves the question to Git; that covers
    /// main checkouts, paths inside a checkout, a `GIT_DIR`-style environment
    /// and every registration that is damaged or half removed.
    pub(crate) fn registered_worktree_common_dir(path: &Path) -> Option<PathBuf> {
        Self::registered_worktree_dirs(path).map(|(_, common)| common)
    }

    /// As [`Self::registered_worktree_common_dir`], with the worktree's own
    /// Git directory first.
    pub(crate) fn registered_worktree_dirs(path: &Path) -> Option<(PathBuf, PathBuf)> {
        const POINTER_LIMIT: u64 = 4096;
        fn pointer(file: &Path) -> Option<String> {
            let metadata = std::fs::symlink_metadata(file).ok()?;
            if !metadata.is_file() || metadata.len() > POINTER_LIMIT {
                return None;
            }
            let text = std::fs::read_to_string(file).ok()?;
            let text = text.trim();
            (!text.is_empty()).then(|| text.to_string())
        }
        if !repository_identity_cache::environment_allows_memory() {
            return None;
        }
        let git_file = path.join(".git");
        let git_dir = pointer(&git_file)?;
        let git_dir = path.join(git_dir.strip_prefix("gitdir:")?.trim());
        if !git_dir.join("HEAD").is_file() {
            return None;
        }
        let back = git_dir.join(pointer(&git_dir.join("gitdir"))?);
        if back.canonicalize().ok()? != git_file.canonicalize().ok()? {
            return None;
        }
        let common = git_dir
            .join(pointer(&git_dir.join("commondir"))?)
            .canonicalize()
            .ok()?;
        (common.join("HEAD").is_file() && common.join("objects").is_dir())
            .then_some((git_dir, common))
    }
}
