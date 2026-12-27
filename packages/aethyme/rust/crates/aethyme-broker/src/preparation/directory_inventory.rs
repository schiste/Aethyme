//! The inventory of a cache directory.

use super::*;

#[cfg(test)]
pub(super) fn directory_inventory_with_progress(
    path: &Path,
    limits: SharedCacheScanLimits,
    progress: &mut dyn FnMut(bool) -> Result<(), PreparationError>,
) -> Result<SharedCacheInventory, PreparationError> {
    directory_inventory_with_budget(path, limits, None, progress)
}

/// The bounded no-follow inventory of `path`, stopping with
/// [`SharedCacheInventory::OverBudget`] once the bytes seen pass
/// `stop_above_bytes`.
pub(super) fn directory_inventory_with_budget(
    path: &Path,
    limits: SharedCacheScanLimits,
    stop_above_bytes: Option<u64>,
    progress: &mut dyn FnMut(bool) -> Result<(), PreparationError>,
) -> Result<SharedCacheInventory, PreparationError> {
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    {
        directory_inventory_fd_relative_with_progress(
            path,
            limits,
            stop_above_bytes,
            |_| {},
            progress,
        )
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    {
        Err(shared_cache_scan_refusal(
            path,
            "bounded no-follow inventory is unsupported on this platform",
        ))
    }
}

#[cfg(test)]
pub(super) fn shared_cache_inventory_limit_refusal(
    path: &Path,
    limit: SharedCacheInventoryLimit,
) -> PreparationError {
    let reason = match limit {
        SharedCacheInventoryLimit::Time => "cache inventory time limit was exceeded",
        SharedCacheInventoryLimit::Entries => "cache inventory entry limit was exceeded",
    };
    shared_cache_scan_refusal(path, reason)
}
