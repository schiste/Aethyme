//! What the trust record holds and what the trust commands report.

use serde::{Deserialize, Serialize};

use super::{GatePolicy, environment};

/// One approved policy digest.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct TrustedPolicy {
    pub policy_sha256: String,
    pub trusted_at_ms: i64,
    /// `interactive`, `test_escape`, `grandfathered` or `quick_test`.
    pub source: String,
}

/// One policy source a human is asked to approve.
#[derive(Debug, Clone, Serialize)]
pub struct PolicySource {
    /// `checkout` (the files at `--repo`) or `integration_tip`.
    pub source: &'static str,
    pub trusted: bool,
    #[serde(flatten)]
    pub policy: GatePolicy,
    /// What approving an `environments:` source records.
    #[serde(skip)]
    pub units: Vec<environment::Unit>,
}

/// `aethyme broker advanced trust status`.
#[derive(Debug, Clone, Serialize)]
pub struct GateTrustStatus {
    pub schema_version: u32,
    pub repository: String,
    pub record_path: String,
    /// Every source that runs commands is trusted.
    pub trusted: bool,
    pub sources: Vec<PolicySource>,
    pub trusted_policies: Vec<TrustedPolicy>,
    pub next_action: Option<String>,
}

/// `aethyme broker advanced trust`.
#[derive(Debug, Clone, Serialize)]
pub struct GateTrustReport {
    pub schema_version: u32,
    pub repository: String,
    pub record_path: String,
    pub source: String,
    /// Sources recorded by this call; empty when everything was already
    /// trusted or nothing runs commands.
    pub recorded: Vec<String>,
    pub sources: Vec<PolicySource>,
}
