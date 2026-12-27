//! Listing cache entries and classing their names.

use super::*;

/// Finder and other OS metadata files that appear beside cache entries.
/// They are never cache content: the inventory ignores them (a directory
/// with such a name is still treated as an unexpected entry).
#[cfg(any(target_os = "macos", target_os = "linux"))]
fn is_os_metadata_file(entry: &Entry) -> bool {
    use std::os::unix::ffi::OsStrExt;
    let name = entry.name.as_bytes();
    (name == b".DS_Store" || name == b"Icon\r" || name.starts_with(b"._"))
        && fs::file_type(&entry.stat) == libc::S_IFREG
}

/// `list_entries` without OS metadata files, for the levels of the cache
/// hierarchy that must hold only directories (or template markers).
#[cfg(any(target_os = "macos", target_os = "linux"))]
pub(super) fn list_cache_entries(
    fd: libc::c_int,
    path: &Path,
    device: u64,
    budget: &mut Budget,
) -> Result<Vec<Entry>, CacheGcFsError> {
    let mut entries = list_entries(fd, path, device, budget)?;
    entries.retain(|entry| !is_os_metadata_file(entry));
    Ok(entries)
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
pub(super) fn utf8_name(entry: &Entry, parent: &Path) -> Result<String, CacheGcFsError> {
    entry.name.clone().into_string().map_err(|_| {
        CacheGcFsError::new(
            "unsafe_path",
            format!(
                "{} has a non-UTF-8 cache name",
                parent.join(&entry.name).display()
            ),
        )
    })
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
pub(super) fn is_staging(name: &OsStr) -> bool {
    Path::new(name)
        .extension()
        .is_some_and(|extension| extension == "staging")
}
