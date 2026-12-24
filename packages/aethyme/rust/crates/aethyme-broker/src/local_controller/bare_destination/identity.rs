//! Which file on disk a path names.

use super::*;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct FileIdentity {
    #[cfg(unix)]
    pub(super) device: u64,
    #[cfg(unix)]
    pub(super) inode: u64,
}

#[cfg(unix)]
pub(super) fn file_identity(metadata: &Metadata) -> Result<FileIdentity, ControllerError> {
    use std::os::unix::fs::MetadataExt;
    Ok(FileIdentity {
        device: metadata.dev(),
        inode: metadata.ino(),
    })
}

#[cfg(not(unix))]
pub(super) fn file_identity(_: &Metadata) -> Result<FileIdentity, ControllerError> {
    Err(rejected(
        "this platform cannot provide the filesystem identity required for endpoint pinning",
    ))
}
