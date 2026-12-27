//! Prerequisite refs and the payload check of an archive.

use super::*;

pub(super) fn install_recovery_prerequisite_refs_in_archive(
    repository: &GitRepo,
    root: &Path,
    deadline: Instant,
) -> Result<(), String> {
    let manifest_bytes = read_recovery_manifest(&root.join(MANIFEST_FILE))?;
    let manifest: StoredManifest = serde_json::from_slice(&manifest_bytes)
        .map_err(|error| format!("unreadable {MANIFEST_FILE}: {error}"))?;
    validate_manifest_identity(&manifest)?;
    if manifest.schema_version != PINNED_RETIREMENT_RECOVERY_ARCHIVE_SCHEMA_VERSION {
        return Ok(());
    }
    let refs = manifest
        .prerequisite_refs
        .as_deref()
        .ok_or_else(|| "schema v6 archive is missing its prerequisite refs".to_owned())?;
    ensure_recovery_prerequisite_refs_installed(repository, refs, deadline)?;
    verify_recovery_prerequisite_refs_installed(repository, refs, deadline)
}

pub(super) fn require_no_recovery_prerequisite_refs_for_partial(
    repository: &GitRepo,
    root: &Path,
    deadline: Instant,
) -> Result<(), String> {
    let (record, _) = read_retirement_archive_record(root)?;
    if record.schema_version != PINNED_RETIREMENT_ARCHIVE_RECORD_SCHEMA_VERSION {
        return Err("partial archive is not a schema v6 retirement record".into());
    }
    let refs = record
        .prerequisite_refs
        .as_deref()
        .ok_or_else(|| "partial archive has no prerequisite-ref identity".to_owned())?;
    if !list_recovery_prerequisite_refs(repository, refs, deadline)?.is_empty() {
        return Err("one or more prerequisite refs already exist".into());
    }
    Ok(())
}

/// Verify archive payload and manifest against a plan without imposing a
/// final archive path. The writer uses this only for its owned `.partial`
/// directory; the final removal path uses the stricter wrapper above.
pub(super) fn verify_recovery_archive_payload_for_plan(
    repository: &GitRepo,
    root: &Path,
    plan: &CleanupResolvePlan,
) -> Result<(), String> {
    verify_recovery_archive_payload_for_plan_until(
        repository,
        root,
        plan,
        effective_archive_deadline(None),
    )
}
