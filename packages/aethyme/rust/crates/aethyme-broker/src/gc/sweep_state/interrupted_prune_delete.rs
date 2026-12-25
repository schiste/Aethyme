//! Dropping records of paths that are gone.

use super::*;

/// Drop paths that are conclusively absent or no longer directories. Keep
/// symlinks for the per-worktree authority check, and preserve metadata errors
/// as blockers rather than mistaking them for completed removals.
pub(in super::super) fn prune_absent_interrupted_paths(paths: &mut Vec<String>) -> Vec<String> {
    let mut unavailable = Vec::new();
    paths.retain(|path| match std::fs::symlink_metadata(path) {
        Ok(metadata) if metadata.file_type().is_symlink() => true,
        Ok(metadata) if metadata.is_dir() => true,
        Ok(_) => false,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => false,
        Err(_) => {
            unavailable.push(path.clone());
            true
        }
    });
    unavailable
}
