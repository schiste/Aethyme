//! Checking and trying the exclusive lock.

use super::*;

impl ExclusiveFileLock {
    /// Whether `path` still names the locked file (same device and inode):
    /// `false` once it was unlinked or replaced.
    pub(crate) fn names_path(&self, path: &Path) -> bool {
        use std::os::unix::fs::MetadataExt;
        match (std::fs::symlink_metadata(path), self.file.metadata()) {
            (Ok(named), Ok(open)) => named.dev() == open.dev() && named.ino() == open.ino(),
            _ => false,
        }
    }

    /// When the locked file was last modified.
    pub(crate) fn modified(&self) -> io::Result<std::time::SystemTime> {
        self.file.metadata()?.modified()
    }

    /// Lock `file` exclusively if nobody holds it; `None` when it is held.
    pub(crate) fn try_acquire(file: File) -> io::Result<Option<Self>> {
        match file.try_lock() {
            Ok(()) => Ok(Some(Self {
                file,
                lifecycle_held_since: None,
                lifecycle_holder: None,
            })),
            Err(std::fs::TryLockError::WouldBlock) => Ok(None),
            Err(std::fs::TryLockError::Error(error)) => Err(error),
        }
    }
}
