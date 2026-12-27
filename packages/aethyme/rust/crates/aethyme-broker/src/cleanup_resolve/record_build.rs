//! Building the retirement archive record of a plan.

use super::*;

pub(super) fn known_recovery_archive_payload_bytes(
    plan: &CleanupResolvePlan,
) -> Result<u64, String> {
    let mut total = 0_u64;
    add_archive_size(&mut total, plan.staged_patch_bytes, STAGED_PATCH_FILE)?;
    add_archive_size(&mut total, plan.unstaged_patch_bytes, UNSTAGED_PATCH_FILE)?;
    if recovery_bundle_required(plan) {
        add_archive_size(&mut total, MAX_RECOVERY_BUNDLE_BYTES, BUNDLE_FILE)?;
    }

    let worktree = Path::new(&plan.worktree_path);
    for file in plan.untracked_files.iter().chain(&plan.ignored_files) {
        let bytes = if file.symlink {
            let path = worktree.join(&file.path);
            let target = std::fs::read_link(&path)
                .map_err(|error| format!("cannot measure archived link {}: {error}", file.path))?;
            u64::try_from(target.as_os_str().as_encoded_bytes().len())
                .map_err(|_| format!("archived link target is too large: {}", file.path))?
        } else {
            file.bytes
        };
        add_archive_size(&mut total, bytes, &file.path)?;
    }

    // The manifest reader's limit is the conservative upper bound reserved
    // for its encoded contents. The generated README has a smaller fixed cap.
    add_archive_size(&mut total, MAX_RECOVERY_MANIFEST_BYTES, MANIFEST_FILE)?;
    add_archive_size(&mut total, MAX_RECOVERY_README_BYTES, README_FILE)?;
    Ok(total)
}

pub(super) fn retirement_content_identity_sha256(
    plan: &CleanupResolvePlan,
) -> Result<String, String> {
    let minimum_archive_retention_ms = plan
        .minimum_archive_retention_ms
        .ok_or_else(|| "retirement plan has no immutable archive retention floor".to_owned())?;
    let allow_adopted = plan
        .retirement_allow_adopted
        .ok_or_else(|| "retirement plan has no explicit adopted-origin mode".to_owned())?;
    let authorization_ignored_paths = authorization_ignored_paths(&plan.ignored_paths);
    let mut recovery_root_identities = plan
        .recovery_root_proofs
        .iter()
        .map(|proof| (proof.ref_name.as_str(), proof.object_id.as_str()))
        .collect::<Vec<_>>();
    recovery_root_identities.sort_unstable();
    recovery_root_identities.dedup();
    let input = RetirementContentIdentityInputV1 {
        schema_version: CLEANUP_RESOLVE_SCHEMA_VERSION,
        recovery_archive_schema_version: plan.recovery_archive_schema_version,
        session_id: plan.session_id,
        repository_path: &plan.repository_path,
        worktree_path: &plan.worktree_path,
        target_origin: plan.target_origin.as_str(),
        allow_adopted,
        minimum_archive_retention_ms,
        owner_witness_sha256: plan.retirement_witness_sha256.as_deref(),
        branch_ref: &plan.branch_ref,
        branch_tip: plan.branch_tip.as_deref(),
        checkout_branch_ref: plan.checkout_branch_ref.as_deref(),
        checkout_branch_tip: plan.checkout_branch_tip.as_deref(),
        head: &plan.head,
        staged_patch_bytes: plan.staged_patch_bytes,
        staged_patch_sha256: &plan.staged_patch_sha256,
        unstaged_patch_bytes: plan.unstaged_patch_bytes,
        unstaged_patch_sha256: &plan.unstaged_patch_sha256,
        untracked_files: &plan.untracked_files,
        untracked_bytes: plan.untracked_bytes,
        ignored_paths: &authorization_ignored_paths,
        ignored_files: &plan.ignored_files,
        ignored_bytes: plan.ignored_bytes,
        ignored_policy_sha256: &plan.ignored_policy_sha256,
        recovery_root_identities,
    };
    let bytes = serde_json::to_vec(&input)
        .map_err(|error| format!("cannot encode retirement content identity: {error}"))?;
    let mut hasher = Sha256::new();
    hasher.update(b"aethyme-cleanup-retirement-content-v1\0");
    hasher.update(bytes);
    Ok(format!("{:x}", hasher.finalize()))
}

pub(super) fn retirement_archive_record_for_plan(
    plan: &CleanupResolvePlan,
    archive_created_at_ms: i64,
) -> Result<RetirementArchiveRecord, String> {
    let minimum_archive_retention_ms = plan
        .minimum_archive_retention_ms
        .ok_or_else(|| "retirement plan has no immutable archive retention floor".to_owned())?;
    let allow_adopted = plan
        .retirement_allow_adopted
        .ok_or_else(|| "retirement plan has no explicit adopted-origin mode".to_owned())?;
    let is_pinned_retirement =
        plan.recovery_archive_schema_version == PINNED_RETIREMENT_RECOVERY_ARCHIVE_SCHEMA_VERSION;
    let record = RetirementArchiveRecord {
        schema_version: if is_pinned_retirement {
            PINNED_RETIREMENT_ARCHIVE_RECORD_SCHEMA_VERSION
        } else {
            RETIREMENT_ARCHIVE_RECORD_SCHEMA_VERSION
        },
        session_id: plan.session_id,
        plan_digest: plan.digest.clone(),
        target_origin: plan.target_origin.as_str().to_owned(),
        allow_adopted,
        minimum_archive_retention_ms,
        archive_created_at_ms,
        content_identity_sha256: retirement_content_identity_sha256(plan)?,
        owner_witness_sha256: plan.retirement_witness_sha256.clone(),
        delivery_targets_sha256: delivery_targets_sha256(&plan.delivery_targets)?,
        worktree_path: plan.worktree_path.clone(),
        branch_ref: plan.branch_ref.clone(),
        branch_tip: plan.branch_tip.clone(),
        checkout_branch_ref: plan.checkout_branch_ref.clone(),
        checkout_branch_tip: plan.checkout_branch_tip.clone(),
        recovery_root_proofs_sha256: recovery_root_proofs_sha256(&plan.recovery_root_proofs)?,
        head: plan.head.clone(),
        delivery_targets: is_pinned_retirement.then(|| plan.delivery_targets.clone()),
        prerequisite_refs: is_pinned_retirement
            .then(|| {
                recovery_archive_prerequisite_refs(
                    plan.session_id,
                    &plan.digest,
                    &plan.delivery_targets,
                )
            })
            .transpose()?,
    };
    validate_retirement_archive_record_fields(&record)?;
    Ok(record)
}

pub(super) fn retirement_archive_record_bytes(
    plan: &CleanupResolvePlan,
    archive_created_at_ms: i64,
) -> Result<Vec<u8>, String> {
    let record = retirement_archive_record_for_plan(plan, archive_created_at_ms)?;
    serde_json::to_vec(&record).map_err(|error| format!("cannot encode retirement record: {error}"))
}
