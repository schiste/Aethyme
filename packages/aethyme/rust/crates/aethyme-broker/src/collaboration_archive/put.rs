//! Writing an object to the archive.

use super::*;

pub(super) fn reuse_object(
    target: &Path,
    fan_out: &Path,
    digest: ObjectDigest,
) -> Result<(), ArchiveError> {
    if hash_file(target)? != digest {
        return Err(ArchiveError::CorruptObject {
            digest: digest.hex(),
        });
    }
    // A concurrent writer may not have flushed its entry yet; a
    // caller that records this object must not outrun it.
    sync_directory(fan_out)?;
    // Reuse counts as a write for reclamation's grace period (#659):
    // an unindexed object a capture is about to name must not look
    // like an old orphan.
    touch(target)?;
    Ok(())
}

/// Publish a flushed temporary as the object `digest`, after re-reading it.
pub(super) fn publish(
    store: &CollaborationStore,
    temporary: tempfile::NamedTempFile,
    digest: ObjectDigest,
) -> Result<ObjectDigest, ArchiveError> {
    // What reached the file, not what was handed to write().
    if hash_file(temporary.path())? != digest {
        return Err(ArchiveError::CorruptObject {
            digest: digest.hex(),
        });
    }
    let target = object_path(store, &digest);
    let fan_out = target.parent().expect("object paths have a parent");
    ensure_dir(fan_out)?;
    match temporary.persist_noclobber(&target) {
        Ok(_) => sync_directory(fan_out)?,
        Err(error) if error.error.kind() == std::io::ErrorKind::AlreadyExists => {
            reuse_object(&target, fan_out, digest)?;
        }
        Err(error) => return Err(io(&target, error.error)),
    }
    Ok(digest)
}

/// Set `path`'s modification time to now.
pub(super) fn touch(path: &Path) -> Result<(), ArchiveError> {
    std::fs::File::open(path)
        .and_then(|file| file.set_modified(std::time::SystemTime::now()))
        .map_err(|source| io(path, source))
}

pub(super) fn new_temporary(
    store: &CollaborationStore,
) -> Result<tempfile::NamedTempFile, ArchiveError> {
    let spool = spool_dir(store);
    ensure_dir(&spool)?;
    tempfile::Builder::new()
        .prefix(".object-")
        .tempfile_in(&spool)
        .map_err(|source| io(&spool, source))
}
