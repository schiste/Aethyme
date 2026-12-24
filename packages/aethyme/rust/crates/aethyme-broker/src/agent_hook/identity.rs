//! A session start runs the sweep and worker admission, so unlike the other
//! hooks it asks Git about the checkouts they look at. Its own checkout and
//! the main checkout are neither removed nor closed by it: their identity is
//! read from their files once, before the broker opens, and remembered. The
//! memory checks the `.git` entry again at every use.
use crate::{CHECKOUT_IDENTITY_FROM_FILES, GitRepo};
use std::sync::atomic::Ordering;

/// `repo` is the hook's `--repo`. A checkout whose files do not prove its
/// identity is asked of Git here instead of later.
pub(super) fn remember(repo: Option<&str>) {
    let Some(cwd) = repo
        .map(std::path::PathBuf::from)
        .or_else(|| std::env::current_dir().ok())
    else {
        return;
    };
    CHECKOUT_IDENTITY_FROM_FILES.store(true, Ordering::Relaxed);
    if let Ok(common) = GitRepo::discover(&cwd).and_then(|repo| repo.git_common_dir())
        && let Some(main) = common.parent()
    {
        // Remembered for later callers; a failure is theirs to report.
        drop(GitRepo::discover(main).and_then(|repo| repo.git_common_dir()));
    }
    CHECKOUT_IDENTITY_FROM_FILES.store(false, Ordering::Relaxed);
}
