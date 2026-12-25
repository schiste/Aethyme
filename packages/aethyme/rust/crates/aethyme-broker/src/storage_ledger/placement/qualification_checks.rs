//! Whether a storage root may be used.

use super::*;

#[cfg(unix)]
fn owned_by_this_user(metadata: &fs::Metadata) -> bool {
    use std::os::unix::fs::MetadataExt;
    // SAFETY: geteuid has no preconditions and cannot fail.
    metadata.uid() == unsafe { libc::geteuid() }
}

fn local_file_system(path: &Path) -> bool {
    #[cfg(test)]
    if let Some(local) = LOCAL_FOR_TEST.with(std::cell::Cell::get) {
        return local;
    }
    crate::collaboration_state::filesystem_of(path).1
}

/// Whether `path` may hold placed data: a real directory (no symbolic link
/// at it) carrying a plain-file adoption marker, both owned by this user, on
/// a mounted, local file system.
pub fn qualify(path: &Path) -> Result<(), Fallback> {
    let metadata = fs::symlink_metadata(path).map_err(|_| Fallback::Unavailable)?;
    if metadata.file_type().is_symlink() {
        return Err(Fallback::Symlink);
    }
    if !metadata.is_dir() {
        return Err(Fallback::Unavailable);
    }
    // A directory left on the startup disk where a volume used to mount.
    if crate::verification::removable_volume_unavailable_reason(path).is_some() {
        return Err(Fallback::Unavailable);
    }
    let marker = fs::symlink_metadata(path.join(STORAGE_ROOT_MARKER))
        .ok()
        .filter(|marker| marker.file_type().is_file())
        .ok_or(Fallback::NotAdopted)?;
    if !owned_by_this_user(&metadata) || !owned_by_this_user(&marker) {
        return Err(Fallback::ForeignOwner);
    }
    if !local_file_system(path) {
        return Err(Fallback::NotLocal);
    }
    Ok(())
}

#[cfg(not(unix))]
fn owned_by_this_user(_metadata: &fs::Metadata) -> bool {
    true
}
