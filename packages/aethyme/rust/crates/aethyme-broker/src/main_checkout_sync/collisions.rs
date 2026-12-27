//! Ignored files and filters that would collide with a move.

use super::*;

/// Paths the update adds where something already exists on disk, or whose
/// parent directory exists as a file that the update does not remove. This
/// catches ignored files, which `ls-files --others --exclude-standard` does
/// not list. `lstat` answers case-insensitively where the filesystem is.
pub(super) fn ignored_collisions(main_root: &Path, changes: &[(u8, String)]) -> Vec<String> {
    let removed = changes
        .iter()
        .filter(|(status, _)| matches!(status, b'D' | b'T'))
        .map(|(_, path)| path.as_str())
        .collect::<std::collections::BTreeSet<_>>();
    let mut collisions = Vec::new();
    for (status, path) in changes {
        if *status != b'A' {
            continue;
        }
        if main_root.join(path).symlink_metadata().is_ok() {
            collisions.push(path.clone());
        }
        for parent in ancestors(path) {
            if !removed.contains(parent)
                && main_root
                    .join(parent)
                    .symlink_metadata()
                    .is_ok_and(|metadata| !metadata.is_dir())
            {
                collisions.push(parent.to_string());
            }
        }
    }
    collisions
}

/// Whether a clean/smudge filter driver is configured and applies to one of
/// `paths` (or the update changes a `.gitattributes` file).
pub(super) fn filters_apply(checkout: &GitRepo, paths: &[String]) -> Result<bool, crate::GitError> {
    if !checkout.filter_drivers_configured()? {
        return Ok(false);
    }
    if paths
        .iter()
        .any(|path| path == ".gitattributes" || path.ends_with("/.gitattributes"))
    {
        return Ok(true);
    }
    Ok(!checkout.paths_with_filter_attribute(paths)?.is_empty())
}
