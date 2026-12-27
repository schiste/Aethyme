//! Removing a recorded temporary.

use super::*;

/// Remove a recorded temporary that will not be resumed. Only a regular
/// file is removed; anything else is left to the stale-temporary sweep.
pub(super) fn remove_recorded_temporary(path: &Path) {
    if std::fs::symlink_metadata(path).is_ok_and(|metadata| metadata.is_file()) {
        let _ = std::fs::remove_file(path);
    }
}
