//! Which files an archive must hold, with their modes.

use super::*;

fn validate_archived_file_modes(
    label: &str,
    files: &[ArchivedFile],
    schema_version: u32,
) -> Result<(), String> {
    match schema_version {
        LEGACY_RECOVERY_ARCHIVE_SCHEMA_VERSION => {
            if files.iter().any(|file| file.mode.is_some()) {
                return Err(format!(
                    "legacy {label} entries unexpectedly contain file modes"
                ));
            }
        }
        PREVIOUS_RECOVERY_ARCHIVE_SCHEMA_VERSION
        | PREVIOUS_BUNDLE_RECOVERY_ARCHIVE_SCHEMA_VERSION
        | RECOVERY_ARCHIVE_SCHEMA_VERSION
        | RETIREMENT_RECOVERY_ARCHIVE_SCHEMA_VERSION
        | PINNED_RETIREMENT_RECOVERY_ARCHIVE_SCHEMA_VERSION => {
            #[cfg(unix)]
            if files
                .iter()
                .any(|file| !file.symlink && file.mode.is_none())
            {
                return Err(format!(
                    "schema v2/v3/v4/v5/v6 {label} entry is missing its Unix file mode"
                ));
            }
            #[cfg(not(unix))]
            if files.iter().any(|file| file.mode.is_some()) {
                return Err(format!(
                    "schema v2/v3/v4/v5/v6 {label} file modes cannot be verified on this platform"
                ));
            }
        }
        version => return Err(format!("manifest schema {version} is not supported")),
    }
    Ok(())
}

pub(super) fn recovery_archive_expected_files(
    manifest: &StoredManifest,
) -> Result<std::collections::BTreeSet<PathBuf>, String> {
    if manifest.untracked_directory != UNTRACKED_DIRECTORY
        || manifest.staged_patch.file != STAGED_PATCH_FILE
        || manifest.unstaged_patch.file != UNSTAGED_PATCH_FILE
        || !valid_sha256(&manifest.staged_patch.sha256)
        || !valid_sha256(&manifest.unstaged_patch.sha256)
    {
        return Err("manifest names an unexpected archive component".into());
    }
    if manifest
        .bundle
        .as_deref()
        .is_some_and(|bundle| bundle != BUNDLE_FILE)
    {
        return Err("manifest names an unexpected commit bundle".into());
    }
    validate_archived_files("untracked", &manifest.untracked_files)?;

    let ignored_files = match manifest.schema_version {
        LEGACY_RECOVERY_ARCHIVE_SCHEMA_VERSION => {
            validate_archived_file_modes(
                "untracked",
                &manifest.untracked_files,
                manifest.schema_version,
            )?;
            if manifest.ignored_directory.is_some()
                || manifest.ignored_paths.is_some()
                || manifest.ignored_files.is_some()
                || manifest.ignored_policy_sha256.is_some()
                || manifest.plan_digest.is_some()
            {
                return Err("legacy manifest unexpectedly contains ignored archive fields".into());
            }
            &[][..]
        }
        PREVIOUS_RECOVERY_ARCHIVE_SCHEMA_VERSION
        | PREVIOUS_BUNDLE_RECOVERY_ARCHIVE_SCHEMA_VERSION
        | RECOVERY_ARCHIVE_SCHEMA_VERSION
        | RETIREMENT_RECOVERY_ARCHIVE_SCHEMA_VERSION
        | PINNED_RETIREMENT_RECOVERY_ARCHIVE_SCHEMA_VERSION => {
            if manifest.ignored_directory.as_deref() != Some(IGNORED_DIRECTORY) {
                return Err(
                    "schema v2/v3/v4/v5 manifest is missing its ignored directory identity".into(),
                );
            }
            validate_archived_file_modes(
                "untracked",
                &manifest.untracked_files,
                manifest.schema_version,
            )?;
            let files = manifest.ignored_files.as_deref().ok_or_else(|| {
                "schema v2/v3/v4/v5 manifest is missing ignored_files".to_string()
            })?;
            validate_archived_files("ignored", files)?;
            validate_archived_file_modes("ignored", files, manifest.schema_version)?;
            let ignored_paths = manifest.ignored_paths.as_deref().ok_or_else(|| {
                "schema v2/v3/v4/v5 manifest is missing ignored_paths".to_string()
            })?;
            if !manifest
                .ignored_policy_sha256
                .as_deref()
                .is_some_and(valid_sha256)
                || !manifest.plan_digest.as_deref().is_some_and(valid_sha256)
            {
                return Err(
                    "schema v2/v3/v4/v5 manifest has an invalid plan or ignored policy identity"
                        .into(),
                );
            }
            validate_ignored_roots(ignored_paths, files)?;
            files
        }
        version => return Err(format!("manifest schema {version} is not supported")),
    };

    let mut expected = std::collections::BTreeSet::from([
        PathBuf::from(MANIFEST_FILE),
        PathBuf::from(README_FILE),
        PathBuf::from(STAGED_PATCH_FILE),
        PathBuf::from(UNSTAGED_PATCH_FILE),
    ]);
    if manifest.bundle.is_some() {
        expected.insert(PathBuf::from(BUNDLE_FILE));
    }
    if is_retirement_archive_schema(manifest.schema_version) {
        expected.insert(PathBuf::from(RETIREMENT_ARCHIVE_RECORD_FILE));
    }
    expected.extend(
        manifest
            .untracked_files
            .iter()
            .map(|file| PathBuf::from(UNTRACKED_DIRECTORY).join(&file.path)),
    );
    expected.extend(
        ignored_files
            .iter()
            .map(|file| PathBuf::from(IGNORED_DIRECTORY).join(&file.path)),
    );
    Ok(expected)
}

