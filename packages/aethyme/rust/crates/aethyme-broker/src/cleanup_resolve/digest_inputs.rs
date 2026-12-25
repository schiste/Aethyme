//! The serialized inputs of the plan and retirement digests.

use super::*;

/// Schema v2's exact digest input is retained to validate archives written by
/// v0.8.37. Do not add fields or reorder this serialization.
#[derive(serde::Serialize)]
pub(super) struct DigestInputV2<'a> {
    pub(super) schema_version: u32,
    pub(super) session_id: i64,
    pub(super) worktree_path: &'a str,
    pub(super) disposition: &'a str,
    pub(super) head: &'a str,
    pub(super) delivery_targets: &'a [String],
    pub(super) unlanded_commits: &'a [String],
    pub(super) staged_patch_sha256: &'a str,
    pub(super) unstaged_patch_sha256: &'a str,
    pub(super) untracked_files: &'a [ArchivedFile],
    pub(super) ignored_paths: &'a [IgnoredPath],
    pub(super) ignored_files: &'a [ArchivedFile],
    pub(super) ignored_policy: &'a IgnoredPolicyProof<'a>,
}

/// Frozen schema-3 digest serialization. Do not reorder or add fields.
#[derive(serde::Serialize)]
pub(super) struct DigestInputV3<'a> {
    pub(super) schema_version: u32,
    pub(super) recovery_archive_schema_version: u32,
    pub(super) max_recovery_bundle_bytes: u64,
    pub(super) session_id: i64,
    pub(super) worktree_path: &'a str,
    pub(super) disposition: &'a str,
    pub(super) head: &'a str,
    pub(super) delivery_targets: &'a [String],
    pub(super) unlanded_commits: &'a [String],
    pub(super) staged_patch_sha256: &'a str,
    pub(super) unstaged_patch_sha256: &'a str,
    pub(super) untracked_files: &'a [ArchivedFile],
    pub(super) ignored_paths: &'a [IgnoredPath],
    pub(super) ignored_files: &'a [ArchivedFile],
    pub(super) ignored_policy: &'a IgnoredPolicyProof<'a>,
}

#[derive(serde::Serialize)]
pub(super) struct DigestInputV4<'a> {
    pub(super) schema_version: u32,
    pub(super) recovery_archive_schema_version: u32,
    pub(super) max_recovery_bundle_bytes: u64,
    pub(super) session_id: i64,
    pub(super) worktree_path: &'a str,
    pub(super) disposition: &'a str,
    pub(super) head: &'a str,
    pub(super) delivery_targets: &'a [String],
    pub(super) unlanded_commits: &'a [String],
    pub(super) staged_patch_sha256: &'a str,
    pub(super) unstaged_patch_sha256: &'a str,
    pub(super) untracked_files: &'a [ArchivedFile],
    pub(super) ignored_paths: &'a [IgnoredPath],
    pub(super) ignored_files: &'a [ArchivedFile],
    pub(super) ignored_policy: &'a IgnoredPolicyProof<'a>,
}

/// V5 binds canonical repository identity, preserved content and checkout
/// identity, while delivery targets, disposition and commit-ancestry results
/// remain the original evidence snapshot in the manifest. Never add those
/// evidence fields here.
#[derive(serde::Serialize)]
pub(super) struct DigestInputV5<'a> {
    pub(super) schema_version: u32,
    pub(super) recovery_archive_schema_version: u32,
    pub(super) max_recovery_bundle_bytes: u64,
    pub(super) session_id: i64,
    pub(super) repository_path: &'a str,
    pub(super) worktree_path: &'a str,
    pub(super) branch_ref: &'a str,
    pub(super) branch_tip: Option<&'a str>,
    pub(super) head: &'a str,
    pub(super) staged_patch_sha256: &'a str,
    pub(super) unstaged_patch_sha256: &'a str,
    pub(super) untracked_files: &'a [ArchivedFile],
    pub(super) ignored_paths: &'a [IgnoredPath],
    pub(super) ignored_files: &'a [ArchivedFile],
    pub(super) ignored_policy: &'a IgnoredPolicyProof<'a>,
}

/// A commit root that must survive checkout removal, and whether the reviewed
/// delivery snapshot already makes that exact object recoverable.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RecoveryRootProof {
    pub ref_name: String,
    pub object_id: String,
    pub available_from_delivery: bool,
}

/// Stable source identity for restarting owned partial staging when only
/// the delivery snapshot has advanced. It intentionally excludes delivery
/// targets and root availability, but binds the source files and root OIDs.
#[derive(serde::Serialize)]
pub(super) struct RetirementContentIdentityInputV1<'a> {
    pub(super) schema_version: u32,
    pub(super) recovery_archive_schema_version: u32,
    pub(super) session_id: i64,
    pub(super) repository_path: &'a str,
    pub(super) worktree_path: &'a str,
    pub(super) target_origin: &'a str,
    pub(super) allow_adopted: bool,
    pub(super) minimum_archive_retention_ms: u64,
    pub(super) owner_witness_sha256: Option<&'a str>,
    pub(super) branch_ref: &'a str,
    pub(super) branch_tip: Option<&'a str>,
    pub(super) checkout_branch_ref: Option<&'a str>,
    pub(super) checkout_branch_tip: Option<&'a str>,
    pub(super) head: &'a str,
    pub(super) staged_patch_bytes: u64,
    pub(super) staged_patch_sha256: &'a str,
    pub(super) unstaged_patch_bytes: u64,
    pub(super) unstaged_patch_sha256: &'a str,
    pub(super) untracked_files: &'a [ArchivedFile],
    pub(super) untracked_bytes: u64,
    pub(super) ignored_paths: &'a [IgnoredPath],
    pub(super) ignored_files: &'a [ArchivedFile],
    pub(super) ignored_bytes: u64,
    pub(super) ignored_policy_sha256: &'a str,
    pub(super) recovery_root_identities: Vec<(&'a str, &'a str)>,
}

#[derive(serde::Serialize)]
pub(super) struct RetirementDigestInputV1<'a> {
    pub(super) content_digest: &'a str,
    pub(super) recovery_archive_schema_version: u32,
    pub(super) minimum_archive_retention_ms: u64,
    pub(super) target_origin: &'a str,
    pub(super) allow_adopted: bool,
    pub(super) owner_witness_sha256: Option<&'a str>,
    pub(super) delivery_targets_sha256: &'a str,
    pub(super) recovery_root_proofs_sha256: &'a str,
}

/// Schema v6 confirmations bind immutable checkout contents and root names,
/// while the captured delivery envelope remains archive evidence that can be
/// refreshed after a forward-only delivery move.
#[derive(serde::Serialize)]
pub(super) struct RetirementDigestInputV2<'a> {
    pub(super) content_digest: &'a str,
    pub(super) recovery_archive_schema_version: u32,
    pub(super) minimum_archive_retention_ms: u64,
    pub(super) target_origin: &'a str,
    pub(super) allow_adopted: bool,
    pub(super) owner_witness_sha256: Option<&'a str>,
    pub(super) checkout_branch_ref: Option<&'a str>,
    pub(super) checkout_branch_tip: Option<&'a str>,
    pub(super) recovery_root_identities: Vec<(&'a str, &'a str)>,
}
