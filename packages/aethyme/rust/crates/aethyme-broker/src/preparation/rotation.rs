//! The shared cache rotation and root binding.

use super::*;

/// What a rotation did, for the report and the event.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct SharedCacheRotation {
    pub key: String,
    pub budget_bytes: u64,
    /// Exact logical size of the old store when its inventory completed.
    /// Null means the scan stopped at a reported time or entry limit.
    pub bytes_before: Option<u64>,
    /// Logical bytes observed so far; equals bytes_before for a complete scan.
    pub observed_bytes_lower_bound: u64,
    pub bytes_after: u64,
    /// True after the old store is fully removed. Incomplete recovery returns
    /// a storage refusal and leaves the durable debt for the next sweep.
    pub removed: bool,
    /// Whether the pre-rotation logical-size inventory completed.
    pub inventory_complete: bool,
    pub rotation_reason: SharedCacheRotationReason,
}

#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum SharedCacheRotationReason {
    /// A complete inventory found more logical bytes than the configured budget.
    BudgetExceeded,
    /// The bounded inventory elapsed-time limit was reached.
    InventoryTimeLimit,
    /// The bounded inventory entry-count limit was reached.
    InventoryEntryLimit,
}

pub(super) fn preparation_cache_root_binding_for_broker(
    broker: &Broker,
) -> Result<crate::broker::PreparationCacheRootBinding, PreparationError> {
    let context = broker.storage_context();
    let fallback = context
        .preparation_cache_root_override
        .clone()
        .unwrap_or_else(|| PathBuf::from("preparation-cache"));
    context
        .preparation_cache_root_binding()
        .map_err(|error| PreparationError::StorageUnavailable {
            path: fallback.clone(),
            reason: format!("captured preparation-cache root is unavailable: {error}"),
        })?
        .ok_or_else(|| PreparationError::StorageUnavailable {
            path: fallback,
            reason: "the broker's captured host resource database path is unavailable".into(),
        })
}

/// Resolve the default cache root for tests of legacy/default configuration.
#[cfg(test)]
pub(crate) fn preparation_cache_root() -> Result<PathBuf, PreparationError> {
    let db = crate::default_host_resource_db_path()?;
    let parent = db
        .parent()
        .ok_or_else(|| invalid_config("host state has no parent directory"))?;
    Ok(parent.join("preparation-cache"))
}
