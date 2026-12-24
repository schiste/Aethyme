//! Prepare and check the database paths.

use super::*;

pub(super) fn prepare_paths(
    repo_root: &Path,
    requested_db_path: &Path,
) -> Result<DbPaths, BrokerError> {
    prepare_paths_with_policy(repo_root, requested_db_path, false, true)
}

pub(super) fn prepare_paths_for_explicit_recovery(
    repo_root: &Path,
    requested_db_path: &Path,
) -> Result<DbPaths, BrokerError> {
    prepare_paths_with_policy(repo_root, requested_db_path, true, false)
}

fn prepare_paths_with_policy(
    repo_root: &Path,
    requested_db_path: &Path,
    allow_marker_recovery_prefix: bool,
    allow_parent_creation: bool,
) -> Result<DbPaths, BrokerError> {
    let logical_path = absolute_path(requested_db_path)?;
    let filename = logical_path
        .file_name()
        .ok_or_else(|| refusal("broker database path has no filename"))?;
    let requested_parent = logical_path
        .parent()
        .ok_or_else(|| refusal("broker database path has no parent"))?;

    match fs::symlink_metadata(requested_parent) {
        Ok(metadata) if metadata.file_type().is_symlink() => {
            return Err(refusal("broker database parent is a symlink"));
        }
        Ok(metadata) if !metadata.is_dir() => {
            return Err(refusal("broker database parent is not a directory"));
        }
        Ok(_) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound && allow_parent_creation => {
            create_default_parent(repo_root, requested_parent)?;
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Err(refusal(
                "explicit repository binding recovery requires an existing database parent",
            ));
        }
        Err(source) => return Err(io_error(requested_parent, source)),
    }

    let parent_path =
        fs::canonicalize(requested_parent).map_err(|source| io_error(requested_parent, source))?;
    let (parent_file, parent_identity) = open_verified_parent(&parent_path, None)?;
    drop(parent_file);
    let final_path = parent_path.join(filename);
    let stage_path = sibling_path(&parent_path, filename, ".fresh-stage");
    let lock_path = sibling_path(&parent_path, filename, ".bootstrap.lock");
    Ok(DbPaths {
        logical_path,
        final_path: final_path.clone(),
        stage_path,
        lock_path,
        parent_path,
        parent_identity,
        binding_scope: if allow_marker_recovery_prefix {
            super::super::repository_identity::RepositoryBindingScope::capture_for_explicit_recovery(
                repo_root,
                &final_path,
            )?
        } else {
            super::super::repository_identity::RepositoryBindingScope::capture(
                repo_root,
                &final_path,
            )?
        },
    })
}

fn create_default_parent(repo_root: &Path, requested_parent: &Path) -> Result<(), BrokerError> {
    let canonical_root =
        fs::canonicalize(repo_root).map_err(|source| io_error(repo_root, source))?;
    if requested_parent
        .file_name()
        .is_none_or(|name| name != ".aethyme")
    {
        return Err(refusal(
            "an absent broker database override parent is not created automatically",
        ));
    }
    let parent_of_parent = requested_parent
        .parent()
        .ok_or_else(|| refusal("broker database parent has no repository parent"))?;
    let canonical_parent =
        fs::canonicalize(parent_of_parent).map_err(|source| io_error(parent_of_parent, source))?;
    if canonical_parent != canonical_root {
        return Err(refusal(
            "only the repository's direct .aethyme directory may be created",
        ));
    }
    let (root_file, root_identity) = open_verified_parent(&canonical_root, None)?;
    drop(root_file);

    let mut builder = DirBuilder::new();
    builder.mode(0o700);
    match builder.create(requested_parent) {
        Ok(()) => {}
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
        Err(source) => return Err(io_error(requested_parent, source)),
    }
    let created = fs::symlink_metadata(requested_parent)
        .map_err(|source| io_error(requested_parent, source))?;
    if created.file_type().is_symlink() || !created.is_dir() {
        return Err(refusal(
            "repository .aethyme parent changed during creation",
        ));
    }
    sync_directory(&canonical_root, root_identity)?;
    Ok(())
}
