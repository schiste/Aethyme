//! The cache holder and its recovery binding.

use super::*;

/// The fresh record of whoever holds `repository`'s shared cache, other than
/// `session_id`: waiting records are not holders.
pub(super) fn current_cache_holder(
    resource_db_path: &Path,
    repository: &str,
    session_id: i64,
    now_ms: i64,
) -> Option<cache_activity::PreparationCacheActivity> {
    cache_activity::read_current(resource_db_path, Some(repository), None, now_ms)
        .into_iter()
        .find(|record| record.operation.holds_cache() && record.session_id != session_id)
}

pub(super) fn validate_preparation_cache_binding_for_recovery(
    binding: Option<&crate::broker::PreparationCacheRootBinding>,
) -> std::io::Result<()> {
    if let Some(binding) = binding {
        binding.validate().map_err(|error| {
            std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                format!("captured preparation-cache root changed: {error}"),
            )
        })?;
    }
    Ok(())
}
