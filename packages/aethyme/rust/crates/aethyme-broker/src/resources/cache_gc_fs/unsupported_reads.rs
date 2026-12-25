//! Reads on platforms without cache support.

use super::*;

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
pub(crate) fn open_prune_log(
    _environment_root: &Path,
    _expected_cache_path: &Path,
    _expected_cache_identity: CacheFsIdentity,
    _cap: u64,
) -> Result<CachePruneLog, CacheGcFsError> {
    Err(CacheGcFsError::new(
        "unsupported_platform",
        "safe environment-cache logs are supported only on macOS and Linux",
    ))
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
pub(crate) fn inventory(
    _environment_root: &Path,
    _deadline: Option<Instant>,
) -> Result<Option<CacheInventory>, CacheGcFsError> {
    Err(CacheGcFsError::new(
        "unsupported_platform",
        "safe environment-cache inventory is supported only on macOS and Linux",
    ))
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
pub(crate) fn inventory_for_prune(
    _environment_root: &Path,
    _deadline: Option<Instant>,
    _include_templates: bool,
) -> Result<Option<CacheInventory>, CacheGcFsError> {
    Err(CacheGcFsError::new(
        "unsupported_platform",
        "safe environment-cache inventory is supported only on macOS and Linux",
    ))
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
pub(crate) fn read_regular_file(
    _directory_path: &Path,
    _name: &str,
    _max_bytes: usize,
    _deadline: Option<Instant>,
) -> Result<Option<Vec<u8>>, CacheGcFsError> {
    Err(CacheGcFsError::new(
        "unsupported_platform",
        "safe environment-cache metadata reads are supported only on macOS and Linux",
    ))
}
