//! Where a storage root sits, and what was seen of its marker and disk.

use super::*;

/// The selected storage path's shape matters: a keyed container contains one
/// root per repository, while a direct library override is itself the root
/// whose children are sessions. Keeping this distinction through planning,
/// attribution, and apply prevents direct-root sessions from being mistaken
/// for repository roots.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum StorageRootLayout {
    KeyedContainer(PathBuf),
    DirectRoot(PathBuf),
}

impl StorageRootLayout {
    pub(super) fn path(&self) -> &Path {
        match self {
            Self::KeyedContainer(path) | Self::DirectRoot(path) => path,
        }
    }

    pub(super) fn is_direct(&self) -> bool {
        matches!(self, Self::DirectRoot(_))
    }

    pub(super) fn digest_tag(&self) -> Option<&'static str> {
        match self {
            // Keep existing keyed-container confirmations byte-for-byte
            // compatible. Only the previously ambiguous direct layout adds a
            // new digest field.
            Self::KeyedContainer(_) => None,
            Self::DirectRoot(_) => Some("direct_root"),
        }
    }
}

#[derive(Debug, Clone)]
pub(super) struct MarkerObservation {
    pub(super) status: StorageMarkerStatus,
    pub(super) marker: Option<WorktreeRootMarker>,
    pub(super) bytes: Option<Vec<u8>>,
    pub(super) error: Option<String>,
}

#[derive(Debug, Clone)]
pub(super) struct DiskObservation {
    pub(super) git_marker: bool,
    pub(super) estimated_bytes: Option<u64>,
    pub(super) estimated_inodes: Option<u64>,
}
