//! The Git directory worktrees share.

use super::*;

impl GitRepo {
    /// Absolute path of the repository's **common** git dir — the one
    /// directory every linked worktree shares. Installed git hooks live
    /// in `<common>/hooks`, which is what makes them worktree-wide.
    pub fn git_common_dir(&self) -> Result<PathBuf, GitError> {
        if let Some(common) = repository_identity_cache::common_dir_for(&self.root) {
            return Ok(common);
        }
        let common = match crate::git_checkout_identity::from_files(&self.root) {
            Some(found) => found.common_dir,
            None => {
                let common = run_git(&self.root, &["rev-parse", "--git-common-dir"])?;
                Self::absolute_common_dir(&self.root, &common)
            }
        };
        repository_identity_cache::remember_common_dir(&self.root, &common);
        Ok(common)
    }

    /// Resolve a checkout's common directory without a separate root lookup.
    /// The worktree bit is required: a bare repository also has a common
    /// directory, but cannot supply the checkout evidence ownership needs.
    ///
    /// A status of 373 sessions asked this 850 times on 2026-11-12, one Git
    /// process each, which was most of its time. Two answers need no Git: one
    /// already given in this process (by Git or by a registration) for a
    /// checkout whose `.git` entry is unchanged, and a linked worktree's own
    /// registration, which names the common directory in files. Anything else,
    /// and any registration that is not consistent in both directions, is
    /// still put to Git. An expired deadline reaches Git and fails there.
    pub(crate) fn worktree_common_dir(path: &Path) -> Result<PathBuf, GitError> {
        let deadline_open = active_git_deadline().is_none_or(|deadline| deadline > Instant::now());
        if deadline_open && let Some(common) = repository_identity_cache::common_dir_for(path) {
            crate::phase_telemetry::add("worktree_common_dir_remembered", Duration::ZERO);
            return Ok(common);
        }
        if deadline_open && let Some(common) = Self::registered_worktree_common_dir(path) {
            crate::phase_telemetry::add("worktree_common_dir_registered", Duration::ZERO);
            // One status read the same registration about 1,600 times; the
            // memory re-checks only the `.git` file and the common directory.
            repository_identity_cache::remember_common_dir(path, &common);
            return Ok(common);
        }
        let _span = crate::phase_telemetry::span("worktree_common_dir_probe");
        let args = ["rev-parse", "--is-inside-work-tree", "--git-common-dir"];
        let output = run_git(path, &args)?;
        let Some(("true", common)) = output.split_once('\n') else {
            return Err(GitError::Git {
                args: args.join(" "),
                stderr: "cannot establish a Git worktree and common directory".into(),
            });
        };
        if common.is_empty() {
            return Err(GitError::Git {
                args: args.join(" "),
                stderr: "Git returned an empty common directory".into(),
            });
        }
        let common = Self::absolute_common_dir(path, common);
        repository_identity_cache::remember_common_dir(path, &common);
        Ok(common)
    }

    fn absolute_common_dir(path: &Path, common: &str) -> PathBuf {
        let mut common_dir = PathBuf::from(common);
        if common_dir.is_relative() {
            common_dir = path.join(common_dir);
        }
        // Canonicalize to strip the `..` segments git emits from linked
        // worktrees.
        common_dir.canonicalize().unwrap_or(common_dir)
    }

    /// Root of the **main** checkout, even when `self` is a linked
    /// worktree. Broker state (`.aethyme/broker.db`) always lives here so
    /// all worktrees coordinate through one database.
    pub fn main_root(&self) -> Result<PathBuf, GitError> {
        // `<main>/.git` → `<main>`.
        let common_dir = self.git_common_dir()?;
        Ok(common_dir
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or(common_dir))
    }
}
