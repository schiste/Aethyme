//! Why a configured worktree base cannot be used.

use super::*;

/// Why `base` cannot hold worktrees right now, if it cannot.
///
/// Only presence is judged here; free space and repository containment are
/// the caller's, because they depend on the repository being placed.
pub fn base_unavailable_reason(base: &Path) -> Option<String> {
    base_unavailable_reason_with_volumes(base, Path::new("/Volumes"))
}

pub(crate) fn base_unavailable_reason_with_volumes(base: &Path, volumes: &Path) -> Option<String> {
    if !base.is_absolute() {
        return Some(format!("{} is not an absolute path", base.display()));
    }
    // A path on a removable volume must be on that volume. When the drive is
    // unplugged, `/Volumes/<name>` is either absent or a plain directory on the
    // boot disk, and writing there would scatter worktrees onto the wrong disk.
    if let Ok(rest) = base.strip_prefix(volumes)
        && let Some(name) = rest.components().next()
    {
        let mount = volumes.join(name);
        if !mount.is_dir() {
            return Some(format!("volume {} is not mounted", mount.display()));
        }
        if same_device(&mount, volumes) {
            return Some(format!(
                "{} is not a mounted volume (it is a directory on the startup disk)",
                mount.display()
            ));
        }
    }
    if !base.is_dir() {
        return Some(format!(
            "{} does not exist; the broker never creates a configured worktree root",
            base.display()
        ));
    }
    None
}

fn same_device(left: &Path, right: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    match (std::fs::metadata(left), std::fs::metadata(right)) {
        (Ok(left), Ok(right)) => left.dev() == right.dev(),
        _ => false,
    }
}

/// When `path` lies under the repository's configured worktree root and that
/// root is not available, the reason. A missing worktree there is unreachable,
/// not deleted: callers must keep its records and propose nothing.
pub fn unavailable_configured_location(main_root: &Path, path: &Path) -> Option<String> {
    let root = WorktreeLocationConfig::load(main_root).ok()??.root?;
    // Session rows record canonical paths (`/private/var/...` on macOS) while
    // the configured root is stored as written, and an unplugged root cannot
    // be canonicalized itself -- so both are compared through the nearest
    // ancestor that still exists.
    if !path.starts_with(&root) && !canonical_prefix(path).starts_with(canonical_prefix(&root)) {
        return None;
    }
    base_unavailable_reason(&root).map(|reason| {
        format!("worktree is on the configured worktree root, which is unavailable: {reason}")
    })
}
