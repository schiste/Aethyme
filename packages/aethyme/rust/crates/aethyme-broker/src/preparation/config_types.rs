//! The preparation configuration and its storage plan.

use super::*;

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct PreparationConfig {
    pub schema_version: u32,
    #[serde(default)]
    pub runtimes: Vec<RuntimeProbe>,
    pub steps: Vec<PreparationStep>,
    /// Budget for the repository-shared store. Shared steps receive an 8 GiB
    /// rotation threshold when this section is absent or sets zero.
    #[serde(default)]
    pub shared_cache: Option<SharedCacheBudget>,
    /// Opt-in declared growth bounds for managed preparation outputs. The
    /// profile is intentionally separate from `shared_cache.max_bytes`, which
    /// remains a rotation threshold rather than a write quota.
    #[serde(default)]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub managed_storage: Option<ManagedPreparationStorageProfile>,
}

/// Explicit per-step growth declarations for worktree outputs and the
/// repository-shared preparation cache. Each configured output must match one
/// output already declared by its preparation step.
#[derive(Debug, Clone, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ManagedPreparationStorageProfile {
    pub steps: BTreeMap<String, ManagedPreparationStepStorage>,
}

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ManagedPreparationStepStorage {
    /// Maximum declared growth for each exact path in `PreparationStep.outputs`.
    #[serde(default)]
    pub output_growth_bytes: BTreeMap<String, u64>,
    /// Maximum growth in the digest-specific shared cache for this step.
    /// Required exactly when the step uses `repository_shared`.
    #[serde(default)]
    pub shared_cache_growth_bytes: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct ManagedPreparationStoragePlan {
    pub(super) worktree_root: PathBuf,
    pub(super) steps: Vec<ManagedPreparationStepStoragePlan>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct ManagedPreparationStepStoragePlan {
    pub(super) name: String,
    pub(super) outputs: Vec<ManagedPreparationOutputPlan>,
    pub(super) shared_cache: Option<ManagedPreparationCachePlan>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct ManagedPreparationOutputPlan {
    pub(super) relative_path: PathBuf,
    pub(super) absolute_path: PathBuf,
    pub(super) growth_bytes: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct ManagedPreparationCachePlan {
    pub(super) path: PathBuf,
    pub(super) growth_bytes: u64,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct RuntimeProbe {
    pub name: String,
    pub command: Vec<String>,
}

/// How a step reuses the outputs an earlier session's identical preparation
/// left in the repository's package store (see `preparation_step_snapshot`).
#[derive(Debug, Clone, Copy, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum PreparationRestore {
    /// Every session runs the step. The default.
    #[default]
    None,
    /// Clone the outputs from a snapshot and skip the command. For outputs
    /// that are complete and relocatable.
    Clone,
    /// Clone the outputs from a snapshot, then still run the command over
    /// them. For outputs that embed their own path, which the command's own
    /// frozen install repairs.
    Seed,
}
