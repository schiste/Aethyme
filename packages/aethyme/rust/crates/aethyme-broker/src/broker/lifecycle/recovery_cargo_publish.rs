//! Syncing, completing and removing partial Cargo files during recovery.

use super::*;

#[cfg(unix)]
fn sync_fresh_root_recovery_cargo_directory(
    directory: &Path,
    expected: &crate::worktree_registry::RecoveryArtifactIdentity,
) -> Result<(), String> {
    use std::os::unix::fs::OpenOptionsExt;

    let before = std::fs::symlink_metadata(directory).map_err(|error| error.to_string())?;
    if before.file_type().is_symlink()
        || !before.is_dir()
        || &recovery_directory_artifact_identity(&before) != expected
    {
        return Err("reserved root .cargo changed before syncing its entries".into());
    }
    let mut options = std::fs::OpenOptions::new();
    options
        .read(true)
        .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC | libc::O_NONBLOCK);
    let handle = options.open(directory).map_err(|error| error.to_string())?;
    if !handle
        .metadata()
        .map(|metadata| recovery_directory_artifact_identity(&metadata) == *expected)
        .unwrap_or(false)
    {
        return Err("opened .cargo directory identity differs from the reviewed identity".into());
    }
    handle.sync_all().map_err(|error| error.to_string())?;
    let after = std::fs::symlink_metadata(directory).map_err(|error| error.to_string())?;
    if after.file_type().is_symlink()
        || !after.is_dir()
        || &recovery_directory_artifact_identity(&after) != expected
    {
        return Err("reserved root .cargo changed while syncing its entries".into());
    }
    Ok(())
}

#[cfg(unix)]
fn sync_fresh_root_recovery_cargo_file(
    directory: &Path,
    name: &str,
    expected: &crate::worktree_registry::RecoveryArtifactIdentity,
    expected_links: u64,
) -> Result<(), String> {
    use std::os::unix::fs::{MetadataExt, OpenOptionsExt};

    let path = directory.join(name);
    let (bytes_before, identity_before) =
        recovery_path_file_bytes_with_links(&path, expected_links)?;
    if &identity_before != expected
        || bytes_before != crate::broker::WORKTREE_CARGO_CONFIG.as_bytes()
    {
        return Err("reserved root .cargo file changed before its data sync".into());
    }
    let mut options = std::fs::OpenOptions::new();
    options
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC);
    let file = options.open(&path).map_err(|error| error.to_string())?;
    let opened = file.metadata().map_err(|error| error.to_string())?;
    let opened_identity = crate::worktree_registry::RecoveryArtifactIdentity {
        device: opened.dev(),
        inode: opened.ino(),
        owner: opened.uid(),
        mode: opened.mode() & 0o7777,
        links: opened.nlink(),
        bytes: opened.len(),
    };
    if !opened.is_file() || &opened_identity != expected {
        return Err("opened .cargo file identity differs from the reviewed identity".into());
    }
    file.sync_all()
        .map_err(|error| format!("cannot durably sync reserved root .cargo file: {error}"))?;
    let (bytes_after, identity_after) = recovery_path_file_bytes_with_links(&path, expected_links)?;
    if bytes_after != bytes_before || &identity_after != expected {
        return Err("reserved root .cargo file changed during its data sync".into());
    }
    Ok(())
}

