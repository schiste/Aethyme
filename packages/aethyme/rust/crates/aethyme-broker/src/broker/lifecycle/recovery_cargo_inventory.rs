//! What the Cargo defaults under a reserved root already hold.

use super::*;

#[cfg(unix)]
pub(super) fn recovery_directory_artifact_identity(
    metadata: &std::fs::Metadata,
) -> crate::worktree_registry::RecoveryArtifactIdentity {
    use std::os::unix::fs::MetadataExt;

    crate::worktree_registry::RecoveryArtifactIdentity {
        device: metadata.dev(),
        inode: metadata.ino(),
        owner: metadata.uid(),
        mode: metadata.mode() & 0o7777,
        links: metadata.nlink(),
        bytes: metadata.len(),
    }
}

#[cfg(unix)]
pub(super) fn same_recovery_directory_object(
    left: &crate::worktree_registry::RecoveryArtifactIdentity,
    right: &crate::worktree_registry::RecoveryArtifactIdentity,
) -> bool {
    // APFS directory link counts, like byte sizes, change with membership.
    // Exact inventories still check them within each publication phase.
    left.device == right.device
        && left.inode == right.inode
        && left.owner == right.owner
        && left.mode == right.mode
}

#[cfg(unix)]
pub(super) fn fresh_root_recovery_cargo_inventory(
    directory: &Path,
) -> Result<FreshRootRecoveryCargoInventory, String> {
    use std::os::unix::fs::MetadataExt;

    let metadata = std::fs::symlink_metadata(directory).map_err(|error| error.to_string())?;
    // SAFETY: geteuid has no pointer arguments or caller-side memory preconditions.
    let effective_uid = unsafe { libc::geteuid() };
    if metadata.file_type().is_symlink()
        || !metadata.is_dir()
        || metadata.uid() != effective_uid
        || metadata.mode() & 0o022 != 0
    {
        return Err("reserved root .cargo is not a private real directory".into());
    }
    let directory_identity = recovery_directory_artifact_identity(&metadata);
    let mut entries = Vec::<(String, PathBuf)>::new();
    for entry in std::fs::read_dir(directory).map_err(|error| error.to_string())? {
        if entries.len() >= 2 {
            return Err("reserved root .cargo exceeds the recovery entry limit".into());
        }
        let entry = entry.map_err(|error| error.to_string())?;
        let name = entry
            .file_name()
            .into_string()
            .map_err(|_| "reserved root .cargo contains a non-UTF-8 entry".to_owned())?;
        let file_type = entry.file_type().map_err(|error| error.to_string())?;
        if file_type.is_symlink() || !file_type.is_file() {
            return Err("reserved root .cargo config is not a regular file".into());
        }
        entries.push((name, entry.path()));
    }
    entries.sort_by(|left, right| left.0.cmp(&right.0));
    if entries.is_empty() {
        let directory_after =
            std::fs::symlink_metadata(directory).map_err(|error| error.to_string())?;
        let identity_after = recovery_directory_artifact_identity(&directory_after);
        if identity_after != directory_identity {
            return Err("reserved root .cargo changed during inspection".into());
        }
        return Ok(FreshRootRecoveryCargoInventory {
            directory_identity,
            state: FreshRootRecoveryCargoState::EmptyDirectory,
            file_identity: None,
            bytes_sha256: None,
        });
    }

    let expected_bytes = crate::broker::WORKTREE_CARGO_CONFIG.as_bytes();
    let (state, file_identity, bytes) = if entries.len() == 1 {
        let (name, path) = &entries[0];
        let (bytes, identity) = recovery_path_file_bytes(path)?;
        if bytes != expected_bytes {
            return Err("reserved root .cargo bytes differ from the exact broker defaults".into());
        }
        let state = if name == "config.toml" {
            FreshRootRecoveryCargoState::ExactConfig
        } else if fresh_root_recovery_cargo_temporary_name(name) {
            if identity.mode != 0o600 {
                return Err("reserved root .cargo atomic temporary is not mode 0600".into());
            }
            FreshRootRecoveryCargoState::ExactAtomicTemporary { name: name.clone() }
        } else if fresh_root_recovery_cargo_writer_temporary_name(name) {
            if identity.mode & 0o022 != 0 {
                return Err("reserved root .cargo writer temporary is group/world writable".into());
            }
            FreshRootRecoveryCargoState::ExactWriterTemporary { name: name.clone() }
        } else {
            return Err(format!("unexpected reserved root .cargo entry {name:?}"));
        };
        (state, identity, bytes)
    } else {
        let config = entries
            .iter()
            .find(|(name, _)| name == "config.toml")
            .ok_or_else(|| "reserved root .cargo has an unsupported two-file prefix".to_owned())?;
        let (temporary_name, temporary_path) = entries
            .iter()
            .find(|(name, _)| {
                fresh_root_recovery_cargo_temporary_name(name)
                    || fresh_root_recovery_cargo_writer_temporary_name(name)
            })
            .ok_or_else(|| "reserved root .cargo has an unsupported two-file prefix".to_owned())?;
        let (config_bytes, config_identity) = recovery_path_file_bytes_with_links(&config.1, 2)?;
        let (temporary_bytes, temporary_identity) =
            recovery_path_file_bytes_with_links(temporary_path, 2)?;
        let legacy_writer = fresh_root_recovery_cargo_writer_temporary_name(temporary_name);
        let mode_is_safe = if legacy_writer {
            config_identity.mode & 0o022 == 0
        } else {
            config_identity.mode == 0o600
        };
        if config_bytes != expected_bytes
            || temporary_bytes != expected_bytes
            || config_identity != temporary_identity
            || !mode_is_safe
        {
            return Err(
                "reserved root .cargo publication pair is not the exact same private inode".into(),
            );
        }
        let state = if fresh_root_recovery_cargo_writer_temporary_name(temporary_name) {
            FreshRootRecoveryCargoState::ExactWriterConfigAndTemporary {
                name: temporary_name.clone(),
            }
        } else {
            FreshRootRecoveryCargoState::ExactAtomicConfigAndTemporary {
                name: temporary_name.clone(),
            }
        };
        (state, config_identity, config_bytes)
    };

    let directory_after =
        std::fs::symlink_metadata(directory).map_err(|error| error.to_string())?;
    let directory_identity_after = recovery_directory_artifact_identity(&directory_after);
    if directory_identity_after != directory_identity {
        return Err("reserved root .cargo changed during inspection".into());
    }
    Ok(FreshRootRecoveryCargoInventory {
        directory_identity,
        state,
        file_identity: Some(file_identity),
        bytes_sha256: Some(hex_digest(&bytes)),
    })
}

#[cfg(not(unix))]
pub(super) fn fresh_root_recovery_cargo_inventory(
    _directory: &Path,
) -> Result<FreshRootRecoveryCargoInventory, String> {
    Err("fresh-root recovery requires Unix no-follow directory checks".into())
}
