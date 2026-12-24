//! Requiring storage for preparation.

use super::*;

pub(super) fn require_preparation_storage(
    main_root: &Path,
    paths: &[PathBuf],
) -> Result<(), PreparationError> {
    preparation_storage_with(
        paths,
        crate::verification::removable_volume_unavailable_reason,
        |path| crate::disk_headroom::available_headroom_at_or_above_for(main_root, path),
    )
}

pub(super) fn ensure_preparation_cache_root_binding(
    binding: Option<&crate::broker::PreparationCacheRootBinding>,
) -> Result<(), PreparationError> {
    if let Some(binding) = binding {
        binding
            .validate()
            .map_err(|error| PreparationError::StorageUnavailable {
                path: binding.path.clone(),
                reason: format!("captured preparation-cache root changed: {error}"),
            })?;
        ensure_preparation_cache_root_identity(&binding.path, binding.identity.as_deref())?;
    }
    Ok(())
}

pub(super) fn require_preparation_storage_with_cache_root(
    main_root: &Path,
    paths: &[PathBuf],
    binding: Option<&crate::broker::PreparationCacheRootBinding>,
) -> Result<(), PreparationError> {
    require_preparation_storage(main_root, paths)?;
    ensure_preparation_cache_root_binding(binding)
}

pub(super) fn is_storage_unavailable(error: &BrokerOpError) -> bool {
    matches!(
        error,
        BrokerOpError::Preparation(PreparationError::StorageUnavailable { .. })
    )
}
