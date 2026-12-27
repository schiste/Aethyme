//! Verifying the whole payload of an archive against a plan.

use super::*;

pub(super) fn verify_recovery_archive_payload_for_plan_until(
    repository: &GitRepo,
    root: &Path,
    plan: &CleanupResolvePlan,
    deadline: Option<Instant>,
) -> Result<(), String> {
    let deadline = effective_archive_deadline(deadline);
    check_archive_deadline(deadline, "archive verification")?;
    let bytes = read_recovery_manifest(&root.join(MANIFEST_FILE))?;
    let manifest: StoredManifest = serde_json::from_slice(&bytes)
        .map_err(|error| format!("unreadable {MANIFEST_FILE}: {error}"))?;
    validate_manifest_identity(&manifest)?;
    verify_recovery_archive_tree_until(root, &manifest, deadline)?;
    if manifest.schema_version == RETIREMENT_RECOVERY_ARCHIVE_SCHEMA_VERSION {
        verify_retirement_archive_record_for_manifest(root, &manifest)?;
        let proofs = manifest
            .recovery_root_proofs
            .as_deref()
            .ok_or_else(|| "schema v5 archive is missing its recovery root proofs".to_owned())?;
        validate_root_proof_delivery_availability(repository, &manifest.delivery_targets, proofs)?;
        if proofs != plan.recovery_root_proofs.as_slice() {
            return Err("archive recovery root proofs differ from the reviewed plan".into());
        }
    } else if manifest.schema_version == PINNED_RETIREMENT_RECOVERY_ARCHIVE_SCHEMA_VERSION {
        verify_retirement_archive_record_for_manifest(root, &manifest)?;
        verify_retirement_archive_record_for_content_identity(root, plan)?;
        let proofs = manifest
            .recovery_root_proofs
            .as_deref()
            .ok_or_else(|| "schema v6 archive is missing its recovery root proofs".to_owned())?;
        validate_root_proof_delivery_availability(repository, &manifest.delivery_targets, proofs)?;
        let identities = recovery_root_identities_for_plan_parts(
            &plan.head,
            &plan.branch_ref,
            plan.branch_tip.as_deref(),
            plan.checkout_branch_ref.as_deref(),
            plan.checkout_branch_tip.as_deref(),
        )?;
        validate_root_proof_identities(proofs, &identities)?;
        validate_delivery_prerequisites_remain_current(
            repository,
            &manifest.delivery_targets,
            &plan.delivery_targets,
        )?;
        let bundled_roots = recovery_bundle_roots_from_manifest(&manifest)?
            .into_iter()
            .collect::<std::collections::BTreeSet<_>>();
        for (reference, object_id) in &identities {
            if !recovery_root_is_available(reference, object_id, &bundled_roots, || {
                root_available_from_delivery(repository, object_id, &plan.delivery_targets)
            })? {
                return Err(format!(
                    "schema v6 archive neither currently delivers nor bundles required root {reference} at {object_id}"
                ));
            }
        }
    }
    let mut informational_ignored_directories = false;
    let expected_plan_digest = match manifest.schema_version {
        PREVIOUS_RECOVERY_ARCHIVE_SCHEMA_VERSION => {
            let policy = crate::AutoCleanupPolicy::load(repository.root()).map_err(|reason| {
                format!("cannot verify legacy ignored cleanup policy: {reason}")
            })?;
            let proof = IgnoredPolicyProof {
                strict: policy.strict,
                regenerable: &policy.regenerable,
            };
            let proof_bytes = serde_json::to_vec(&proof)
                .map_err(|error| format!("cannot encode legacy ignored policy: {error}"))?;
            if sha256_hex(&proof_bytes) != plan.ignored_policy_sha256 {
                return Err("legacy archive ignored policy differs from the current plan".into());
            }
            Some(legacy_v2_cleanup_resolve_digest(plan, &proof)?)
        }
        PREVIOUS_BUNDLE_RECOVERY_ARCHIVE_SCHEMA_VERSION => {
            let policy = crate::AutoCleanupPolicy::load(repository.root()).map_err(|reason| {
                format!("cannot verify legacy ignored cleanup policy: {reason}")
            })?;
            let proof = IgnoredPolicyProof {
                strict: policy.strict,
                regenerable: &policy.regenerable,
            };
            let proof_bytes = serde_json::to_vec(&proof)
                .map_err(|error| format!("cannot encode legacy ignored policy: {error}"))?;
            if sha256_hex(&proof_bytes) != plan.ignored_policy_sha256 {
                return Err("legacy archive ignored policy differs from the current plan".into());
            }
            let archived_digest = manifest.plan_digest.as_deref();
            let v4 = legacy_v4_cleanup_resolve_digest(plan, &proof)?;
            if archived_digest == Some(v4.as_str()) {
                informational_ignored_directories = true;
                Some(v4)
            } else {
                Some(legacy_v3_cleanup_resolve_digest(plan, &proof)?)
            }
        }
        RECOVERY_ARCHIVE_SCHEMA_VERSION => {
            informational_ignored_directories = true;
            (manifest.plan_digest.as_deref() == Some(plan.digest.as_str()))
                .then(|| plan.digest.clone())
        }
        RETIREMENT_RECOVERY_ARCHIVE_SCHEMA_VERSION => {
            informational_ignored_directories = true;
            (manifest.plan_digest.as_deref() == Some(plan.digest.as_str()))
                .then(|| plan.digest.clone())
        }
        PINNED_RETIREMENT_RECOVERY_ARCHIVE_SCHEMA_VERSION => {
            informational_ignored_directories = true;
            (manifest.plan_digest.as_deref() == Some(plan.digest.as_str()))
                .then(|| plan.digest.clone())
        }
        _ => None,
    };
    let expected_landing = serde_json::to_value(&plan.landing)
        .map_err(|error| format!("cannot encode reviewed landing verdict: {error}"))?;
    let expected_retirement_record_sha256 = match plan.recovery_archive_schema_version {
        RETIREMENT_RECOVERY_ARCHIVE_SCHEMA_VERSION => {
            Some(retirement_archive_record_sha256(root, plan)?)
        }
        PINNED_RETIREMENT_RECOVERY_ARCHIVE_SCHEMA_VERSION => {
            verify_retirement_archive_record_for_content_identity(root, plan)?;
            let (_, record_bytes) = read_retirement_archive_record(root)?;
            Some(sha256_hex(&record_bytes))
        }
        _ => None,
    };
    let expected_root_proofs_sha256 =
        if plan.recovery_archive_schema_version == RETIREMENT_RECOVERY_ARCHIVE_SCHEMA_VERSION {
            Some(recovery_root_proofs_sha256(&plan.recovery_root_proofs)?)
        } else {
            None
        };
    let expected_delivery_targets_sha256 =
        if plan.recovery_archive_schema_version == RETIREMENT_RECOVERY_ARCHIVE_SCHEMA_VERSION {
            Some(delivery_targets_sha256(&plan.delivery_targets)?)
        } else {
            None
        };
    if expected_plan_digest
        .as_deref()
        .is_none_or(|expected| manifest.plan_digest.as_deref() != Some(expected))
        || (plan.recovery_archive_schema_version == RETIREMENT_RECOVERY_ARCHIVE_SCHEMA_VERSION
            && (manifest.schema_version != RETIREMENT_RECOVERY_ARCHIVE_SCHEMA_VERSION
                || manifest.minimum_archive_retention_ms != plan.minimum_archive_retention_ms
                || manifest.retirement_record_sha256.as_deref()
                    != expected_retirement_record_sha256.as_deref()
                || manifest.checkout_branch_ref != plan.checkout_branch_ref
                || manifest.checkout_branch_tip != plan.checkout_branch_tip
                || manifest.recovery_root_proofs_sha256.as_deref()
                    != expected_root_proofs_sha256.as_deref()
                || manifest.delivery_targets_sha256.as_deref()
                    != expected_delivery_targets_sha256.as_deref()))
        || (plan.recovery_archive_schema_version
            == PINNED_RETIREMENT_RECOVERY_ARCHIVE_SCHEMA_VERSION
            && (manifest.schema_version != PINNED_RETIREMENT_RECOVERY_ARCHIVE_SCHEMA_VERSION
                || manifest.minimum_archive_retention_ms != plan.minimum_archive_retention_ms
                || manifest.retirement_record_sha256.as_deref()
                    != expected_retirement_record_sha256.as_deref()
                || manifest.checkout_branch_ref != plan.checkout_branch_ref
                || manifest.checkout_branch_tip != plan.checkout_branch_tip))
        || manifest.session_id != plan.session_id
        || !same_path(Path::new(&manifest.repository), repository.root())
        || (matches!(
            manifest.schema_version,
            RECOVERY_ARCHIVE_SCHEMA_VERSION
                | RETIREMENT_RECOVERY_ARCHIVE_SCHEMA_VERSION
                | PINNED_RETIREMENT_RECOVERY_ARCHIVE_SCHEMA_VERSION
        ) && !same_path(
            Path::new(&manifest.repository),
            Path::new(&plan.repository_path),
        ))
        || manifest.worktree_path != plan.worktree_path
        || manifest.branch_ref != plan.branch_ref
        || (matches!(
            manifest.schema_version,
            RECOVERY_ARCHIVE_SCHEMA_VERSION
                | RETIREMENT_RECOVERY_ARCHIVE_SCHEMA_VERSION
                | PINNED_RETIREMENT_RECOVERY_ARCHIVE_SCHEMA_VERSION
        ) && manifest.branch_tip != plan.branch_tip)
        || (manifest.schema_version != PINNED_RETIREMENT_RECOVERY_ARCHIVE_SCHEMA_VERSION
            && manifest.disposition != plan.disposition.as_str())
        || manifest.head != plan.head
        || (manifest.schema_version != PINNED_RETIREMENT_RECOVERY_ARCHIVE_SCHEMA_VERSION
            && (manifest.delivery_targets != plan.delivery_targets
                || manifest.unlanded_commits != plan.unlanded_commits))
        || (matches!(
            manifest.schema_version,
            RECOVERY_ARCHIVE_SCHEMA_VERSION | RETIREMENT_RECOVERY_ARCHIVE_SCHEMA_VERSION
        ) && manifest.landing != expected_landing)
        || manifest.staged_patch.bytes != plan.staged_patch_bytes
        || manifest.staged_patch.sha256 != plan.staged_patch_sha256
        || manifest.unstaged_patch.bytes != plan.unstaged_patch_bytes
        || manifest.unstaged_patch.sha256 != plan.unstaged_patch_sha256
        || manifest.untracked_files != plan.untracked_files
        || !manifest.ignored_paths.as_deref().is_some_and(|paths| {
            if informational_ignored_directories {
                authorization_ignored_paths(paths)
                    == authorization_ignored_paths(&plan.ignored_paths)
            } else {
                paths == plan.ignored_paths.as_slice()
            }
        })
        || manifest.ignored_files.as_deref() != Some(plan.ignored_files.as_slice())
        || manifest.ignored_policy_sha256.as_deref() != Some(plan.ignored_policy_sha256.as_str())
    {
        return Err("archive manifest does not match the reviewed resolve plan".into());
    }

    for (name, expected_bytes, expected_sha256) in [
        (
            STAGED_PATCH_FILE,
            plan.staged_patch_bytes,
            plan.staged_patch_sha256.as_str(),
        ),
        (
            UNSTAGED_PATCH_FILE,
            plan.unstaged_patch_bytes,
            plan.unstaged_patch_sha256.as_str(),
        ),
    ] {
        let path = root.join(name);
        let actual = describe_untracked_until(&path, name, deadline)
            .map_err(|error| format!("cannot verify {name}: {error}"))?
            .ok_or_else(|| format!("{name} is not a regular file"))?;
        if actual.bytes != expected_bytes || actual.sha256 != expected_sha256 {
            return Err(format!("{name} differs from the reviewed plan"));
        }
    }
    for (directory, files) in [
        (UNTRACKED_DIRECTORY, plan.untracked_files.as_slice()),
        (IGNORED_DIRECTORY, plan.ignored_files.as_slice()),
    ] {
        for expected in files {
            check_archive_deadline(deadline, "archive payload verification")?;
            let path = root.join(directory).join(&expected.path);
            let actual = describe_untracked_until(&path, &expected.path, deadline)
                .map_err(|error| format!("cannot verify {}: {error}", path.display()))?
                .ok_or_else(|| format!("{} is not a regular file or symlink", path.display()))?;
            if &actual != expected {
                return Err(format!("{} differs from the reviewed plan", path.display()));
            }
        }
    }
    if manifest.bundle.is_some() {
        let bundle = root.join(BUNDLE_FILE);
        let bundle_deadline = recovery_bundle_deadline()?;
        let deadline = deadline.map_or(bundle_deadline, |operation| operation.min(bundle_deadline));
        verify_recovery_bundle(
            repository,
            &bundle,
            &recovery_bundle_roots_from_manifest(&manifest)?,
            deadline,
        )?;
    }
    let expected_readme = restore_readme(plan, manifest.bundle.is_some());
    let readme_path = root.join(README_FILE);
    let readme_metadata = std::fs::symlink_metadata(&readme_path)
        .map_err(|error| format!("cannot inspect {README_FILE}: {error}"))?;
    if readme_metadata.len() != expected_readme.len() as u64 {
        return Err(format!(
            "{README_FILE} differs from the reviewed restore steps"
        ));
    }
    let readme = read_regular_file_no_follow(&readme_path, MAX_RECOVERY_README_BYTES)
        .map_err(|error| format!("cannot safely read {README_FILE}: {error}"))?;
    if readme != expected_readme.as_bytes() {
        return Err(format!(
            "{README_FILE} differs from the reviewed restore steps"
        ));
    }
    Ok(())
}
