//! Reading the marker bytes a fresh-root recovery compares.

use super::*;

pub(super) fn fresh_root_recovery_marker_bytes(
    marker: &WorktreeRootMarker,
) -> Result<Vec<u8>, String> {
    let mut bytes = serde_json::to_vec_pretty(marker).map_err(|error| error.to_string())?;
    bytes.push(b'\n');
    if bytes.len() > crate::worktree_registry::MAX_RECORD_BYTES {
        return Err("ownership marker exceeds its byte limit".into());
    }
    Ok(bytes)
}

#[cfg(unix)]
pub(super) fn recovery_path_file_bytes(
    path: &Path,
) -> Result<(Vec<u8>, crate::worktree_registry::RecoveryArtifactIdentity), String> {
    recovery_path_file_bytes_with_links(path, 1)
}

#[cfg(unix)]
pub(super) fn recovery_path_file_bytes_with_links(
    path: &Path,
    expected_links: u64,
) -> Result<(Vec<u8>, crate::worktree_registry::RecoveryArtifactIdentity), String> {
    use std::io::Read;
    use std::os::unix::fs::{MetadataExt, OpenOptionsExt};

    let before = std::fs::symlink_metadata(path).map_err(|error| error.to_string())?;
    // SAFETY: geteuid has no pointer arguments or caller-side memory preconditions.
    let effective_uid = unsafe { libc::geteuid() };
    if before.file_type().is_symlink()
        || !before.is_file()
        || before.nlink() != expected_links
        || before.uid() != effective_uid
        || before.len() > crate::worktree_registry::MAX_RECORD_BYTES as u64
    {
        return Err(format!(
            "{} is not a bounded regular recovery file with {expected_links} link(s)",
            path.display()
        ));
    }
    let identity = crate::worktree_registry::RecoveryArtifactIdentity {
        device: before.dev(),
        inode: before.ino(),
        owner: before.uid(),
        mode: before.mode() & 0o7777,
        links: before.nlink(),
        bytes: before.len(),
    };
    let mut options = std::fs::OpenOptions::new();
    options
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC);
    let file = options.open(path).map_err(|error| error.to_string())?;
    let opened = file.metadata().map_err(|error| error.to_string())?;
    let opened_identity = crate::worktree_registry::RecoveryArtifactIdentity {
        device: opened.dev(),
        inode: opened.ino(),
        owner: opened.uid(),
        mode: opened.mode() & 0o7777,
        links: opened.nlink(),
        bytes: opened.len(),
    };
    if opened_identity != identity {
        return Err(format!("{} changed while opening", path.display()));
    }
    let mut bytes = Vec::with_capacity(identity.bytes as usize);
    file.take(crate::worktree_registry::MAX_RECORD_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| error.to_string())?;
    let after = std::fs::symlink_metadata(path).map_err(|error| error.to_string())?;
    let after_identity = crate::worktree_registry::RecoveryArtifactIdentity {
        device: after.dev(),
        inode: after.ino(),
        owner: after.uid(),
        mode: after.mode() & 0o7777,
        links: after.nlink(),
        bytes: after.len(),
    };
    if after_identity != identity || bytes.len() as u64 != identity.bytes {
        return Err(format!("{} changed while reading", path.display()));
    }
    Ok((bytes, identity))
}

#[cfg(not(unix))]
pub(super) fn recovery_path_file_bytes(
    _path: &Path,
) -> Result<(Vec<u8>, crate::worktree_registry::RecoveryArtifactIdentity), String> {
    Err("fresh-root recovery requires Unix no-follow file checks".into())
}
