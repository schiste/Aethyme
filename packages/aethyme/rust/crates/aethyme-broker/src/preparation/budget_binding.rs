//! The budget for a resource database and binding.

#[cfg(test)]
use super::*;

#[cfg(test)]
pub(super) fn shared_cache_budget_at_with_resource_db(
    budget: Option<&SharedCacheBudget>,
    cache_root: &Path,
    resource_db_path: &Path,
    repository: &str,
    digest: &str,
) -> Result<Option<SharedCacheRotation>, PreparationError> {
    shared_cache_budget_at_with_resource_db_and_identity(
        budget,
        cache_root,
        resource_db_path,
        repository,
        digest,
        None,
    )
}

#[cfg(test)]
pub(super) fn shared_cache_budget_at_with_resource_db_and_identity(
    budget: Option<&SharedCacheBudget>,
    cache_root: &Path,
    resource_db_path: &Path,
    repository: &str,
    digest: &str,
    expected_root_identity: Option<&[u8]>,
) -> Result<Option<SharedCacheRotation>, PreparationError> {
    shared_cache_budget_at_with_resource_db_and_identity_and_binding(
        budget,
        cache_root,
        resource_db_path,
        repository,
        digest,
        expected_root_identity,
        None,
    )
}

#[cfg(test)]
fn shared_cache_budget_at_with_resource_db_and_identity_and_binding(
    budget: Option<&SharedCacheBudget>,
    cache_root: &Path,
    resource_db_path: &Path,
    repository: &str,
    digest: &str,
    expected_root_identity: Option<&[u8]>,
    root_binding: Option<&crate::broker::PreparationCacheRootBinding>,
) -> Result<Option<SharedCacheRotation>, PreparationError> {
    shared_cache_budget_at_with_guard(
        budget,
        cache_root,
        resource_db_path,
        repository,
        digest,
        expected_root_identity,
        root_binding,
        &mut |_| Ok(()),
    )
}
