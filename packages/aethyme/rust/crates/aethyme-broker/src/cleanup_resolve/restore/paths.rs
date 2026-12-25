//! Where a restore stages and marks itself.

use super::*;

/// What one restore put back.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct ArchiveRestore {
    pub head: String,
    pub bundle_used: bool,
    /// The session branch was missing and was recreated from the archive.
    pub branch_recreated: bool,
    pub staged_patch_bytes: u64,
    pub unstaged_patch_bytes: u64,
    pub untracked_files: usize,
    pub ignored_files: usize,
    /// The branch was not at the archived HEAD: the checkout is detached at
    /// the archived HEAD and this is the branch's tip.
    pub detached_branch_tip: Option<String>,
}

/// The sibling of `target` a restore builds the checkout at.
pub(crate) fn restore_staging_path(target: &Path) -> PathBuf {
    sibling(target, "aethyme-restoring")
}

/// The marker beside `target` saying a restore there has not completed.
pub(crate) fn restore_incomplete_marker(target: &Path) -> PathBuf {
    sibling(target, "aethyme-restore-incomplete")
}

/// Whether a restore at `target` started and neither completed nor cleaned
/// up after itself: nothing at `target` may be adopted then.
pub(crate) fn restore_incomplete(target: &Path) -> bool {
    std::fs::symlink_metadata(restore_incomplete_marker(target)).is_ok()
}

fn sibling(target: &Path, suffix: &str) -> PathBuf {
    let name = target
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    target.with_file_name(format!(".{name}.{suffix}"))
}
