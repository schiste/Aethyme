//! The descriptor-relative walk.

use super::*;

#[cfg(any(target_os = "linux", target_os = "macos"))]
pub(super) struct SharedCacheDirectoryFrame {
    pub(super) stream: SharedCacheDirectoryStream,
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
pub(super) enum SharedCacheScanOpenTarget {
    Root,
    Child,
}

#[cfg(all(test, any(target_os = "linux", target_os = "macos")))]
pub(super) fn directory_bytes_fd_relative_with_hook<F>(
    path: &Path,
    limits: SharedCacheScanLimits,
    before_open: F,
) -> Result<Option<u64>, PreparationError>
where
    F: FnMut(SharedCacheScanOpenTarget),
{
    match directory_inventory_fd_relative_with_progress(
        path,
        limits,
        None,
        before_open,
        &mut |_| Ok(()),
    )? {
        SharedCacheInventory::Absent => Ok(None),
        SharedCacheInventory::Complete { bytes } => Ok(Some(bytes)),
        SharedCacheInventory::BoundedIncomplete { limit, .. } => {
            Err(shared_cache_inventory_limit_refusal(path, limit))
        }
        SharedCacheInventory::OverBudget {
            observed_bytes_lower_bound,
        } => Ok(Some(observed_bytes_lower_bound)),
    }
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
pub(super) fn directory_inventory_fd_relative_with_progress<F>(
    path: &Path,
    limits: SharedCacheScanLimits,
    stop_above_bytes: Option<u64>,
    before_open: F,
    progress: &mut dyn FnMut(bool) -> Result<(), PreparationError>,
) -> Result<SharedCacheInventory, PreparationError>
where
    F: FnMut(SharedCacheScanOpenTarget),
{
    directory_inventory_fd_relative_walk(
        path,
        limits,
        stop_above_bytes,
        SharedCacheScanConcurrency::Exclusive,
        before_open,
        progress,
        &mut |_, _| Ok(()),
    )
    .map(|(inventory, _)| inventory)
}
