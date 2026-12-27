//! The budget under a guard.

use super::*;

#[cfg(test)]
#[allow(clippy::too_many_arguments)]
pub(super) fn shared_cache_budget_at_with_guard(
    budget: Option<&SharedCacheBudget>,
    cache_root: &Path,
    resource_db_path: &Path,
    repository: &str,
    digest: &str,
    expected_root_identity: Option<&[u8]>,
    root_binding: Option<&crate::broker::PreparationCacheRootBinding>,
    progress: &mut dyn FnMut(bool) -> Result<(), PreparationError>,
) -> Result<Option<SharedCacheRotation>, PreparationError> {
    shared_cache_budget_at_with_scan_limits(
        SharedCacheBudgetRequest {
            budget,
            cache_root,
            resource_db_path,
            repository,
            digest,
            expected_root_identity,
            root_binding,
        },
        progress,
        SharedCacheScanLimits::default(),
    )
}

pub(super) struct SharedCacheBudgetRequest<'a> {
    pub(super) budget: Option<&'a SharedCacheBudget>,
    pub(super) cache_root: &'a Path,
    pub(super) resource_db_path: &'a Path,
    pub(super) repository: &'a str,
    pub(super) digest: &'a str,
    pub(super) expected_root_identity: Option<&'a [u8]>,
    pub(super) root_binding: Option<&'a crate::broker::PreparationCacheRootBinding>,
}

#[cfg(test)]
pub(super) fn shared_cache_budget_at_with_scan_limits(
    request: SharedCacheBudgetRequest<'_>,
    progress: &mut dyn FnMut(bool) -> Result<(), PreparationError>,
    scan_limits: SharedCacheScanLimits,
) -> Result<Option<SharedCacheRotation>, PreparationError> {
    shared_cache_budget_with_background(request, None, progress, scan_limits)
}