/// Enumerate archive files without following links. Incomplete or unexpectedly
/// large trees stay unowned so retention never assumes their contents away.
pub(super) fn recovery_archive_file_set_until(
    root: &Path,
    deadline: Option<Instant>,
) -> Result<std::collections::BTreeSet<PathBuf>, String> {
    let deadline = effective_archive_deadline(deadline);
    let mut files = std::collections::BTreeSet::new();
    let mut pending = vec![(PathBuf::new(), 0_usize)];
    let mut visited = 0_usize;
    while let Some((relative_dir, depth)) = pending.pop() {
        check_archive_deadline(deadline, "archive inventory")?;
        if depth > MAX_RECOVERY_ARCHIVE_TREE_DEPTH {
            return Err("archive directory depth exceeds the ownership check bound".into());
        }
        let directory = root.join(&relative_dir);
        let entries = std::fs::read_dir(&directory)
            .map_err(|error| format!("cannot read {}: {error}", directory.display()))?;
        for entry in entries {
            check_archive_deadline(deadline, "archive durability scan")?;
            let entry = entry.map_err(|error| format!("cannot read archive entry: {error}"))?;
            visited += 1;
            if visited > MAX_RECOVERY_ARCHIVE_TREE_ENTRIES {
                return Err("archive entry count exceeds the ownership check bound".into());
            }
            let name = entry.file_name();
            let relative = relative_dir.join(name);
            let metadata = std::fs::symlink_metadata(entry.path())
                .map_err(|error| format!("cannot inspect {}: {error}", entry.path().display()))?;
            if metadata.is_dir() {
                pending.push((relative, depth + 1));
            } else if metadata.is_file() || metadata.file_type().is_symlink() {
                files.insert(relative);
            } else {
                return Err(format!(
                    "archive contains a special file: {}",
                    entry.path().display()
                ));
            }
        }
    }
    Ok(files)
}

pub(super) fn verify_recovery_archive_tree(
    root: &Path,
    manifest: &StoredManifest,
) -> Result<(), String> {
    verify_recovery_archive_tree_until(root, manifest, None)
}
