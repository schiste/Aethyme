//! What the gate doctor reports.

use super::*;

#[derive(Debug, Clone, Copy, serde::Serialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "snake_case")]
pub enum GateDiagnosticId {
    MissingTimeout,
    InvalidTimeout,
    UnknownRetentionField,
    InvalidRetentionConfig,
    NoCheapGate,
    NoFullGate,
    TriggerMatchesNoTrackedPath,
    ExpensiveBroadTrigger,
    UncoveredSourceArea,
    MissingResourceIsolation,
    OriginlessCoordinationKey,
    FixedResourceIdentifier,
    SharedWritableCache,
    MainCheckoutAssumption,
    MissingFailureClassificationEvidence,
    InconsistentFailureClassification,
    DuplicateGate,
    NestedVerificationSlot,
    VerificationSlotUnavailable,
    ProbeMutatesTracked,
    ProbeCreatesUntracked,
    ProbeCreatesIgnored,
}

#[derive(Debug, Clone, serde::Serialize, PartialEq, Eq)]
pub struct GateDoctorGate {
    pub name: String,
    pub cost: i64,
    pub timeout_seconds: Option<u64>,
    pub trigger_count: usize,
    pub matched_tracked_paths: usize,
    pub matched_source_paths: usize,
    pub repository_coverage_percent: u8,
    pub execution_definition_hash: String,
}

#[derive(Debug, Clone, serde::Serialize, PartialEq, Eq)]
pub struct GateDoctorReport {
    pub schema_version: u32,
    pub advisory_only: bool,
    pub source_head: String,
    pub tracked_file_count: usize,
    pub source_file_count: usize,
    pub gates: Vec<GateDoctorGate>,
    pub findings: Vec<GateDiagnostic>,
    pub maintainer_history_state: String,
    pub maintainer_history_reason: Option<String>,
    pub maintainer_advisories: Vec<crate::MaintainerRecommendation>,
    pub probe: Option<GateProbeReport>,
}

#[derive(Debug, Clone, serde::Serialize, PartialEq, Eq)]
pub struct GateProbeReport {
    pub schema_version: u32,
    pub selected_gates: Vec<String>,
    pub worktree: GateProbeWorktree,
    pub outcomes: Vec<GateProbeOutcome>,
    pub mutations: GateProbeMutations,
    pub passed: bool,
}
