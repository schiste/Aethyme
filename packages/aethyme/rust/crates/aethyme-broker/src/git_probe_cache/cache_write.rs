//! Writing the cache file.

use super::*;

#[cfg(unix)]
pub(super) fn write_cache(path: &Path, entries: Vec<CacheEntry>) -> std::io::Result<()> {
    use std::os::unix::fs::MetadataExt as _;

    let parent = path
        .parent()
        .ok_or_else(|| std::io::Error::other("cache path has no parent"))?;
    if !parent.exists() {
        std::fs::create_dir_all(parent)?;
        crate::host_state::protect_host_state_path(parent, true)?;
    }
    let metadata = std::fs::symlink_metadata(parent)?;
    if !metadata.is_dir() || metadata.uid() != effective_uid() || metadata.mode() & 0o022 != 0 {
        return Err(std::io::Error::other(
            "git probe cache directory is not private to this user",
        ));
    }
    let bytes = serde_json::to_vec(&CacheFile {
        schema: CACHE_SCHEMA,
        entries,
    })
    .map_err(std::io::Error::other)?;
    // A private temporary in the same directory, renamed over the target:
    // readers see the old file or the new one, never a torn write.
    crate::atomic_file::with_synced_temporary(path, &bytes, |temporary| {
        std::fs::rename(temporary, path)
    })
}

#[cfg(not(unix))]
pub(super) fn write_cache(_path: &Path, _entries: Vec<CacheEntry>) -> std::io::Result<()> {
    Ok(())
}
