//! Creating and syncing the recovery marker.

use super::*;

#[cfg(unix)]
pub(super) fn create_fresh_root_recovery_marker(
    root: &Path,
    marker: &WorktreeRootMarker,
    expected_root: &BoundDirectoryIdentity,
) -> Result<crate::worktree_registry::RecoveryArtifactIdentity, String> {
    use std::io::Write;
    use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};

    if &bound_directory_identity(root)? != expected_root {
        return Err("reserved root identity changed before marker creation".into());
    }
    let path = root.join(crate::broker::WORKTREE_ROOT_MARKER);
    let bytes = fresh_root_recovery_marker_bytes(marker)?;
    let mut options = std::fs::OpenOptions::new();
    options
        .write(true)
        .create_new(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC | libc::O_NONBLOCK);
    let mut file = options
        .open(&path)
        .map_err(|error| format!("cannot create marker without replacement: {error}"))?;
    let metadata = file.metadata().map_err(|error| error.to_string())?;
    // SAFETY: geteuid has no pointer arguments or caller-side memory preconditions.
    let effective_uid = unsafe { libc::geteuid() };
    if !metadata.is_file() || metadata.nlink() != 1 || metadata.uid() != effective_uid {
        return Err("new recovery marker is not a single-link file owned by this user".into());
    }
    file.set_permissions(std::fs::Permissions::from_mode(0o600))
        .map_err(|error| format!("cannot protect fresh recovery marker: {error}"))?;
    file.write_all(&bytes)
        .and_then(|()| file.sync_all())
        .map_err(|error| format!("cannot durably write fresh recovery marker: {error}"))?;
    let opened = file.metadata().map_err(|error| error.to_string())?;
    let opened_identity = crate::worktree_registry::RecoveryArtifactIdentity {
        device: opened.dev(),
        inode: opened.ino(),
        owner: opened.uid(),
        mode: opened.mode() & 0o7777,
        links: opened.nlink(),
        bytes: opened.len(),
    };
    let (actual, named_identity) = recovery_path_file_bytes(&path)?;
    if actual != bytes
        || named_identity != opened_identity
        || &bound_directory_identity(root)? != expected_root
    {
        return Err("fresh recovery marker or root changed during publication".into());
    }
    Ok(opened_identity)
}

#[cfg(unix)]
pub(super) fn sync_fresh_root_recovery_marker_file(
    root: &Path,
    marker: &WorktreeRootMarker,
    expected_root: &BoundDirectoryIdentity,
    expected_file: &crate::worktree_registry::RecoveryArtifactIdentity,
) -> Result<(), String> {
    use std::os::unix::fs::{MetadataExt, OpenOptionsExt};

    if &bound_directory_identity(root)? != expected_root {
        return Err("reserved root identity changed before marker file sync".into());
    }
    let path = root.join(crate::broker::WORKTREE_ROOT_MARKER);
    let expected_bytes = fresh_root_recovery_marker_bytes(marker)?;
    let (bytes, named_identity) = recovery_path_file_bytes(&path)?;
    if bytes != expected_bytes || &named_identity != expected_file {
        return Err("recovery marker bytes or file identity changed before file sync".into());
    }

    let mut options = std::fs::OpenOptions::new();
    options
        .write(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC);
    let file = options
        .open(&path)
        .map_err(|error| format!("cannot open recovery marker without following links: {error}"))?;
    let opened = file.metadata().map_err(|error| error.to_string())?;
    let opened_identity = crate::worktree_registry::RecoveryArtifactIdentity {
        device: opened.dev(),
        inode: opened.ino(),
        owner: opened.uid(),
        mode: opened.mode() & 0o7777,
        links: opened.nlink(),
        bytes: opened.len(),
    };
    if !opened.is_file() || &opened_identity != expected_file {
        return Err("recovery marker file identity changed while opening for sync".into());
    }
    file.sync_all()
        .map_err(|error| format!("cannot durably sync recovery marker contents: {error}"))?;

    let (bytes_after, identity_after) = recovery_path_file_bytes(&path)?;
    if bytes_after != expected_bytes
        || &identity_after != expected_file
        || &bound_directory_identity(root)? != expected_root
    {
        return Err("recovery marker or root changed during marker file sync".into());
    }
    Ok(())
}

#[cfg(not(unix))]
pub(super) fn create_fresh_root_recovery_marker(
    _root: &Path,
    _marker: &WorktreeRootMarker,
    _expected_root: &BoundDirectoryIdentity,
) -> Result<crate::worktree_registry::RecoveryArtifactIdentity, String> {
    Err("fresh-root recovery requires Unix no-follow marker creation".into())
}

#[cfg(not(unix))]
pub(super) fn sync_fresh_root_recovery_marker_file(
    _root: &Path,
    _marker: &WorktreeRootMarker,
    _expected_root: &BoundDirectoryIdentity,
    _expected_file: &crate::worktree_registry::RecoveryArtifactIdentity,
) -> Result<(), String> {
    Err("fresh-root recovery requires Unix no-follow marker sync".into())
}
