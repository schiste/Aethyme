//! Gate scope manifests and their evaluation.

use super::*;

#[derive(Debug, Clone, serde::Deserialize, serde::Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct SemanticGateScopeContract {
    pub mode: String,
    pub enforced: bool,
    pub frontier_max_depth: usize,
    pub frontier_max_nodes: usize,
    pub result_limit: usize,
}

#[derive(Debug, Clone, serde::Deserialize, serde::Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct GraphIntegrityScopeContract {
    pub authority: crate::GraphAuthority,
    pub enforced: bool,
    pub repository: Option<String>,
    pub policy_sha256: String,
    pub checker_version: String,
}

#[derive(Debug, Clone, serde::Deserialize, serde::Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct GateScopeManifest {
    pub schema_version: u32,
    pub manifest_sha256: String,
    pub gates: Vec<GateScopeDefinition>,
    pub semantic_advice: SemanticGateScopeContract,
    pub graph_integrity: GraphIntegrityScopeContract,
}

#[derive(Debug, Clone, serde::Deserialize, serde::Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct GateScopeSelection {
    pub gate: String,
    pub triggered_by: Option<String>,
    pub reason: String,
}

#[derive(Debug, Clone, serde::Deserialize, serde::Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct GateScopeEvaluation {
    pub schema_version: u32,
    pub manifest_sha256: String,
    pub base_sha: String,
    pub head_sha: String,
    pub changed_paths: Vec<String>,
    pub selected_gates: Vec<GateScopeSelection>,
    pub graph_integrity: GraphIntegrityScopeContract,
    pub semantic_suggestions_enforced: bool,
    pub semantic_suggestions_included: bool,
}

#[derive(Debug, thiserror::Error)]
pub enum GateScopeError {
    #[error("cannot resolve {role} ref {reference:?} to a commit")]
    MissingRef {
        role: &'static str,
        reference: String,
    },
    #[error("exact head {head_sha} has no {path}")]
    MissingConfiguration { head_sha: String, path: String },
    #[error(
        "gate scope manifest schema {actual} is newer or unsupported; this binary reads schema {supported}"
    )]
    UnsupportedManifestSchema { actual: u32, supported: u32 },
    #[error("gate scope manifest digest does not match its normalized contents")]
    ManifestDigestMismatch,
    #[error(transparent)]
    Config(#[from] GateConfigError),
    #[error(transparent)]
    Git(#[from] crate::GitError),
}

pub(super) fn is_false(value: &bool) -> bool {
    !value
}

/// A broker-owned, repository-scoped artifact cache used by one gate.
#[derive(Debug, Clone, serde::Deserialize, serde::Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ManagedGateCache {
    /// Stable logical name. It is never interpreted as a filesystem path.
    pub key: String,
    /// Rotate the cache before a run when its stored bytes exceed this bound.
    pub max_bytes: u64,
}
