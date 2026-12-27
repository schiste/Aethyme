//! Reading objects back.

use super::*;

/// Store `bytes` and return their name.
pub(crate) fn put_object(
    store: &CollaborationStore,
    bytes: &[u8],
) -> Result<ObjectDigest, ArchiveError> {
    let _response = crate::collaboration_sensitive::response_use(store)?;
    let mut temporary = new_temporary(store)?;
    let path = temporary.path().to_path_buf();
    temporary
        .write_all(bytes)
        .and_then(|()| temporary.as_file().sync_all())
        .map_err(|source| io(&path, source))?;
    publish(store, temporary, ObjectDigest::of(bytes))
}

/// Read an object, refusing one that does not hash to its name.
pub fn read_object(
    store: &CollaborationStore,
    digest: &ObjectDigest,
) -> Result<Vec<u8>, ArchiveError> {
    let _response = crate::collaboration_sensitive::response_use(store)?;
    read_object_unlocked(store, digest, None)
}

/// Read an object through the response barrier with a caller-specific budget.
pub(crate) fn read_object_bounded(
    store: &CollaborationStore,
    digest: &ObjectDigest,
    max_bytes: usize,
) -> Result<Vec<u8>, ArchiveError> {
    let _response = crate::collaboration_sensitive::response_use(store)?;
    read_object_unlocked(store, digest, Some(max_bytes))
}

pub fn has_object(store: &CollaborationStore, digest: &ObjectDigest) -> Result<bool, ArchiveError> {
    let _response = crate::collaboration_sensitive::response_use(store)?;
    match std::fs::symlink_metadata(object_path(store, digest)) {
        Ok(metadata) => Ok(metadata.file_type().is_file()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(io(&object_path(store, digest), error)),
    }
}
