//! Verifying a stored record against what it must cover.

use super::*;

pub(super) fn read_retirement_archive_record(
    root: &Path,
) -> Result<(RetirementArchiveRecord, Vec<u8>), String> {
    let path = root.join(RETIREMENT_ARCHIVE_RECORD_FILE);
    let bytes = read_regular_file_no_follow(&path, MAX_RETIREMENT_ARCHIVE_RECORD_BYTES)
        .map_err(|error| format!("cannot safely read retirement record: {error}"))?;
    let record: RetirementArchiveRecord = serde_json::from_slice(&bytes)
        .map_err(|error| format!("unreadable retirement record: {error}"))?;
    validate_retirement_archive_record_fields(&record)?;
    Ok((record, bytes))
}

pub(super) fn verify_retirement_archive_record_for_plan(
    root: &Path,
    plan: &CleanupResolvePlan,
) -> Result<(), String> {
    let (actual, _) = read_retirement_archive_record(root)?;
    let expected = retirement_archive_record_for_plan(plan, actual.archive_created_at_ms)?;
    if actual != expected {
        return Err("retirement record does not match the reviewed plan".into());
    }
    Ok(())
}

pub(super) fn verify_retirement_archive_record_for_content_identity(
    root: &Path,
    plan: &CleanupResolvePlan,
) -> Result<(), String> {
    let (actual, _) = read_retirement_archive_record(root)?;
    let mut expected = retirement_archive_record_for_plan(plan, actual.archive_created_at_ms)?;
    let mut actual = actual;
    // A target may advance while a verified incomplete staging directory is
    // waiting for its next attempt. Its delivery envelope must be rebuilt, but
    // the archive directory is ours to restart only if its source identity is
    // unchanged. The refreshed delivery vectors remain covered by the normal
    // exact-plan confirmation below before any source mutation.
    actual.plan_digest.clear();
    expected.plan_digest.clear();
    actual.delivery_targets_sha256.clear();
    expected.delivery_targets_sha256.clear();
    actual.recovery_root_proofs_sha256.clear();
    expected.recovery_root_proofs_sha256.clear();
    if plan.recovery_archive_schema_version == PINNED_RETIREMENT_RECOVERY_ARCHIVE_SCHEMA_VERSION {
        actual.delivery_targets = None;
        expected.delivery_targets = None;
        actual.prerequisite_refs = None;
        expected.prerequisite_refs = None;
    }
    if actual != expected {
        return Err(
            "retirement staging record does not match the current source content identity".into(),
        );
    }
    Ok(())
}

pub(super) fn verify_retirement_archive_record_for_manifest(
    root: &Path,
    manifest: &StoredManifest,
) -> Result<(), String> {
    let (record, bytes) = read_retirement_archive_record(root)?;
    let record_sha256 = sha256_hex(&bytes);
    if Some(record_sha256.as_str()) != manifest.retirement_record_sha256.as_deref()
        || Some(record.session_id) != Some(manifest.session_id)
        || Some(record.plan_digest.as_str()) != manifest.plan_digest.as_deref()
        || Some(record.minimum_archive_retention_ms) != manifest.minimum_archive_retention_ms
        || record.archive_created_at_ms != manifest.created_at_ms
        || record.worktree_path != manifest.worktree_path
        || record.branch_ref != manifest.branch_ref
        || record.branch_tip != manifest.branch_tip
        || record.checkout_branch_ref != manifest.checkout_branch_ref
        || record.checkout_branch_tip != manifest.checkout_branch_tip
        || Some(record.recovery_root_proofs_sha256.as_str())
            != manifest.recovery_root_proofs_sha256.as_deref()
        || Some(record.delivery_targets_sha256.as_str())
            != manifest.delivery_targets_sha256.as_deref()
        || record.head != manifest.head
        || record.prerequisite_refs.as_deref() != manifest.prerequisite_refs.as_deref()
        || record
            .delivery_targets
            .as_deref()
            .is_some_and(|targets| targets != manifest.delivery_targets)
        || (manifest.schema_version == RETIREMENT_RECOVERY_ARCHIVE_SCHEMA_VERSION
            && record.schema_version != RETIREMENT_ARCHIVE_RECORD_SCHEMA_VERSION)
        || (manifest.schema_version == PINNED_RETIREMENT_RECOVERY_ARCHIVE_SCHEMA_VERSION
            && record.schema_version != PINNED_RETIREMENT_ARCHIVE_RECORD_SCHEMA_VERSION)
    {
        return Err("retirement record does not match its archive manifest".into());
    }
    Ok(())
}
