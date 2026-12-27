//! Preparation steps and their states.

use super::*;

pub(super) fn default_shared_cache_max_bytes() -> u64 {
    8 * 1024 * 1024 * 1024
}

fn default_cache_policy() -> PreparationCachePolicy {
    PreparationCachePolicy::WorktreeLocal
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct PreparationStep {
    pub name: String,
    pub command: Vec<String>,
    #[serde(default)]
    pub offline_command: Option<Vec<String>>,
    #[serde(default)]
    pub inputs: Vec<String>,
    pub outputs: Vec<String>,
    #[serde(default = "default_cache_policy")]
    pub cache: PreparationCachePolicy,
    /// Explicit package-manager cache paths made available to this step.
    /// Commands must opt in by using the corresponding `AETHYME_PREPARE_*`
    /// variable; package-manager environment variables are never overridden.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub shared_package_caches: Vec<PreparationPackageCache>,
    /// Reuse another session's identical outputs by clone. Needs
    /// `cache = "repository_shared"` and outputs that are whole directories
    /// (a trailing `/`). Omitted from the serialized configuration when
    /// unset, which keeps existing preparation digests.
    #[serde(default, skip_serializing_if = "PreparationRestore::is_none")]
    pub restore: PreparationRestore,
    #[serde(default)]
    pub required_for_hooks: bool,
}

#[derive(Debug, Clone, Copy, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum PreparationState {
    NotConfigured,
    Required,
    Current,
    Stale,
    InProgress,
    /// A record still says `in_progress`, but the host lease its preparer
    /// held for the whole run has been released: nobody is preparing. Like
    /// `failed`, it may be retried.
    Interrupted,
    Failed,
    Invalid,
}

impl PreparationState {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::NotConfigured => "not_configured",
            Self::Required => "required",
            Self::Current => "current",
            Self::Stale => "stale",
            Self::InProgress => "in_progress",
            Self::Interrupted => "interrupted",
            Self::Failed => "failed",
            Self::Invalid => "invalid",
        }
    }
}

/// What an automatic close asks about a session's preparation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PreparationActivity {
    /// No record, or one that says the last preparation ended.
    Idle,
    InProgress,
    /// The declaration cannot be read or does not validate.
    Invalid,
}
