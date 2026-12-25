//! The cache root marker and capture states.

use super::*;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(super) struct PreparationCacheRootMarker {
    pub(super) schema: String,
    pub(super) version: u8,
    pub(super) root_path: PathBuf,
    pub(super) root_identity: DirectoryIdentity,
    pub(super) coordinator_db_path: PathBuf,
    pub(super) nonce: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum PreparationCacheRootCaptureState {
    Uninitialized,
    Marked {
        coordinator_db_path: PathBuf,
        nonce: String,
        cache_root_identity: Option<Vec<u8>>,
    },
}

#[derive(Debug)]
pub(crate) struct PreparationCacheRootCapture {
    pub(crate) directory: File,
    pub(crate) identity: Vec<u8>,
    pub(crate) state: PreparationCacheRootCaptureState,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct InitializedPreparationCacheRoot {
    pub(crate) nonce: String,
    pub(crate) root_identity: Vec<u8>,
    pub(crate) cache_root_identity: Vec<u8>,
    pub(crate) coordinator_db_path: PathBuf,
}
