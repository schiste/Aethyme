//! What a gate probe reports.

use super::*;

#[derive(Debug, Clone, serde::Serialize, PartialEq, Eq)]
pub struct GateProbeWorktree {
    pub exact_head: String,
    pub detached: bool,
    pub clean_before: bool,
    pub configuration_source: String,
    pub result_cache: String,
    pub dependency_preparation: String,
}

#[derive(Debug, Clone, serde::Serialize, PartialEq, Eq)]
pub struct GateProbeOutcome {
    pub gate: String,
    pub status: crate::GateStatus,
    pub failure_class: Option<crate::GateFailureClass>,
    pub exit_code: Option<i64>,
    pub duration_ms: Option<i64>,
    pub definition_hash: String,
    pub acquired_declared_resources: bool,
}

#[derive(Debug, Clone, Default, serde::Serialize, PartialEq, Eq)]
pub struct GateProbeMutations {
    pub tracked: Vec<String>,
    pub untracked: Vec<String>,
    pub ignored: Vec<String>,
}

#[derive(Debug, thiserror::Error)]
pub enum GateDoctorError {
    #[error(transparent)]
    Git(#[from] crate::GitError),
    #[error(transparent)]
    Config(#[from] crate::GateConfigError),
    #[error("cannot inspect gates at exact HEAD {head}: {message}")]
    InvalidPolicy { head: String, message: String },
    #[error("gate probe failed: {0}")]
    Probe(String),
}

#[derive(Debug, Clone, Copy, serde::Serialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "snake_case")]
pub enum GateDiagnosticSeverity {
    Notice,
    Warning,
}

#[derive(Debug, Clone, Copy, serde::Serialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "snake_case")]
pub enum GateDiagnosticConfidence {
    Low,
    Medium,
    High,
}

#[derive(Debug, Clone, serde::Serialize, PartialEq, Eq)]
pub struct GateDiagnostic {
    pub id: GateDiagnosticId,
    pub gate: Option<String>,
    pub severity: GateDiagnosticSeverity,
    pub confidence: GateDiagnosticConfidence,
    pub summary: String,
    pub evidence: Vec<String>,
    pub remediation: String,
}
