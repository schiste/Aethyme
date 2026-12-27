//! The first-enrollment plan and its digest.

use super::*;

#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum HookManagerKind {
    Absent,
    AethymeManaged,
    Foreign,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct HookManagerState {
    pub kind: HookManagerKind,
    pub configured_value_sha256: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct EnrollmentRemoteBase {
    pub remote: String,
    pub default_branch_ref: String,
    pub exact_sha: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct EnrollmentLocalRef {
    pub ref_name: String,
    pub exact_sha: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct EnrollmentPreservationRef {
    pub ref_name: String,
    pub target_sha: String,
    pub existing_sha: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct FirstEnrollmentPlan {
    pub schema_version: u32,
    pub remote_base: EnrollmentRemoteBase,
    pub local_default: EnrollmentLocalRef,
    pub integration: EnrollmentLocalRef,
    pub local_ahead_upstream_commits: u64,
    pub local_behind_upstream_commits: u64,
    pub integration_can_rebase_to_upstream: bool,
    pub generated_tree: RepositoryUpgradePlan,
    pub generated_changes: Vec<RepositoryTreeChange>,
    pub planned_paths: Vec<String>,
    pub dirty_paths: Vec<String>,
    pub overlapping_dirty_paths: Vec<String>,
    pub disjoint_dirty_paths: Vec<String>,
    pub live_session_ids: Vec<i64>,
    pub nonterminal_queue_entry_ids: Vec<i64>,
    pub hook_manager: HookManagerState,
    pub shared_activation_present: bool,
    pub shared_activation_sha256: Option<String>,
    pub local_exclude_before_sha256: String,
    pub local_exclude_after_sha256: String,
    pub local_exclude_update_required: bool,
    pub preservation_refs: Vec<EnrollmentPreservationRef>,
    pub safe: bool,
    pub blockers: Vec<String>,
    pub warnings: Vec<String>,
    pub plan_digest: String,
    pub next_action: String,
}

#[derive(Serialize)]
pub(super) struct FirstEnrollmentDigest<'a> {
    pub(super) schema_version: u32,
    pub(super) remote_base: &'a EnrollmentRemoteBase,
    pub(super) local_default: &'a EnrollmentLocalRef,
    pub(super) integration: &'a EnrollmentLocalRef,
    pub(super) local_ahead_upstream_commits: u64,
    pub(super) local_behind_upstream_commits: u64,
    pub(super) integration_can_rebase_to_upstream: bool,
    pub(super) generated_plan_digest: &'a str,
    pub(super) generated_changes: &'a [RepositoryTreeChange],
    pub(super) planned_paths: &'a [String],
    pub(super) dirty_paths: &'a [String],
    pub(super) overlapping_dirty_paths: &'a [String],
    pub(super) disjoint_dirty_paths: &'a [String],
    pub(super) live_session_ids: &'a [i64],
    pub(super) nonterminal_queue_entry_ids: &'a [i64],
    pub(super) hook_manager: &'a HookManagerState,
    pub(super) shared_activation_present: bool,
    pub(super) shared_activation_sha256: &'a Option<String>,
    pub(super) local_exclude_before_sha256: &'a str,
    pub(super) local_exclude_after_sha256: &'a str,
    pub(super) local_exclude_update_required: bool,
    pub(super) preservation_refs: &'a [EnrollmentPreservationRef],
    pub(super) safe: bool,
    pub(super) blockers: &'a [String],
    pub(super) warnings: &'a [String],
}
