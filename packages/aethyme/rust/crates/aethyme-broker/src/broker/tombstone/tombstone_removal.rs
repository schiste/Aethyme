//! Removing a tombstone.

use super::*;

/// Remove what [`is_tombstone_leftover`] found (never anything else).
/// Returns whether the path is free.
pub(crate) fn remove_tombstone_leftover(path: &Path) -> bool {
    if !is_tombstone_leftover(path) {
        return false;
    }
    let file = path.join(TOMBSTONE_FILE);
    (std::fs::symlink_metadata(&file).is_err() || std::fs::remove_file(&file).is_ok())
        && std::fs::remove_dir(path).is_ok()
}

/// Remove the tombstone at `path` (never anything that is not one).
/// Returns whether one was removed.
pub(crate) fn remove_checkout_tombstone(path: &Path) -> bool {
    matches!(
        read_checkout_tombstone(path),
        Ok(Some(note)) if remove_checkout_tombstone_holding(path, &note)
    )
}

/// Remove the tombstone at `path` if its note is still `note`; a directory
/// that cannot be removed gets its note back.
pub(crate) fn remove_checkout_tombstone_holding(path: &Path, note: &str) -> bool {
    if !matches!(read_checkout_tombstone(path), Ok(Some(current)) if current == note) {
        return false;
    }
    let file = path.join(TOMBSTONE_FILE);
    if std::fs::remove_file(&file).is_err() {
        return false;
    }
    let removed = std::fs::remove_dir(path).is_ok();
    if !removed {
        crate::warn_unrecorded("put a tombstone's note back", std::fs::write(&file, note));
    }
    removed
}
