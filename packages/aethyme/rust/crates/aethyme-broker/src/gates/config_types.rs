//! A gate's definition and configuration errors.

use super::*;

#[derive(Debug, thiserror::Error)]
pub enum GateConfigError {
    #[error("no gates config at {0} (create it to define gates)")]
    Missing(PathBuf),
    #[error("gates.toml: {0}")]
    Parse(String),
    /// Two format twins, or a YAML file outside the strict subset (#1223).
    #[error("{0}")]
    Config(Box<aethyme_config::ConfigSourceError>),
    #[error("gate {gate:?}: invalid trigger glob {glob:?}: {message}")]
    BadGlob {
        gate: String,
        glob: String,
        message: String,
    },
    #[error("gate {gate:?}: invalid host resource profile: {message}")]
    BadResources { gate: String, message: String },
    #[error("gate {gate:?}: invalid timeout_seconds: {message}")]
    BadTimeout { gate: String, message: String },
}

/// One configured gate, with its compiled trigger set.
#[derive(Debug, Clone)]
pub struct Gate {
    pub name: String,
    pub command: String,
    pub content_gate_v1: bool,
    /// Run only when explicitly requested or when all gates are run.
    pub explicit_only: bool,
    pub cost: i64,
    pub triggers: Vec<String>,
    pub cache: bool,
    /// Optional native execution deadline. Absence preserves the historical
    /// unbounded behavior and is surfaced by the advisory gate doctor.
    pub timeout_seconds: Option<u64>,
    pub resources: Vec<crate::HostResourceRequirement>,
    pub resource_ttl_seconds: u64,
    /// Maximum time to wait for a contended host resource bundle. Zero
    /// preserves the historical fail-fast behavior.
    pub resource_wait_seconds: u64,
    /// Load-admission threshold (1-minute load average per logical CPU).
    /// See [`crate::gate_admission`] for which gates are admitted by load.
    pub max_load_per_cpu: Option<f64>,
    pub managed_cache: Option<ManagedGateCache>,
    pub definition_hash: String,
    pub(super) matcher: Option<GlobSet>,
}

/// Redacted, portable gate definition for selection and routing consumers.
/// The executable command is deliberately excluded; its opaque definition
/// hash still lets consumers detect drift from the broker's execution policy.
#[derive(Debug, Clone, serde::Deserialize, serde::Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct GateScopeDefinition {
    pub name: String,
    #[serde(default, skip_serializing_if = "is_false")]
    pub explicit_only: bool,
    pub cost: i64,
    pub triggers: Vec<String>,
    pub cache: bool,
    #[serde(default)]
    pub timeout_seconds: Option<u64>,
    pub resources: Vec<crate::HostResourceRequirement>,
    pub resource_ttl_seconds: u64,
    pub resource_wait_seconds: u64,
    pub managed_cache: Option<ManagedGateCache>,
    pub execution_definition_hash: String,
}
