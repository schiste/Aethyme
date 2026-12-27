//! The results, errors and pinned root of a tree removal.

use super::*;

/// The directory is gone.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TreeRemoval {
    Complete,
    /// The budget ran out. The directory and its witness remain resumable.
    Interrupted,
}

/// Error from a bounded tree removal, including successful unlink progress.
#[derive(Debug)]
pub(crate) struct TreeRemovalError {
    pub(crate) source: io::Error,
    pub(crate) entries_reclaimed: usize,
}

/// Stable identity of one opened directory object.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct TreeObjectIdentity {
    pub(crate) device: u64,
    pub(crate) inode: u64,
}

/// A condemned tree opened without following its final path component.
///
/// The object and filesystem identities are read from the retained directory
/// handle. A registry claim can hold this value through apply so the identity
/// it verified is the object the deleter removes.
#[cfg(any(target_os = "linux", target_os = "macos"))]
pub(crate) struct PinnedTreeRemoval(pub(super) unix::PinnedTreeRemoval);

/// Deletion is deliberately unavailable where the no-follow implementation
/// has not been qualified.
#[cfg(not(any(target_os = "linux", target_os = "macos")))]
pub(crate) struct PinnedTreeRemoval;

/// Unlinks between two re-checks of the ancestors' identities in
/// [`PinnedTreeRemoval::remove_trusting_listing_types_with_guard`]; every
/// directory open and every directory removal re-checks them too.
pub(crate) const LISTED_TYPE_BINDING_CHECK_EVERY: u32 = 256;

/// The longest the listing-type mode goes without re-checking the
/// ancestors, whatever the unlink count: on a slow volume 256 unlinks can
/// take seconds, and a directory moved out meanwhile would lose them all.
pub(crate) const LISTED_TYPE_BINDING_CHECK_INTERVAL: std::time::Duration =
    std::time::Duration::from_millis(50);

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
pub(super) fn unsupported_platform() -> io::Error {
    io::Error::new(
        io::ErrorKind::Unsupported,
        "safe descriptor-relative tree removal is unavailable on this platform",
    )
}
