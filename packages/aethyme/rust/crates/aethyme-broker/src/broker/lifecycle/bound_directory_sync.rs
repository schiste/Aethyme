//! Permissions and durability of a private worktree root.

use super::*;

/// The bound worktree root is private state, not just a stable directory name.
/// Its owner may read/write it, but group/other write access would allow another
/// local user to alter retained worktrees after identity validation.
#[cfg(unix)]
pub(super) fn verify_private_worktree_root_permissions(path: &Path) -> Result<(), String> {
    use std::os::unix::fs::PermissionsExt;

    let metadata = std::fs::symlink_metadata(path).map_err(|error| error.to_string())?;
    if metadata.file_type().is_symlink() || !metadata.is_dir() {
        return Err("path is not a real directory".into());
    }
    let mode = metadata.permissions().mode() & 0o7777;
    if mode & 0o022 != 0 {
        return Err(format!(
            "worktree root is group- or world-writable (mode {mode:04o})"
        ));
    }
    Ok(())
}

#[cfg(not(unix))]
pub(super) fn verify_private_worktree_root_permissions(_path: &Path) -> Result<(), String> {
    Err("this platform cannot verify private worktree-root permissions".into())
}

#[cfg(not(unix))]
pub(super) fn sync_bound_directory(
    _path: &Path,
    _expected: &BoundDirectoryIdentity,
) -> Result<(), String> {
    Err("durable fresh-root publication requires Unix directory syncing".into())
}

#[cfg(unix)]
pub(super) fn sync_bound_directory(
    path: &Path,
    expected: &BoundDirectoryIdentity,
) -> Result<(), String> {
    use std::os::unix::fs::{MetadataExt, OpenOptionsExt};

    if &bound_directory_identity(path)? != expected {
        return Err("directory identity changed before syncing its entries".into());
    }
    let mut options = std::fs::OpenOptions::new();
    options
        .read(true)
        .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC | libc::O_NONBLOCK);
    let directory = options.open(path).map_err(|error| error.to_string())?;
    let metadata = directory.metadata().map_err(|error| error.to_string())?;
    if !metadata.is_dir()
        || metadata.dev() != expected.device
        || metadata.ino() != expected.inode
        || metadata.uid() != expected.uid
    {
        return Err("opened directory identity differs from the reserved identity".into());
    }
    directory.sync_all().map_err(|error| error.to_string())?;
    if &bound_directory_identity(path)? != expected {
        return Err("directory identity changed while syncing its entries".into());
    }
    Ok(())
}
