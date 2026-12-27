//! Making a state directory change durable.

use super::*;

#[cfg(unix)]
pub(in super::super) fn sync_gc_state_directory(
    parent: &Path,
    expected_identity: GcStateDirectoryIdentity,
) -> Result<(), BrokerOpError> {
    use std::os::unix::fs::{MetadataExt, OpenOptionsExt};

    let mut options = std::fs::OpenOptions::new();
    options
        .read(true)
        .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC);
    let directory = options
        .open(parent)
        .map_err(|source| gc_io(parent, source))?;
    let metadata = directory
        .metadata()
        .map_err(|source| gc_io(parent, source))?;
    // SAFETY: geteuid has no pointer preconditions.
    let uid = unsafe { libc::geteuid() };
    let identity = GcStateDirectoryIdentity {
        device: metadata.dev(),
        inode: metadata.ino(),
    };
    if !metadata.is_dir()
        || metadata.uid() != uid
        || metadata.mode() & 0o022 != 0
        || identity != expected_identity
    {
        return Err(gc_archive_refusal(
            "state directory identity or ownership changed before it could be synced",
        ));
    }
    directory.sync_all().map_err(|source| gc_io(parent, source))
}

#[cfg(not(unix))]
pub(in super::super) fn sync_gc_state_directory(
    _parent: &Path,
    _expected_identity: GcStateDirectoryIdentity,
) -> Result<(), BrokerOpError> {
    Err(gc_archive_refusal(
        "safe no-follow journal archival is supported only on Unix",
    ))
}
