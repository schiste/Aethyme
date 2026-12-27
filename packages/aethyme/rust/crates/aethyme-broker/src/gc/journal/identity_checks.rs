//! Whether a state directory or file is the one it should be.

use super::*;

#[cfg(unix)]
pub(in super::super) fn gc_state_directory_identity(
    path: &Path,
) -> Result<GcStateDirectoryIdentity, BrokerOpError> {
    use std::os::unix::fs::MetadataExt;

    let metadata = std::fs::symlink_metadata(path).map_err(|source| gc_io(path, source))?;
    // SAFETY: geteuid has no pointer preconditions.
    let uid = unsafe { libc::geteuid() };
    if metadata.file_type().is_symlink()
        || !metadata.is_dir()
        || metadata.uid() != uid
        || metadata.mode() & 0o022 != 0
    {
        return Err(gc_archive_refusal(format!(
            "state directory is not an owned, non-writable real directory: {}",
            path.display()
        )));
    }
    Ok(GcStateDirectoryIdentity {
        device: metadata.dev(),
        inode: metadata.ino(),
    })
}

#[cfg(not(unix))]
pub(in super::super) fn gc_state_directory_identity(
    _path: &Path,
) -> Result<GcStateDirectoryIdentity, BrokerOpError> {
    Err(gc_archive_refusal(
        "safe no-follow journal archival is supported only on Unix",
    ))
}

#[cfg(unix)]
pub(in super::super) fn gc_state_file_identity_with_link_limit(
    metadata: &std::fs::Metadata,
    path: &Path,
    max_links: u64,
) -> Result<GcStateFileIdentity, BrokerOpError> {
    use std::os::unix::fs::MetadataExt;

    // SAFETY: geteuid has no pointer preconditions.
    let uid = unsafe { libc::geteuid() };
    if metadata.file_type().is_symlink()
        || !metadata.is_file()
        || metadata.uid() != uid
        || metadata.nlink() == 0
        || metadata.nlink() > max_links
        || metadata.mode() & 0o077 != 0
    {
        return Err(gc_archive_refusal(format!(
            "journal path is not a private, owned regular file: {}",
            path.display()
        )));
    }
    Ok(GcStateFileIdentity {
        device: metadata.dev(),
        inode: metadata.ino(),
    })
}

#[cfg(not(unix))]
pub(in super::super) fn gc_state_file_identity_with_link_limit(
    _metadata: &std::fs::Metadata,
    _path: &Path,
    _max_links: u64,
) -> Result<GcStateFileIdentity, BrokerOpError> {
    Err(gc_archive_refusal(
        "safe no-follow journal archival is supported only on Unix",
    ))
}
