//! A resolved placement.

use super::*;

/// Where one kind of data goes now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Resolved {
    pub configured: Location,
    /// The qualified storage root, when the data goes there.
    pub storage_root: Option<PathBuf>,
    /// Why a storage placement fell back to the host.
    pub fallback: Option<Fallback>,
}

impl Resolved {
    pub(super) fn host(configured: Location, fallback: Option<Fallback>) -> Self {
        Self {
            configured,
            storage_root: None,
            fallback,
        }
    }

    /// The storage root the data goes to, if any.
    pub fn on_storage(&self) -> Option<&Path> {
        self.storage_root.as_deref()
    }
}