#[cfg(unix)]
pub(super) fn normalize_fresh_root_recovery_cargo(
    root: &Path,
    expected_root: &BoundDirectoryIdentity,
    expected: &FreshRootRecoveryCargoInventory,
) -> Result<(), String> {
    require_bound_directory_identity(root, expected_root)?;
    let directory = root.join(".cargo");
    let current = fresh_root_recovery_cargo_inventory(&directory)?;
    if &current != expected {
        return Err("reserved root .cargo changed after recovery-plan review".into());
    }

    let (temporary_name, is_temporary_only, is_legacy_writer) = match &current.state {
        FreshRootRecoveryCargoState::EmptyDirectory => return Ok(()),
        FreshRootRecoveryCargoState::ExactConfig => {
            let file_identity = current
                .file_identity
                .as_ref()
                .ok_or_else(|| "reviewed Cargo config has no file identity".to_owned())?;
            sync_fresh_root_recovery_cargo_file(&directory, "config.toml", file_identity, 1)?;
            sync_fresh_root_recovery_cargo_directory(&directory, &current.directory_identity)?;
            if fresh_root_recovery_cargo_inventory(&directory)? != current {
                return Err(
                    "reserved root .cargo changed after its file and directory sync".into(),
                );
            }
            require_bound_directory_identity(root, expected_root)?;
            return Ok(());
        }
        FreshRootRecoveryCargoState::ExactWriterTemporary { name }
        | FreshRootRecoveryCargoState::ExactAtomicTemporary { name } => {
            let legacy = matches!(
                &current.state,
                FreshRootRecoveryCargoState::ExactWriterTemporary { .. }
            );
            let file_identity = current
                .file_identity
                .as_ref()
                .ok_or_else(|| "reviewed Cargo temporary has no file identity".to_owned())?;
            sync_fresh_root_recovery_cargo_file(&directory, name, file_identity, 1)?;
            (name.as_str(), true, legacy)
        }
        FreshRootRecoveryCargoState::ExactWriterConfigAndTemporary { name }
        | FreshRootRecoveryCargoState::ExactAtomicConfigAndTemporary { name } => {
            let legacy = matches!(
                &current.state,
                FreshRootRecoveryCargoState::ExactWriterConfigAndTemporary { .. }
            );
            (name.as_str(), false, legacy)
        }
    };

    if is_temporary_only {
        let temporary = directory.join(temporary_name);
        let config = directory.join("config.toml");
        std::fs::hard_link(&temporary, &config).map_err(|error| {
            format!("cannot publish exact recovery config without replacement: {error}")
        })?;
        require_bound_directory_identity(root, expected_root)?;
    }

    let linked = fresh_root_recovery_cargo_inventory(&directory)?;
    let expected_pair_state = if is_legacy_writer {
        FreshRootRecoveryCargoState::ExactWriterConfigAndTemporary {
            name: temporary_name.to_owned(),
        }
    } else {
        FreshRootRecoveryCargoState::ExactAtomicConfigAndTemporary {
            name: temporary_name.to_owned(),
        }
    };
    let mut linked_file = current
        .file_identity
        .clone()
        .ok_or_else(|| "reviewed Cargo publication has no file identity".to_owned())?;
    linked_file.links = 2;
    if linked.state != expected_pair_state
        || linked.file_identity.as_ref() != Some(&linked_file)
        || linked.bytes_sha256 != current.bytes_sha256
        || !same_recovery_directory_object(&linked.directory_identity, &current.directory_identity)
    {
        return Err("Cargo config publication pair differs from the reviewed inode".into());
    }
    sync_fresh_root_recovery_cargo_file(&directory, "config.toml", &linked_file, 2)?;
    sync_fresh_root_recovery_cargo_directory(&directory, &linked.directory_identity)?;
    if fresh_root_recovery_cargo_inventory(&directory)? != linked {
        return Err("reserved root .cargo pair changed after its data and directory sync".into());
    }

    std::fs::remove_file(directory.join(temporary_name))
        .map_err(|error| format!("cannot remove exact recovery temporary link: {error}"))?;
    require_bound_directory_identity(root, expected_root)?;
    let final_inventory = fresh_root_recovery_cargo_inventory(&directory)?;
    let mut final_file = linked_file;
    final_file.links = 1;
    if final_inventory.state != FreshRootRecoveryCargoState::ExactConfig
        || final_inventory.file_identity.as_ref() != Some(&final_file)
        || final_inventory.bytes_sha256 != current.bytes_sha256
        || !same_recovery_directory_object(
            &final_inventory.directory_identity,
            &linked.directory_identity,
        )
    {
        return Err("recovered Cargo defaults do not match the reviewed config inode".into());
    }
    sync_fresh_root_recovery_cargo_directory(&directory, &final_inventory.directory_identity)?;
    if fresh_root_recovery_cargo_inventory(&directory)? != final_inventory {
        return Err("recovered Cargo defaults changed after directory sync".into());
    }
    require_bound_directory_identity(root, expected_root)?;
    Ok(())
}

#[cfg(not(unix))]
pub(super) fn normalize_fresh_root_recovery_cargo(
    _root: &Path,
    _expected_root: &BoundDirectoryIdentity,
    _expected: &FreshRootRecoveryCargoInventory,
) -> Result<(), String> {
    Err("fresh-root recovery requires Unix .cargo publication checks".into())
}
