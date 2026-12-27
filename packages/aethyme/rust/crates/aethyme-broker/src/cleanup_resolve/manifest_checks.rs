//! Validating a manifest and the files it lists.

use super::*;

pub(super) fn validate_manifest_identity(manifest: &StoredManifest) -> Result<(), String> {
    match manifest.schema_version {
        LEGACY_RECOVERY_ARCHIVE_SCHEMA_VERSION | PREVIOUS_RECOVERY_ARCHIVE_SCHEMA_VERSION => {
            if manifest.bundle_bytes.is_some() || manifest.bundle_sha256.is_some() {
                return Err("legacy manifest unexpectedly contains bundle integrity fields".into());
            }
        }
        PREVIOUS_BUNDLE_RECOVERY_ARCHIVE_SCHEMA_VERSION
        | RECOVERY_ARCHIVE_SCHEMA_VERSION
        | RETIREMENT_RECOVERY_ARCHIVE_SCHEMA_VERSION
        | PINNED_RETIREMENT_RECOVERY_ARCHIVE_SCHEMA_VERSION => match manifest.bundle.as_deref() {
            Some(_) => {
                let Some(bytes) = manifest.bundle_bytes else {
                    return Err("bundle archive is missing its byte length".into());
                };
                if bytes == 0 || bytes > MAX_RECOVERY_BUNDLE_BYTES {
                    return Err("bundle archive length is outside its supported bound".into());
                }
                if !manifest.bundle_sha256.as_deref().is_some_and(valid_sha256) {
                    return Err("bundle archive is missing a valid SHA-256".into());
                }
            }
            None => {
                if manifest.bundle_bytes.is_some() || manifest.bundle_sha256.is_some() {
                    return Err("bundle archive has integrity fields without a bundle".into());
                }
            }
        },
        version => return Err(format!("manifest schema {version} is not supported")),
    }

    if is_retirement_archive_schema(manifest.schema_version) {
        if manifest
            .minimum_archive_retention_ms
            .is_none_or(|floor| floor < MIN_RECOVERY_ARCHIVE_RETENTION_MS)
        {
            return Err(
                "retirement manifest is missing a valid minimum archive retention floor".into(),
            );
        }
        if !manifest
            .retirement_record_sha256
            .as_deref()
            .is_some_and(valid_sha256)
            || !manifest
                .recovery_root_proofs_sha256
                .as_deref()
                .is_some_and(valid_sha256)
            || manifest.recovery_root_proofs.is_none()
            || !manifest
                .delivery_targets_sha256
                .as_deref()
                .is_some_and(valid_sha256)
        {
            return Err(
                "retirement manifest is missing its retirement or root-proof identity".into(),
            );
        }
        if manifest
            .checkout_branch_ref
            .as_deref()
            .is_some_and(|branch| !branch.starts_with("refs/heads/"))
            || manifest
                .checkout_branch_tip
                .as_deref()
                .is_some_and(|tip| !valid_git_object_id(tip) || tip != manifest.head)
            || manifest.checkout_branch_ref.is_some() != manifest.checkout_branch_tip.is_some()
        {
            return Err("retirement manifest has an invalid checked-out branch identity".into());
        }
        let delivery_hash = delivery_targets_sha256(&manifest.delivery_targets)?;
        if Some(delivery_hash.as_str()) != manifest.delivery_targets_sha256.as_deref() {
            return Err(
                "retirement delivery target roots do not match their recorded identity".into(),
            );
        }
        let identities = recovery_root_identities_for_plan_parts(
            &manifest.head,
            &manifest.branch_ref,
            manifest.branch_tip.as_deref(),
            manifest.checkout_branch_ref.as_deref(),
            manifest.checkout_branch_tip.as_deref(),
        )?;
        let proofs = manifest
            .recovery_root_proofs
            .as_deref()
            .ok_or_else(|| "retirement archive is missing its recovery root proofs".to_owned())?;
        validate_root_proof_identities(proofs, &identities)?;
        let root_proofs_hash = recovery_root_proofs_sha256(proofs)?;
        if Some(root_proofs_hash.as_str()) != manifest.recovery_root_proofs_sha256.as_deref() {
            return Err(
                "retirement manifest root proof does not match its branch identities".into(),
            );
        }
        if manifest.schema_version == PINNED_RETIREMENT_RECOVERY_ARCHIVE_SCHEMA_VERSION {
            let plan_digest = manifest
                .plan_digest
                .as_deref()
                .ok_or_else(|| "schema v6 manifest is missing its plan digest".to_owned())?;
            let expected = recovery_archive_prerequisite_refs(
                manifest.session_id,
                plan_digest,
                &manifest.delivery_targets,
            )?;
            if manifest.prerequisite_refs.as_deref() != Some(expected.as_slice()) {
                return Err("schema v6 manifest prerequisite refs do not match its captured delivery snapshot".into());
            }
        } else if manifest.prerequisite_refs.is_some() {
            return Err("schema v5 manifest unexpectedly contains prerequisite refs".into());
        }
    } else if manifest.minimum_archive_retention_ms.is_some()
        || manifest.retirement_record_sha256.is_some()
        || manifest.checkout_branch_ref.is_some()
        || manifest.checkout_branch_tip.is_some()
        || manifest.recovery_root_proofs_sha256.is_some()
        || manifest.recovery_root_proofs.is_some()
        || manifest.delivery_targets_sha256.is_some()
        || manifest.prerequisite_refs.is_some()
    {
        return Err("only retirement archives may declare retirement metadata".into());
    }

    if manifest.session_id <= 0
        || manifest.created_at_ms < 0
        || manifest.aethyme_version.is_empty()
        || manifest.worktree_path.is_empty()
        || !Path::new(&manifest.worktree_path).is_absolute()
        || manifest.branch_ref.is_empty()
        || manifest
            .branch_tip
            .as_deref()
            .is_some_and(|tip| !valid_git_object_id(tip))
        || !(matches!(
            manifest.disposition.as_str(),
            "dirty" | "pending_commits" | "unproven_provenance"
        ) || (matches!(
            manifest.schema_version,
            RECOVERY_ARCHIVE_SCHEMA_VERSION
                | RETIREMENT_RECOVERY_ARCHIVE_SCHEMA_VERSION
                | PINNED_RETIREMENT_RECOVERY_ARCHIVE_SCHEMA_VERSION
        ) && manifest.disposition == "eligible"))
        || !valid_git_object_id(&manifest.head)
        || manifest
            .base
            .as_deref()
            .is_some_and(|base| !valid_git_object_id(base))
        || manifest
            .task
            .as_deref()
            .is_some_and(|task| task.contains('\0'))
        || manifest.landing.is_null()
        || (matches!(
            manifest.schema_version,
            RECOVERY_ARCHIVE_SCHEMA_VERSION
                | RETIREMENT_RECOVERY_ARCHIVE_SCHEMA_VERSION
                | PINNED_RETIREMENT_RECOVERY_ARCHIVE_SCHEMA_VERSION
        ) && !matches!(
            manifest
                .landing
                .get("state")
                .and_then(serde_json::Value::as_str),
            Some("landed" | "not_landed" | "not_evaluated_for_recovery")
        ))
        || !manifest
            .delivery_targets
            .iter()
            .all(|target| valid_git_object_id(target))
        || !manifest
            .unlanded_commits
            .iter()
            .all(|commit| valid_git_object_id(commit))
        || (if is_retirement_archive_schema(manifest.schema_version) {
            manifest.bundle.is_some() == recovery_bundle_roots_from_manifest(manifest)?.is_empty()
        } else {
            manifest.bundle.is_some() == manifest.unlanded_commits.is_empty()
        })
    {
        return Err("manifest has an incomplete or malformed archive identity".into());
    }
    Ok(())
}

