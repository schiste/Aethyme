//! Stamps that show a configuration file changed.

use super::*;

/// Identity of a file at one moment; `None` when it does not exist.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct FileStamp(pub(super) Option<(u64, Option<SystemTime>, u64, u64)>);

impl FileStamp {
    pub(super) fn of(path: &Path) -> Result<Self, Fallback> {
        match std::fs::symlink_metadata(path) {
            Ok(metadata) => Ok(Self(Some((
                metadata.len(),
                metadata.modified().ok(),
                inode(&metadata),
                change_time(&metadata),
            )))),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Self(None)),
            Err(_) => Err(Fallback::Gix),
        }
    }
}

#[cfg(unix)]
fn inode(metadata: &std::fs::Metadata) -> u64 {
    use std::os::unix::fs::MetadataExt;
    metadata.ino()
}

#[cfg(not(unix))]
fn inode(_metadata: &std::fs::Metadata) -> u64 {
    0
}
