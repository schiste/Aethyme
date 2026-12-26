//! The checkout a prebuild runs in.

use super::PREBUILD_DIRECTORY;
use crate::environments::cache::repository_dir;
use crate::environments::git_trimmed as git;
use std::path::{Path, PathBuf};

pub(super) fn home(root: &Path, repository: &str, name: &str) -> PathBuf {
    root.join(PREBUILD_DIRECTORY)
        .join(repository_dir(repository))
        .join(name)
}

/// The prebuild's own checkout of `commit`: a clone sharing `main_root`'s
/// objects, so nothing is fetched and no worktree is registered in the
/// repository. Ignored files survive between commits (dependency caches);
/// they never count toward a template digest.
pub fn checkout_at(
    root: &Path,
    repository: &str,
    name: &str,
    main_root: &Path,
    commit: &str,
) -> Result<PathBuf, String> {
    let checkout = home(root, repository, name).join("checkout");
    if !checkout.join(".git").exists() {
        if checkout.exists() {
            std::fs::remove_dir_all(&checkout).map_err(|e| e.to_string())?;
        }
        let parent = checkout.parent().expect("checkout has a parent");
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        git(
            parent,
            &[
                "clone",
                "--quiet",
                "--shared",
                "--no-checkout",
                &main_root.to_string_lossy(),
                &checkout.to_string_lossy(),
            ],
        )?;
    }
    git(
        &checkout,
        &["checkout", "--quiet", "--detach", "--force", commit],
    )?;
    git(&checkout, &["clean", "-fdq"])?;
    Ok(checkout)
}
