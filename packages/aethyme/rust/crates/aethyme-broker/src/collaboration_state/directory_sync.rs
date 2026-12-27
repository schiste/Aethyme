//! Syncing a directory entry to disk.

use super::*;

/// Make a directory's entries durable. On macOS `sync_all` issues
/// `F_FULLFSYNC`, which also flushes the device cache.
pub(crate) fn sync_directory(path: &Path) -> Result<(), CollaborationStateError> {
    std::fs::File::open(path)
        .and_then(|directory| directory.sync_all())
        .map_err(|source| io(path, source))
}
