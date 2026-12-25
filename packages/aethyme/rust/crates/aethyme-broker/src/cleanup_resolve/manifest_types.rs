//! What a recovery archive and its record store.

use super::*;

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct RecoveryArchivePrerequisiteRef {
    pub ref_name: String,
    pub object_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct RetirementArchiveRecord {
    pub(super) schema_version: u32,
    pub(super) session_id: i64,
    pub(super) plan_digest: String,
    pub(super) target_origin: String,
    pub(super) allow_adopted: bool,
    pub(super) minimum_archive_retention_ms: u64,
    pub(super) archive_created_at_ms: i64,
    pub(super) content_identity_sha256: String,
    pub(super) owner_witness_sha256: Option<String>,
    pub(super) delivery_targets_sha256: String,
    pub(super) worktree_path: String,
    pub(super) branch_ref: String,
    pub(super) branch_tip: Option<String>,
    pub(super) checkout_branch_ref: Option<String>,
    pub(super) checkout_branch_tip: Option<String>,
    pub(super) recovery_root_proofs_sha256: String,
    pub(super) head: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) delivery_targets: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) prerequisite_refs: Option<Vec<RecoveryArchivePrerequisiteRef>>,
}

#[derive(serde::Serialize)]
pub(super) struct IgnoredPolicyProof<'a> {
    pub(super) strict: bool,
    pub(super) regenerable: &'a [String],
}

#[derive(serde::Serialize)]
pub(super) struct PatchRecord<'a> {
    pub(super) file: &'static str,
    pub(super) bytes: u64,
    pub(super) sha256: &'a str,
}

/// `manifest.json`: everything needed to tell what the archive holds and
/// whether it is intact, without the broker database that produced it.
#[derive(serde::Serialize)]
pub(super) struct RecoveryManifest<'a> {
    pub(super) schema_version: u32,
    pub(super) plan_digest: &'a str,
    pub(super) created_at_ms: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) minimum_archive_retention_ms: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) retirement_record_sha256: Option<&'a str>,
    pub(super) aethyme_version: &'static str,
    pub(super) repository: String,
    pub(super) session_id: i64,
    pub(super) task: Option<&'a str>,
    pub(super) worktree_path: &'a str,
    pub(super) branch_ref: &'a str,
    pub(super) branch_tip: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) checkout_branch_ref: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) checkout_branch_tip: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) recovery_root_proofs_sha256: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) recovery_root_proofs: Option<&'a [RecoveryRootProof]>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) delivery_targets_sha256: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) prerequisite_refs: Option<&'a [RecoveryArchivePrerequisiteRef]>,
    pub(super) disposition: &'a str,
    pub(super) head: &'a str,
    /// Where `head` diverged from the primary checkout, when Git can say.
    pub(super) base: Option<String>,
    pub(super) delivery_targets: &'a [String],
    pub(super) landing: &'a RecoveryLandingAssessment,
    pub(super) bundle: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) bundle_bytes: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) bundle_sha256: Option<&'a str>,
    pub(super) unlanded_commits: &'a [String],
    pub(super) staged_patch: PatchRecord<'a>,
    pub(super) unstaged_patch: PatchRecord<'a>,
    pub(super) untracked_directory: &'static str,
    pub(super) untracked_files: &'a [ArchivedFile],
    pub(super) ignored_directory: &'static str,
    pub(super) ignored_paths: &'a [IgnoredPath],
    pub(super) ignored_files: &'a [ArchivedFile],
    pub(super) ignored_policy_sha256: &'a str,
}

pub(super) struct RecoveryBundleIntegrity {
    pub(super) bytes: u64,
    pub(super) sha256: String,
}
