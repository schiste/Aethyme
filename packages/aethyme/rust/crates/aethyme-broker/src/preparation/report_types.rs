//! Preparation status and reports.

use super::*;

#[derive(Debug, Clone, Serialize)]
pub struct PreparationStatus {
    pub schema_version: u32,
    pub session_id: i64,
    pub state: PreparationState,
    pub expected_digest: Option<String>,
    pub recorded_digest: Option<String>,
    pub source_digest: Option<String>,
    pub recorded_source_digest: Option<String>,
    pub missing_outputs: Vec<String>,
    pub hook_required: bool,
    pub reason: String,
    pub next_action: Option<String>,
    /// Whether `next_action` is `aethyme broker submit prepare` and the
    /// repository's `[authorization] prepare_session_worktrees` grants it, so
    /// an agent may run it without asking. False when there is no action, or
    /// the action is anything else.
    pub authorized_by_policy: bool,
    /// What a running preparation of this session is doing while it holds
    /// the shared cache, from its live activity record; absent when nothing
    /// is running or the holder stopped reporting.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub current_operation: Option<cache_activity::PreparationCacheActivity>,
    /// While this session waits for the shared cache: the holder's session
    /// and what it reports doing; absent otherwise.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub waiting_on: Option<PreparationCacheWaitingOn>,
    /// The repository's background measurement of its shared cache: a
    /// pending request and the last conclusive result, which the next budget
    /// check decides from while it is fresh. Absent when none was queued.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub shared_cache_background_measurement:
        Option<cache_measurement::SharedCacheMeasurementStatus>,
    /// What this session's last recorded preparation used for package
    /// storage: the store path and key components, the runtimes the digest
    /// keyed on, the import the volume supports and the free-space change.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub package_store: Option<package_store::PackageStoreReport>,
    /// The runtime identities and probe outputs this session's last recorded
    /// preparation was keyed on.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub runtimes: Vec<package_store::RuntimeIdentity>,
    /// While a preparation runs or waits for another session's: when to
    /// read this status again, so an agent schedules one read instead of
    /// polling. Absent when nothing is running.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub retry_after_seconds: Option<u64>,
}

#[derive(Debug, Clone, Serialize)]
pub struct PreparationStepResult {
    pub name: String,
    pub exit_code: Option<i32>,
    pub succeeded: bool,
    /// Elapsed wall time for this step, including execution supervision.
    pub duration_ms: u64,
    /// Best effort: the worktree volume's free-space drop during this step.
    /// Other writers on the volume add to it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub volume_bytes_allocated: Option<u64>,
}

#[derive(Debug, Clone, Serialize)]
pub struct PreparationReport {
    pub schema_version: u32,
    pub session_id: i64,
    pub digest: String,
    pub state: PreparationState,
    pub offline: bool,
    pub shared_cache_coordinated: bool,
    /// Wall time spent acquiring the shared cache grant.
    pub shared_cache_wait_ms: u64,
    /// How the shared cache was held; absent when no step shares it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub shared_cache_mode: Option<SharedCacheMode>,
    /// Set when a complete over-budget measurement or a bounded inventory
    /// limit triggers a completed shared-store rotation.
    /// Additive and `None` in the overwhelmingly common case.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub shared_cache_rotation: Option<SharedCacheRotation>,
    /// Each operation run while the shared cache was held (recovery, budget
    /// inventory, rotation drain, steps), with its wall time and item count.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub shared_cache_operations: Vec<cache_activity::PreparationCacheOperationSummary>,
    /// Set when this prepare's budget decision came from a background
    /// measurement, or when it queued one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub shared_cache_background_measurement:
        Option<cache_measurement::SharedCacheBackgroundMeasurementReport>,
    pub steps: Vec<PreparationStepResult>,
    /// Whether the checkout was already prepared for the current key (a
    /// hit, no command ran) and, on a miss, why the key did not match.
    pub cache_outcome: PreparationCacheOutcome,
    /// The package store this preparation used, its key, the import the
    /// volume supports, and the volume's free-space change; absent when no
    /// step shares the cache.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub package_store: Option<package_store::PackageStoreReport>,
    /// The host install slot the steps ran under: the host limit, where it
    /// came from, the wait and the other installs running. Absent when no
    /// step ran or the host resource database is unavailable.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub install_slot: Option<install_cap::InstallSlotReport>,
    pub next_action: String,
}

impl PreparationReport {
    /// The command metric's `preparation` object. It carries what ran while
    /// the shared cache was held, so a long hold is attributed in the metric
    /// row itself: the rotation and its reason, and each operation's time.
    pub(crate) fn metric_details(&self) -> serde_json::Value {
        let mut preparation = serde_json::json!({
            "shared_cache_coordinated": self.shared_cache_coordinated,
            "shared_cache_wait_ms": self.shared_cache_wait_ms,
            "shared_cache_mode": self.shared_cache_mode.map(|mode| mode.as_str()),
            "steps": self.steps,
            "cache_outcome": self.cache_outcome,
        });
        if let Some(slot) = &self.install_slot {
            preparation["install_slot"] = serde_json::json!(slot);
        }
        if let Some(rotation) = &self.shared_cache_rotation {
            preparation["shared_cache_rotation"] = serde_json::json!(rotation);
        }
        if !self.shared_cache_operations.is_empty() {
            preparation["shared_cache_operations"] =
                serde_json::json!(self.shared_cache_operations);
        }
        if let Some(background) = &self.shared_cache_background_measurement {
            preparation["shared_cache_background_measurement"] = serde_json::json!(background);
        }
        if let Some(store) = &self.package_store {
            preparation["package_store"] = serde_json::json!(store);
        }
        serde_json::json!({ "preparation": preparation })
    }
}
