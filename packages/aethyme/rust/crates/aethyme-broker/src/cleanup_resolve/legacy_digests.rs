//! Plan digests of earlier schema versions.

use super::*;

pub(super) fn legacy_v2_cleanup_resolve_digest(
    plan: &CleanupResolvePlan,
    ignored_policy: &IgnoredPolicyProof<'_>,
) -> Result<String, String> {
    if plan.schema_version != CLEANUP_RESOLVE_SCHEMA_VERSION {
        return Err("cannot compare a legacy archive against an unsupported resolve plan".into());
    }
    let digest_input = DigestInputV2 {
        schema_version: LEGACY_CLEANUP_RESOLVE_SCHEMA_VERSION,
        session_id: plan.session_id,
        worktree_path: &plan.worktree_path,
        disposition: plan.disposition.as_str(),
        head: &plan.head,
        delivery_targets: &plan.delivery_targets,
        unlanded_commits: &plan.unlanded_commits,
        staged_patch_sha256: &plan.staged_patch_sha256,
        unstaged_patch_sha256: &plan.unstaged_patch_sha256,
        untracked_files: &plan.untracked_files,
        ignored_paths: &plan.ignored_paths,
        ignored_files: &plan.ignored_files,
        ignored_policy,
    };
    let serialized = serde_json::to_vec(&digest_input)
        .map_err(|error| format!("cannot encode legacy plan digest: {error}"))?;
    let mut hasher = Sha256::new();
    hasher.update(b"aethyme-cleanup-resolve-v2\0");
    hasher.update(serialized);
    Ok(format!("{:x}", hasher.finalize()))
}

/// Frozen schema-v3 digest serialization. Retain its exact domain and field order.
pub(super) fn legacy_v3_cleanup_resolve_digest(
    plan: &CleanupResolvePlan,
    ignored_policy: &IgnoredPolicyProof<'_>,
) -> Result<String, String> {
    let input = DigestInputV3 {
        schema_version: LEGACY_CLEANUP_RESOLVE_SCHEMA_VERSION,
        recovery_archive_schema_version: PREVIOUS_BUNDLE_RECOVERY_ARCHIVE_SCHEMA_VERSION,
        max_recovery_bundle_bytes: 1_073_741_824,
        session_id: plan.session_id,
        worktree_path: &plan.worktree_path,
        disposition: plan.disposition.as_str(),
        head: &plan.head,
        delivery_targets: &plan.delivery_targets,
        unlanded_commits: &plan.unlanded_commits,
        staged_patch_sha256: &plan.staged_patch_sha256,
        unstaged_patch_sha256: &plan.unstaged_patch_sha256,
        untracked_files: &plan.untracked_files,
        ignored_paths: &plan.ignored_paths,
        ignored_files: &plan.ignored_files,
        ignored_policy,
    };
    let serialized = serde_json::to_vec(&input)
        .map_err(|error| format!("cannot encode legacy v3 plan digest: {error}"))?;
    let mut hasher = Sha256::new();
    hasher.update(b"aethyme-cleanup-resolve-v3\0");
    hasher.update(serialized);
    Ok(format!("{:x}", hasher.finalize()))
}

/// Frozen schema-v4 digest serialization used by some schema-v3 archives.
/// Keep its evidence snapshot and field order exact.
pub(super) fn legacy_v4_cleanup_resolve_digest(
    plan: &CleanupResolvePlan,
    ignored_policy: &IgnoredPolicyProof<'_>,
) -> Result<String, String> {
    let bound_ignored_paths = authorization_ignored_paths(&plan.ignored_paths);
    let input = DigestInputV4 {
        schema_version: LEGACY_CLEANUP_RESOLVE_SCHEMA_VERSION,
        recovery_archive_schema_version: PREVIOUS_BUNDLE_RECOVERY_ARCHIVE_SCHEMA_VERSION,
        max_recovery_bundle_bytes: 1_073_741_824,
        session_id: plan.session_id,
        worktree_path: &plan.worktree_path,
        disposition: plan.disposition.as_str(),
        head: &plan.head,
        delivery_targets: &plan.delivery_targets,
        unlanded_commits: &plan.unlanded_commits,
        staged_patch_sha256: &plan.staged_patch_sha256,
        unstaged_patch_sha256: &plan.unstaged_patch_sha256,
        untracked_files: &plan.untracked_files,
        ignored_paths: &bound_ignored_paths,
        ignored_files: &plan.ignored_files,
        ignored_policy,
    };
    let serialized = serde_json::to_vec(&input)
        .map_err(|error| format!("cannot encode legacy v4 plan digest: {error}"))?;
    let mut hasher = Sha256::new();
    hasher.update(b"aethyme-cleanup-resolve-v4\0");
    hasher.update(serialized);
    Ok(format!("{:x}", hasher.finalize()))
}
