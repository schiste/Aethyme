//! Pinning a tree and naming its identity.

use super::*;

impl PinnedTreeRemoval {
    /// Open and pin `path` and its containing directory without following any
    /// symlink in the canonical parent path or at the final path component.
    pub(crate) fn open(_path: &Path) -> io::Result<Self> {
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        {
            Ok(Self(unix::PinnedTreeRemoval::open(_path)?))
        }
        #[cfg(not(any(target_os = "linux", target_os = "macos")))]
        {
            Err(unsupported_platform())
        }
    }

    /// Identity of the directory opened by [`Self::open`].
    pub(crate) fn object_identity(&self) -> io::Result<TreeObjectIdentity> {
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        {
            Ok(self.0.object_identity)
        }
        #[cfg(not(any(target_os = "linux", target_os = "macos")))]
        {
            Err(unsupported_platform())
        }
    }

    /// Filesystem identity read from the retained directory descriptor.
    ///
    /// The byte representation is the platform `statfs.f_fsid` field, matching
    /// the worktree-root registry's saved filesystem fingerprint.
    pub(crate) fn filesystem_identity(&self) -> io::Result<Vec<u8>> {
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        {
            Ok(self.0.filesystem_identity.clone())
        }
        #[cfg(not(any(target_os = "linux", target_os = "macos")))]
        {
            Err(unsupported_platform())
        }
    }
}
