//! What the broker remembers about probes and inventories.

use super::*;

/// Broker metadata key for the last preparation's unverified runtime probes.
pub(super) const UNVERIFIED_RUNTIME_PROBES_KEY: &str = "preparation.runtime_probe_unverified";

/// The runtime probes the last preparation could not verify.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub(crate) struct UnverifiedRuntimeProbes {
    pub(crate) session_id: i64,
    pub(crate) runtimes: Vec<UnverifiedRuntimeProbe>,
    pub(crate) at_ms: i64,
}

/// One unverified runtime probe and why.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub(crate) struct UnverifiedRuntimeProbe {
    pub(crate) name: String,
    pub(crate) reason: String,
}

/// Broker metadata key for the last unstable runtime-probe observation.
pub(super) const UNSTABLE_RUNTIME_PROBES_KEY: &str = "preparation.runtime_probe_unstable";

/// Runtimes whose probe output changed while their executable did not.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub(crate) struct UnstableRuntimeProbes {
    pub(crate) runtimes: Vec<String>,
    pub(crate) at_ms: i64,
}

/// Broker metadata key for the last package-store volume observation.
pub(super) const PACKAGE_STORE_VOLUME_KEY: &str = "preparation.package_store_volume";

/// Whether the last preparation's package store was on another volume.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub(crate) struct PackageStoreVolumeRecord {
    pub(crate) other_volume: bool,
    pub(crate) store: PathBuf,
    pub(crate) at_ms: i64,
}

/// Broker metadata key counting consecutive inconclusive budget inventories.
pub(super) const SHARED_CACHE_INVENTORY_INCONCLUSIVE_KEY: &str =
    "preparation.shared_cache_inventory_inconclusive";

/// `broker status` advises once this many budget checks in a row could not
/// decide.
pub(crate) const SHARED_CACHE_INVENTORY_INCONCLUSIVE_ADVICE_AFTER: u64 = 3;

/// Consecutive budget inventories that stopped at a limit under budget.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub(crate) struct SharedCacheInventoryInconclusive {
    pub(crate) consecutive: u64,
    pub(crate) last_at_ms: i64,
    pub(crate) outcome: String,
    pub(crate) entries_seen: u64,
    pub(crate) bytes_seen: u64,
    pub(crate) elapsed_ms: u64,
    /// What the background measurement queued by these checks last did:
    /// settled the question, or why it could not.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) background_measurement: Option<String>,
}

/// What a waiting preparation waits on.
#[derive(Debug, Clone, Serialize)]
pub struct PreparationCacheWaitingOn {
    pub session_id: i64,
    pub holder_pid: u32,
    pub current_operation: cache_activity::PreparationCacheActivity,
}
