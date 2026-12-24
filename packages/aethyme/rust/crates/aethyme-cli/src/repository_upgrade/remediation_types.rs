//! Readiness remediation actions and plan.

use super::*;

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "snake_case")]
pub enum ReadinessRemediationActionKind {
    BrokerConfiguration,
    RuntimeIgnoreBlock,
    AgentContext,
    GatesDraft,
    ManagedBlockUpdate,
    GeneratedVersionMigration,
    ExperienceStatusProjection,
}

impl ReadinessRemediationActionKind {
    pub(super) fn as_str(self) -> &'static str {
        match self {
            Self::BrokerConfiguration => "broker-configuration",
            Self::RuntimeIgnoreBlock => "runtime-ignore-block",
            Self::AgentContext => "agent-context",
            Self::GatesDraft => "gates-draft",
            Self::ManagedBlockUpdate => "managed-block-update",
            Self::GeneratedVersionMigration => "generated-version-migration",
            Self::ExperienceStatusProjection => "experience-status-projection",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ReadinessRemediationAction {
    pub id: String,
    pub kind: ReadinessRemediationActionKind,
    pub summary: String,
    pub paths: Vec<String>,
    pub review_required: bool,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct ReadinessRemediationTreeChange {
    pub path: String,
    pub action: RepositoryTreeAction,
    pub before_sha256: Option<String>,
    pub after_sha256: Option<String>,
    pub before_mode: Option<String>,
    pub after_mode: Option<String>,
    pub ownership: RepositoryPathOwnership,
    pub requires_resolution: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct ReadinessRemediationPlan {
    pub schema_version: u32,
    pub source_head: String,
    pub repository_mode: RepositoryMode,
    pub repository_schema: u32,
    pub target_schema: u32,
    pub managed_state_digest: String,
    pub examined_paths: Vec<String>,
    pub planned_write_set: Vec<String>,
    pub changes: Vec<ReadinessRemediationTreeChange>,
    pub customizations: Vec<RepositoryCustomization>,
    pub required_resolutions: Vec<RepositoryResolution>,
    pub dirty_overlapping_paths: Vec<String>,
    pub dirty_disjoint_paths: Vec<String>,
    pub live_sessions: Vec<UpgradeActiveSessionPrecondition>,
    pub relevant_leases: Vec<UpgradeRelevantLease>,
    pub actions: Vec<ReadinessRemediationAction>,
    pub warnings: Vec<String>,
    pub blockers: Vec<String>,
    pub diff_sha256: String,
    pub safe: bool,
    pub applied: bool,
    pub plan_sha256: String,
    pub next_action: String,
}

pub(crate) struct BuiltReadinessRemediationPlan {
    pub(crate) report: ReadinessRemediationPlan,
    pub(crate) remediation_diff: String,
    pub(super) transaction_plan: RepositoryUpgradePlan,
    pub(super) proposed_outputs: Vec<ProposedOutput>,
}
