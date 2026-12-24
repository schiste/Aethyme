//! The upgrade plan, its digest and recovery report.

use super::*;

#[derive(Debug, Clone, Serialize)]
pub struct RepositoryUpgradePlan {
    pub schema_version: u32,
    pub mode: RepositoryMode,
    pub from_schema: u32,
    pub to_schema: u32,
    pub repository_head: String,
    pub existing_managed_state_digest: String,
    pub compatibility: CompatibilityDecision,
    pub active_sessions: Vec<UpgradeActiveSessionPrecondition>,
    pub dirty_paths: Vec<String>,
    pub overlapping_dirty_paths: Vec<String>,
    pub disjoint_dirty_paths: Vec<String>,
    pub relevant_leases: Vec<UpgradeRelevantLease>,
    pub shared_policy_or_gate_migration: bool,
    pub warnings: Vec<String>,
    pub migrations: Vec<String>,
    pub changes: Vec<RepositoryTreeChange>,
    pub customizations: Vec<RepositoryCustomization>,
    pub resolution_choices: Vec<RepositoryResolution>,
    pub planned_paths: Vec<String>,
    pub examined_paths: Vec<String>,
    pub diff_sha256: String,
    pub applied: bool,
    pub safe: bool,
    pub blockers: Vec<String>,
    pub plan_digest: String,
    pub next_action: String,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct UpgradeActiveSessionPrecondition {
    pub session_id: i64,
    pub status: aethyme_broker::SessionStatus,
    pub repository_schema: Option<u32>,
    pub deployment_state_digest: Option<String>,
    pub aethyme_version: Option<String>,
    pub gate_definition_digest: Option<String>,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct UpgradeRelevantLease {
    pub lease_id: i64,
    pub session_id: i64,
    pub path: String,
    pub kind: aethyme_broker::LeaseKind,
    pub expires_at: Option<i64>,
    pub overlapping_planned_paths: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct RepositoryUpgradeRecovery {
    pub schema_version: u32,
    pub plan_digest: String,
    pub recovered: bool,
    pub restored_paths: Vec<String>,
    pub next_action: String,
}

#[derive(Serialize)]
pub(super) struct PlanDigest<'a> {
    pub(super) schema_version: u32,
    pub(super) mode: RepositoryMode,
    pub(super) from_schema: u32,
    pub(super) to_schema: u32,
    pub(super) repository_head: &'a str,
    pub(super) existing_managed_state_digest: &'a str,
    pub(super) compatibility: &'a CompatibilityDecision,
    pub(super) active_sessions: &'a [UpgradeActiveSessionPrecondition],
    pub(super) dirty_paths: &'a [String],
    pub(super) overlapping_dirty_paths: &'a [String],
    pub(super) disjoint_dirty_paths: &'a [String],
    pub(super) relevant_leases: &'a [UpgradeRelevantLease],
    pub(super) shared_policy_or_gate_migration: bool,
    pub(super) warnings: &'a [String],
    pub(super) migrations: &'a [String],
    pub(super) changes: &'a [RepositoryTreeChange],
    pub(super) customizations: &'a [RepositoryCustomization],
    pub(super) resolution_choices: &'a [RepositoryResolution],
    pub(super) planned_paths: &'a [String],
    pub(super) examined_paths: &'a [String],
    pub(super) diff_sha256: &'a str,
    pub(super) safe: bool,
    pub(super) blockers: &'a [String],
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum RepositoryPlanIntent {
    SchemaUpgrade,
    ReadinessRemediation,
}

pub(crate) struct BuiltUpgradePlan {
    pub(crate) report: RepositoryUpgradePlan,
    pub(crate) migration_diff: String,
    pub(crate) proposed_outputs: Vec<ProposedOutput>,
}
