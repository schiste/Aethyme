//! Creating a record and validating its fields.

use super::*;

pub(super) fn retirement_archive_record_sha256(
    root: &Path,
    plan: &CleanupResolvePlan,
) -> Result<String, String> {
    verify_retirement_archive_record_for_plan(root, plan)?;
    let (_, bytes) = read_retirement_archive_record(root)?;
    Ok(sha256_hex(&bytes))
}

pub(super) fn create_retirement_archive_record(
    root: &Path,
    plan: &CleanupResolvePlan,
) -> Result<(), String> {
    let bytes = retirement_archive_record_bytes(plan, now_ms())?;
    create_new_archive_file(root, RETIREMENT_ARCHIVE_RECORD_FILE, &bytes).map(|_| ())
}

pub(super) fn validate_retirement_archive_record_fields(
    record: &RetirementArchiveRecord,
) -> Result<(), String> {
    if !matches!(
        record.schema_version,
        RETIREMENT_ARCHIVE_RECORD_SCHEMA_VERSION | PINNED_RETIREMENT_ARCHIVE_RECORD_SCHEMA_VERSION
    ) || record.session_id <= 0
        || !valid_sha256(&record.plan_digest)
        || !matches!(record.target_origin.as_str(), "spawned" | "adopted")
        || (record.target_origin == "adopted" && !record.allow_adopted)
        || record.minimum_archive_retention_ms < MIN_RECOVERY_ARCHIVE_RETENTION_MS
        || record.archive_created_at_ms < 0
        || !valid_sha256(&record.content_identity_sha256)
        || record
            .owner_witness_sha256
            .as_deref()
            .is_some_and(|value| !valid_sha256(value))
        || record.worktree_path.is_empty()
        || !Path::new(&record.worktree_path).is_absolute()
        || !record.branch_ref.starts_with("refs/heads/")
        || record
            .branch_tip
            .as_deref()
            .is_some_and(|tip| !valid_git_object_id(tip))
        || record
            .checkout_branch_ref
            .as_deref()
            .is_some_and(|branch| !branch.starts_with("refs/heads/") || branch == "HEAD")
        || record
            .checkout_branch_tip
            .as_deref()
            .is_some_and(|tip| !valid_git_object_id(tip) || tip != record.head)
        || record.checkout_branch_ref.is_some() != record.checkout_branch_tip.is_some()
        || !valid_sha256(&record.delivery_targets_sha256)
        || !valid_sha256(&record.recovery_root_proofs_sha256)
        || !valid_git_object_id(&record.head)
        || (record.schema_version == RETIREMENT_ARCHIVE_RECORD_SCHEMA_VERSION
            && (record.delivery_targets.is_some() || record.prerequisite_refs.is_some()))
        || (record.schema_version == PINNED_RETIREMENT_ARCHIVE_RECORD_SCHEMA_VERSION
            && validate_retirement_record_prerequisites(record).is_err())
    {
        return Err("retirement record is incomplete or malformed".into());
    }
    Ok(())
}

fn validate_retirement_record_prerequisites(
    record: &RetirementArchiveRecord,
) -> Result<(), String> {
    let targets = record.delivery_targets.as_deref().ok_or_else(|| {
        "schema v6 retirement record is missing captured delivery targets".to_owned()
    })?;
    if !targets.iter().all(|target| valid_git_object_id(target))
        || delivery_targets_sha256(targets)? != record.delivery_targets_sha256
    {
        return Err("schema v6 retirement record delivery targets are malformed".into());
    }
    let expected =
        recovery_archive_prerequisite_refs(record.session_id, &record.plan_digest, targets)?;
    if record.prerequisite_refs.as_deref() != Some(expected.as_slice()) {
        return Err(
            "schema v6 retirement record prerequisite refs do not match its delivery snapshot"
                .into(),
        );
    }
    Ok(())
}
