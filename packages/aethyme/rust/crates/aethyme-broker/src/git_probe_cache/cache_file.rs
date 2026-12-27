//! Reading and writing the cache file.

use super::*;

/// `Ok(None)` when there is no file; `Err` when there is one we must not
/// believe.
#[cfg(unix)]
pub(super) fn read_cache(path: &Path) -> Result<Option<CacheFile>, ()> {
    read_cache_owned_by(path, effective_uid())
}

/// [`read_cache`] for an expected owner, so a test can prove an owner
/// mismatch is refused without being root.
#[cfg(unix)]
pub(super) fn read_cache_owned_by(path: &Path, uid: u32) -> Result<Option<CacheFile>, ()> {
    use std::io::Read as _;
    use std::os::unix::fs::{MetadataExt as _, OpenOptionsExt as _};

    let Some(parent) = path.parent() else {
        return Err(());
    };
    match std::fs::symlink_metadata(parent) {
        Ok(metadata)
            if metadata.is_dir() && metadata.uid() == uid && metadata.mode() & 0o022 == 0 => {}
        Ok(_) => return Err(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err(()),
    }
    let mut file = match std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
    {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err(()),
    };
    let metadata = file.metadata().map_err(|_| ())?;
    if !metadata.is_file()
        || metadata.uid() != uid
        || metadata.mode() & 0o777 != 0o600
        || metadata.len() > MAX_FILE_BYTES
    {
        return Err(());
    }
    let mut bytes = Vec::new();
    file.by_ref()
        .take(MAX_FILE_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| ())?;
    if bytes.len() as u64 > MAX_FILE_BYTES {
        return Err(());
    }
    let parsed: CacheFile = serde_json::from_slice(&bytes).map_err(|_| ())?;
    if parsed.schema != CACHE_SCHEMA || parsed.entries.len() > MAX_ENTRIES {
        return Err(());
    }
    Ok(Some(parsed))
}

#[cfg(not(unix))]
pub(super) fn read_cache(_path: &Path) -> Result<Option<CacheFile>, ()> {
    Ok(None)
}
