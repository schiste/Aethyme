//! Checking objects and holders.

use super::*;

/// Whether the file at `path` is a regular file (never followed through a
/// symlink) whose bytes hash to `digest`. Streams the file; nothing is read
/// whole.
pub(super) fn intact_at(path: &Path, digest: &ObjectDigest) -> bool {
    std::fs::symlink_metadata(path).is_ok_and(|metadata| metadata.is_file())
        && hash_file(path).is_ok_and(|found| found == *digest)
}

pub(super) fn intact(store: &CollaborationStore, digest: &ObjectDigest) -> bool {
    intact_at(&object_path(store, digest), digest)
}

pub(super) fn check_holder(holder: &str) -> Result<(), GcError> {
    if holder.is_empty() || holder.len() > 200 {
        return Err(GcError::InvalidHolder);
    }
    Ok(())
}

pub(super) fn snapshot_is_retained(store: &CollaborationStore, id: &str) -> Result<bool, GcError> {
    Ok(store
        .read_connection()
        .query_row(
            "SELECT 1 FROM retained_snapshots WHERE snapshot_id = ?1
               AND snapshot_id NOT IN (SELECT snapshot_id FROM reclaimed_snapshots)",
            [id],
            |_| Ok(()),
        )
        .optional()?
        .is_some())
}