pub(super) fn validate_archived_files(label: &str, files: &[ArchivedFile]) -> Result<(), String> {
    let mut previous: Option<&str> = None;
    for file in files {
        if !is_contained_relative(&file.path) {
            return Err(format!(
                "{label} path {:?} is not a contained relative path",
                file.path
            ));
        }
        if previous.is_some_and(|previous| previous >= file.path.as_str()) {
            return Err(format!("{label} paths are not unique and sorted"));
        }
        if previous.is_some_and(|previous| {
            file.path
                .strip_prefix(previous)
                .is_some_and(|suffix| suffix.starts_with('/'))
        }) {
            return Err(format!("{label} paths overlap as parent and child"));
        }
        if !valid_sha256(&file.sha256)
            || (file.symlink && (file.bytes != 0 || file.mode.is_some()))
            || file.mode.is_some_and(|mode| mode & !0o7777 != 0)
        {
            return Err(format!(
                "{label} entry {:?} has an invalid identity",
                file.path
            ));
        }
        previous = Some(&file.path);
    }
    Ok(())
}

/// The ignored roots are sorted and unique, and their preserved files are
/// exactly `files`.
pub(super) fn validate_ignored_roots(
    roots: &[IgnoredPath],
    files: &[ArchivedFile],
) -> Result<(), String> {
    let mut previous: Option<&str> = None;
    let mut preserved = Vec::new();
    for path in roots {
        let trimmed = path.path.trim_end_matches('/');
        if !is_contained_relative(trimmed)
            || previous.is_some_and(|previous| previous >= path.path.as_str())
        {
            return Err("schema v2/v3/v4/v5 ignored roots are invalid or unsorted".into());
        }
        if path.classification == IgnoredPathClassification::PreservedFile {
            if path.path.ends_with('/') {
                return Err("schema v2/v3/v4/v5 preserved ignored path is a directory".into());
            }
            preserved.push(path.path.as_str());
        }
        previous = Some(&path.path);
    }
    if preserved.len() != files.len()
        || preserved
            .iter()
            .zip(files)
            .any(|(path, file)| *path != file.path)
    {
        return Err("schema v2/v3 ignored classifications do not match ignored_files".into());
    }
    Ok(())
}

/// Whether a plan's file lists satisfy what the archive's own verification
/// requires of its manifest.
pub(super) fn validate_planned_files(
    untracked: &[ArchivedFile],
    ignored_roots: &[IgnoredPath],
    ignored: &[ArchivedFile],
) -> Result<(), String> {
    validate_archived_files("untracked", untracked)?;
    validate_archived_files("ignored", ignored)?;
    validate_ignored_roots(ignored_roots, ignored)
}
