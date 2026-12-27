//! Sizes and path comparison for report rows.

use super::*;

/// Bytes under a directory, following no symlink out of it.
pub(super) fn tree_usage(root: &Path) -> crate::disk_headroom::DirectoryUsage {
    crate::disk_headroom::directory_usage_best_effort(root)
}

fn path_key(path: &Path) -> PathBuf {
    path.canonicalize().unwrap_or_else(|_| path.to_path_buf())
}

pub(super) fn same_path(left: &Path, right: &Path) -> bool {
    path_key(left) == path_key(right)
}
