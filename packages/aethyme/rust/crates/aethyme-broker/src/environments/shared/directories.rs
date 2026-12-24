//! Where a shared environment keeps its files.

use super::SHARED_DIRECTORY;
use std::io::Read;
use std::path::{Path, PathBuf};

/// Stable per (repository, name): the shared environment's identity and its
/// worktree fingerprint survive redeploys to new exports.
pub(super) fn home(root: &Path, repository: &str, name: &str) -> PathBuf {
    let short: String = repository
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '-')
        .take(48)
        .collect();
    root.join(SHARED_DIRECTORY).join(short).join(name)
}
