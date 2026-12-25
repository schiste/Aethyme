//! Whether an intent file and its parent are private.

use super::*;

#[cfg(unix)]
pub(super) fn verify_owned_private(metadata: &fs::Metadata) -> Result<(), String> {
    use std::os::unix::fs::MetadataExt;

    // SAFETY: geteuid has no pointer arguments or preconditions.
    let current_uid = unsafe { libc::geteuid() };
    if metadata.uid() != current_uid || metadata.mode() & 0o077 != 0 {
        return Err("archive cleanup intent is not privately owned by this user".into());
    }
    Ok(())
}

pub(super) fn verify_private_parent(path: &Path) -> Result<(), String> {
    let parent = path
        .parent()
        .ok_or_else(|| "archive cleanup intent has no parent directory".to_owned())?;
    let metadata = fs::symlink_metadata(parent)
        .map_err(|error| format!("cannot inspect archive cleanup intent directory: {error}"))?;
    if !metadata.is_dir() || metadata.file_type().is_symlink() {
        return Err("archive cleanup intent parent is not a regular directory".into());
    }
    verify_owned_private(&metadata)
}

#[cfg(not(unix))]
pub(super) fn verify_owned_private(_metadata: &fs::Metadata) -> Result<(), String> {
    Err("archive cleanup intent ownership cannot be verified on this platform".into())
}
