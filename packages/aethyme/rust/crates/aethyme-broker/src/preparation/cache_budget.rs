//! The shared cache budget.

use super::*;

/// Rotate the shared store when it exceeds its declared budget or the bounded
/// size inventory reaches its time or entry limit.
///
/// Rotation is whole-store rather than per-entry because the budget exists to
/// bound a *rate* of growth, and evicting the oldest entries is a policy the
/// package managers inside the store already own. It is reported rather than
/// silent, because a customer watching a cache reset mid-day deserves to know
/// which command did it. An incomplete inventory is reported with no exact
/// pre-rotation byte count and an explicit reason.
///
/// Recovers any prior rotation before applying the optional budget. A missing
/// budget still avoids a size measurement, but cannot leave a published
/// rotation half-finished while allowing a new preparation command to start.
pub(super) fn shared_cache_budget(
    budget: Option<&SharedCacheBudget>,
    digest: &str,
    broker: &Broker,
    cache_root_binding: &crate::broker::PreparationCacheRootBinding,
    background: Option<&cache_measurement::SharedCacheMeasurement>,
    progress: &mut dyn FnMut(bool) -> Result<(), PreparationError>,
    scan_limits: SharedCacheScanLimits,
) -> Result<Option<SharedCacheRotation>, PreparationError> {
    let cache_root = cache_root_binding.path.clone();
    let resource_db_path = broker
        .storage_context()
        .host_resource_db_path
        .as_deref()
        .ok_or_else(|| PreparationError::StorageUnavailable {
            path: cache_root.clone(),
            reason: "the broker's captured host resource database path is unavailable".into(),
        })?;
    let repository = repository_identity(broker);
    shared_cache_budget_with_background(
        SharedCacheBudgetRequest {
            budget,
            cache_root: &cache_root,
            resource_db_path,
            repository: &repository,
            digest,
            expected_root_identity: cache_root_binding.identity.as_deref(),
            root_binding: Some(cache_root_binding),
        },
        background,
        progress,
        scan_limits,
    )
}

pub(super) fn ensure_preparation_cache_root_on_worktree_volume(
    worktree: &Path,
    binding: &crate::broker::PreparationCacheRootBinding,
) -> Result<(), PreparationError> {
    binding
        .validate()
        .map_err(|error| PreparationError::StorageUnavailable {
            path: binding.path.clone(),
            reason: format!("captured preparation-cache root changed: {error}"),
        })?;
    let worktree_identity =
        rotation_debt::DirectoryIdentity::capture(worktree).map_err(|error| {
            PreparationError::StorageUnavailable {
                path: worktree.to_path_buf(),
                reason: format!("cannot verify worktree filesystem: {error}"),
            }
        })?;
    let cache_identity =
        rotation_debt::DirectoryIdentity::capture(&binding.path).map_err(|error| {
            PreparationError::StorageUnavailable {
                path: binding.path.clone(),
                reason: format!("cannot verify preparation-cache filesystem: {error}"),
            }
        })?;
    if !worktree_identity.same_filesystem(&cache_identity) {
        return Err(PreparationError::StorageUnavailable {
            path: binding.path.clone(),
            reason:
                "selected preparation-cache root is on a different filesystem from the worktree"
                    .into(),
        });
    }
    Ok(())
}

/// Rotation against an explicit cache root and repository identity.
///
/// Split from [`shared_cache_budget`] so the decision is testable without a
/// broker, a host state directory, or a real package-manager store on disk.
/// The caller holds the exclusive lease while this function recovers existing
/// debt and applies any newly declared budget.
#[cfg(test)]
pub(super) fn shared_cache_budget_at(
    budget: Option<&SharedCacheBudget>,
    cache_root: &Path,
    repository: &str,
    digest: &str,
) -> Result<Option<SharedCacheRotation>, PreparationError> {
    let resource_db_path = cache_root
        .parent()
        .unwrap_or(cache_root)
        .join(".aethyme-test-host-resources.sqlite3");
    shared_cache_budget_at_with_resource_db(
        budget,
        cache_root,
        &resource_db_path,
        repository,
        digest,
    )
}
