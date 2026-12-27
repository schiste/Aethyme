//! Verifying the tree of an archive against a plan.

use super::*;

pub(super) fn verify_recovery_archive_tree_until(
    root: &Path,
    manifest: &StoredManifest,
    deadline: Option<Instant>,
) -> Result<(), String> {
    let deadline = effective_archive_deadline(deadline);
    check_archive_deadline(deadline, "archive verification")?;
    validate_manifest_identity(manifest)?;
    let expected = recovery_archive_expected_files(manifest)?;
    let actual = recovery_archive_file_set_until(root, deadline)?;
    if actual != expected {
        let unexpected = actual.difference(&expected).next();
        let missing = expected.difference(&actual).next();
        return Err(match (unexpected, missing) {
            (Some(path), _) => format!("archive contains an unlisted file: {}", path.display()),
            (_, Some(path)) => format!("archive is missing a listed file: {}", path.display()),
            _ => "archive file inventory does not match its manifest".into(),
        });
    }
    for path in [
        MANIFEST_FILE,
        README_FILE,
        STAGED_PATCH_FILE,
        UNSTAGED_PATCH_FILE,
    ]
    .into_iter()
    .chain(manifest.bundle.as_deref())
    {
        check_archive_deadline(deadline, "archive verification")?;
        let path = root.join(path);
        let metadata = std::fs::symlink_metadata(&path)
            .map_err(|error| format!("cannot inspect {}: {error}", path.display()))?;
        if !metadata.is_file() || metadata.file_type().is_symlink() {
            return Err(format!(
                "archive component is not a regular file: {}",
                path.display()
            ));
        }
    }
    for (name, expected_bytes) in [
        (STAGED_PATCH_FILE, manifest.staged_patch.bytes),
        (UNSTAGED_PATCH_FILE, manifest.unstaged_patch.bytes),
    ] {
        let path = root.join(name);
        let metadata = std::fs::symlink_metadata(&path)
            .map_err(|error| format!("cannot inspect {}: {error}", path.display()))?;
        if metadata.len() != expected_bytes {
            return Err(format!(
                "{name} byte length does not match its manifest entry"
            ));
        }
    }
    for (directory, files) in [
        (UNTRACKED_DIRECTORY, manifest.untracked_files.as_slice()),
        (
            IGNORED_DIRECTORY,
            manifest.ignored_files.as_deref().unwrap_or_default(),
        ),
    ] {
        for file in files {
            check_archive_deadline(deadline, "archive payload verification")?;
            let path = root.join(directory).join(&file.path);
            let metadata = std::fs::symlink_metadata(&path)
                .map_err(|error| format!("cannot inspect {}: {error}", path.display()))?;
            if metadata.file_type().is_symlink() != file.symlink
                || (!file.symlink && !metadata.is_file())
            {
                return Err(format!(
                    "archive entry {} has a different file type than its manifest",
                    path.display()
                ));
            }
            if !file.symlink && metadata.len() != file.bytes {
                return Err(format!(
                    "archive entry {} has a different byte length than its manifest",
                    path.display()
                ));
            }
            if !file.symlink
                && matches!(
                    manifest.schema_version,
                    PREVIOUS_RECOVERY_ARCHIVE_SCHEMA_VERSION
                        | PREVIOUS_BUNDLE_RECOVERY_ARCHIVE_SCHEMA_VERSION
                        | RECOVERY_ARCHIVE_SCHEMA_VERSION
                        | RETIREMENT_RECOVERY_ARCHIVE_SCHEMA_VERSION
                        | PINNED_RETIREMENT_RECOVERY_ARCHIVE_SCHEMA_VERSION
                )
                && permission_mode(&metadata) != file.mode
            {
                return Err(format!(
                    "archive entry {} has a different file mode than its manifest",
                    path.display()
                ));
            }
        }
    }
    if matches!(
        manifest.schema_version,
        PREVIOUS_BUNDLE_RECOVERY_ARCHIVE_SCHEMA_VERSION
            | RECOVERY_ARCHIVE_SCHEMA_VERSION
            | RETIREMENT_RECOVERY_ARCHIVE_SCHEMA_VERSION
            | PINNED_RETIREMENT_RECOVERY_ARCHIVE_SCHEMA_VERSION
    ) && let Some(bundle) = manifest.bundle.as_deref()
    {
        let path = root.join(bundle);
        let (bytes, sha256) =
            hash_regular_file_no_follow_until(&path, MAX_RECOVERY_BUNDLE_BYTES, deadline)
                .map_err(|error| format!("cannot verify {BUNDLE_FILE} integrity: {error}"))?;
        if Some(bytes) != manifest.bundle_bytes
            || Some(sha256.as_str()) != manifest.bundle_sha256.as_deref()
        {
            return Err(format!(
                "{BUNDLE_FILE} differs from its manifest integrity record"
            ));
        }
    }
    Ok(())
}

/// Verify that the archive still contains the exact reviewed plan. Called
/// after writing and again under the lifecycle claim immediately before the
/// worktree is removed.
pub(crate) fn verify_recovery_archive_for_plan(
    repository: &GitRepo,
    root: &Path,
    plan: &CleanupResolvePlan,
) -> Result<(), String> {
    let root_metadata = std::fs::symlink_metadata(root)
        .map_err(|error| format!("cannot inspect archive directory: {error}"))?;
    if !root_metadata.is_dir() || root_metadata.file_type().is_symlink() {
        return Err("archive path is not a real directory".into());
    }
    if root
        .extension()
        .is_some_and(|extension| extension == "partial")
    {
        return Err("archive is incomplete".into());
    }
    if !root
        .parent()
        .is_some_and(|parent| same_path(parent, &plan.archive_root))
    {
        return Err("archive is outside the reviewed archive root".into());
    }
    verify_recovery_archive_payload_for_plan_until(
        repository,
        root,
        plan,
        effective_archive_deadline(None),
    )?;
    if plan.recovery_archive_schema_version == PINNED_RETIREMENT_RECOVERY_ARCHIVE_SCHEMA_VERSION {
        let manifest_bytes = read_recovery_manifest(&root.join(MANIFEST_FILE))?;
        let manifest: StoredManifest = serde_json::from_slice(&manifest_bytes)
            .map_err(|error| format!("unreadable {MANIFEST_FILE}: {error}"))?;
        let refs = manifest
            .prerequisite_refs
            .as_deref()
            .ok_or_else(|| "schema v6 archive is missing its prerequisite refs".to_owned())?;
        verify_recovery_prerequisite_refs_installed(repository, refs, recovery_bundle_deadline()?)?;
    }
    Ok(())
}
