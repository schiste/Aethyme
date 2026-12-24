//! The size and bytes of a stored object.

use super::*;

/// Return an archive object's byte length without allocating its body. The
/// caller can reject an over-budget object before reading it; the eventual
/// bounded read still verifies the digest.
pub(crate) fn object_size(
    store: &CollaborationStore,
    digest: &ObjectDigest,
) -> Result<u64, ArchiveError> {
    let _response = crate::collaboration_sensitive::response_use(store)?;
    let path = object_path(store, digest);
    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    let file = match options.open(&path) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Err(ArchiveError::MissingObject {
                digest: digest.hex(),
            });
        }
        Err(source) => return Err(io(&path, source)),
    };
    let metadata = file.metadata().map_err(|source| io(&path, source))?;
    if !metadata.is_file() {
        return Err(io(
            &path,
            std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "object is not a regular file",
            ),
        ));
    }
    Ok(metadata.len())
}

pub(super) fn read_object_unlocked(
    store: &CollaborationStore,
    digest: &ObjectDigest,
    max_bytes: Option<usize>,
) -> Result<Vec<u8>, ArchiveError> {
    let path = object_path(store, digest);
    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    let file = match options.open(&path) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Err(ArchiveError::MissingObject {
                digest: digest.hex(),
            });
        }
        Err(source) => return Err(io(&path, source)),
    };
    if !file
        .metadata()
        .map_err(|source| io(&path, source))?
        .is_file()
    {
        return Err(io(
            &path,
            std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "object is not a regular file",
            ),
        ));
    }
    let limit = max_bytes.map(|size| size as u64 + 1).unwrap_or(u64::MAX);
    let mut bytes = Vec::new();
    file.take(limit)
        .read_to_end(&mut bytes)
        .map_err(|source| io(&path, source))?;
    if let Some(limit) = max_bytes
        && bytes.len() > limit
    {
        return Err(ArchiveError::ObjectTooLarge {
            digest: digest.hex(),
            limit,
        });
    }
    if ObjectDigest::of(&bytes) != *digest {
        return Err(ArchiveError::CorruptObject {
            digest: digest.hex(),
        });
    }
    Ok(bytes)
}
