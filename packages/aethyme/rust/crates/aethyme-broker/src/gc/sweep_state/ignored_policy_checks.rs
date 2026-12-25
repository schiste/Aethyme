//! Whether an ignored directory may be swept.

use super::*;

pub(in super::super) fn ignored_directory_sweep_policy_allows_checkout(
    policy: &crate::AutoCleanupPolicy,
    worktree: &Path,
) -> bool {
    policy.ignored_directory_sweep && !policy.strict && !policy.is_pinned(worktree)
}

pub(in super::super) fn ignored_listing_has_directory_root(
    entries: &[crate::git::GitIgnoredPathEntry],
    relative: &str,
) -> bool {
    entries.iter().any(|entry| {
        entry.relative == relative
            && entry.directory_marker
            && entry.kind == crate::git::GitIgnoredPathKind::DirectoryRoot
    })
}

pub(in super::super) fn has_parent_dir_component(path: &Path) -> bool {
    path.components()
        .any(|component| matches!(component, Component::ParentDir))
}
