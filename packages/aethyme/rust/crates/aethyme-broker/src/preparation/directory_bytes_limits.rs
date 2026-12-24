//! Bytes of a directory within limits.

#[cfg(test)]
use super::*;

#[cfg(test)]
pub(super) fn directory_bytes_with_limits(
    path: &Path,
    limits: SharedCacheScanLimits,
) -> Result<Option<u64>, PreparationError> {
    directory_bytes_with_progress(path, limits, &mut |_| Ok(()))
}

#[cfg(test)]
fn directory_bytes_with_progress(
    path: &Path,
    limits: SharedCacheScanLimits,
    progress: &mut dyn FnMut(bool) -> Result<(), PreparationError>,
) -> Result<Option<u64>, PreparationError> {
    match directory_inventory_with_progress(path, limits, progress)? {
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
