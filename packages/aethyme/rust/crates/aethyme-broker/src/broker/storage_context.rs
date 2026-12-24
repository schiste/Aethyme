//! The storage a broker captured when it was opened.

use super::*;

/// The exact host paths captured for one broker handle. Detached maintenance
/// workers receive this context explicitly so their environment cannot send
/// them to a different host database or cache.
#[derive(Debug, Clone, Default)]
pub(crate) struct BrokerStorageContext {
    pub(crate) repository_root: Option<PathBuf>,
    pub(crate) git_common_dir: Option<PathBuf>,
    pub(crate) host_state_dir: Option<PathBuf>,
    pub(crate) host_resource_db_path: Option<PathBuf>,
    pub(crate) host_cache_dir: Option<PathBuf>,
    pub(crate) preparation_cache_root_override: Option<PathBuf>,
    pub(crate) preparation_cache_root_identity: Option<Vec<u8>>,
    pub(crate) preparation_cache_root_state: Option<PreparationCacheRootState>,
    pub(crate) preparation_cache_root_handle: Option<Arc<File>>,
    pub(crate) host_operation_db_path: Option<PathBuf>,
    pub(crate) worktree_root_override: Option<PathBuf>,
    pub(crate) worktree_root_environment_override: Option<PathBuf>,
    pub(crate) collaboration_state_dir: Option<PathBuf>,
    pub(crate) host_state_dir_is_explicit: bool,
    pub(crate) capture_error: Option<String>,
}

#[derive(Debug, Clone)]
pub(crate) enum PreparationCacheRootState {
    Uninitialized,
    Marked {
        coordinator_db_path: PathBuf,
        nonce: String,
        cache_root_identity: Option<Vec<u8>>,
    },
}

#[derive(Debug, Clone)]
pub(crate) struct PreparationCacheRootGuard {
    pub(crate) root_path: PathBuf,
    pub(crate) root_identity: Vec<u8>,
    pub(crate) state: PreparationCacheRootState,
    pub(crate) captured_resource_db_path: PathBuf,
    pub(crate) root_handle: Arc<File>,
    pub(crate) placement_root: Option<PreparationCachePlacementRootGuard>,
}

#[derive(Debug, Clone)]
pub(crate) struct PreparationCachePlacementRootGuard {
    pub(crate) path: PathBuf,
    pub(crate) identity: Vec<u8>,
    pub(crate) marker: WorktreeRootMarker,
}

#[derive(Debug, Clone)]
pub(crate) struct PreparationCacheRootBinding {
    pub(crate) path: PathBuf,
    pub(crate) identity: Option<Vec<u8>>,
    pub(crate) instance_nonce: Option<String>,
    pub(crate) root_guard: Option<PreparationCacheRootGuard>,
}

impl PreparationCacheRootBinding {
    pub(crate) fn validate(&self) -> Result<(), crate::BrokerOpError> {
        match &self.root_guard {
            Some(guard) => crate::broker::lifecycle::validate_preparation_cache_root_guard(guard),
            None => Ok(()),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ArtifactSweepNamespaceRegistration {
    Registered,
    AtCapacity,
    InvalidRegistry,
}
