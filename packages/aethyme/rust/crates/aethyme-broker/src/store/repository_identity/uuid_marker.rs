//! Read and create the repository UUID marker.

use super::*;

/// Read the UUID without repairing, creating, or removing any marker entry.
pub(crate) fn read_repository_uuid_marker(
    git_common_dir: &Path,
) -> Result<Option<String>, BrokerError> {
    #[cfg(unix)]
    {
        let (directory, identity) = open_verified_directory(git_common_dir)?;
        let temporary_names = marker_temporary_names(git_common_dir, &directory, identity)?;
        if !temporary_names.is_empty() {
            return Err(refusal(
                "repository UUID marker publication is incomplete; run the explicit binding recovery",
            ));
        }
        let Some((uuid, _)) = read_marker_file(&directory, MARKER_NAME, 1)? else {
            return Ok(None);
        };
        verify_directory_name(git_common_dir, identity)?;
        Ok(Some(uuid))
    }
    #[cfg(not(unix))]
    {
        let _ = git_common_dir;
        Ok(None)
    }
}

/// Read identity only for a digest-confirmed explicit apply. Exact
/// temp-only and same-inode link-pair states are fully inventoried but remain
/// unsettled; returning no UUID ensures a bound database row cannot mistake a
/// publication prefix for a completed marker.
pub(super) fn read_repository_uuid_marker_for_explicit_recovery(
    git_common_dir: &Path,
) -> Result<Option<String>, BrokerError> {
    #[cfg(unix)]
    {
        let (directory, identity) = open_verified_directory(git_common_dir)?;
        let inventory = inspect_marker_inventory(git_common_dir, &directory, identity)?;
        match (inventory.target, inventory.temporaries.as_slice()) {
            (None, []) => Ok(None),
            (Some(target), []) => Ok(Some(target.uuid)),
            (None, [_temporary]) => Ok(None),
            (Some(target), [temporary])
                if target.identity.device == temporary.identity.device
                    && target.identity.inode == temporary.identity.inode
                    && target.identity.links == 2
                    && temporary.identity.links == 2
                    && target.uuid == temporary.uuid =>
            {
                Ok(None)
            }
            _ => Err(refusal(
                "repository UUID marker has conflicting or unrecognized recovery entries",
            )),
        }
    }
    #[cfg(not(unix))]
    {
        read_repository_uuid_marker(git_common_dir)
    }
}

/// Create or recover the UUID marker. Call only after an explicit binding
/// confirmation; ordinary opens, schema migration, and read-only inspection
/// must use `read_repository_uuid_marker`.
pub(crate) fn ensure_repository_uuid_marker(
    git_common_dir: &Path,
    expected_uuid: Option<&str>,
) -> Result<String, BrokerError> {
    #[cfg(unix)]
    {
        if let Some(uuid) = expected_uuid {
            validate_uuid_v4(uuid)?;
        }

        let (directory, directory_identity) = open_verified_directory(git_common_dir)?;
        let inventory = inspect_marker_inventory(git_common_dir, &directory, directory_identity)?;
        match (inventory.target, inventory.temporaries.as_slice()) {
            (Some(target), []) => {
                require_expected_uuid(&target.uuid, expected_uuid)?;
                unix::sync_marker_file(git_common_dir, &directory, directory_identity, &target)?;
                sync_directory(&directory, git_common_dir, directory_identity)?;
                Ok(target.uuid)
            }
            (Some(target), [temporary])
                if target.identity.device == temporary.identity.device
                    && target.identity.inode == temporary.identity.inode
                    && target.identity.links == 2
                    && temporary.identity.links == 2
                    && target.uuid == temporary.uuid =>
            {
                require_expected_uuid(&target.uuid, expected_uuid)?;
                unix::sync_marker_file(git_common_dir, &directory, directory_identity, &target)?;
                sync_directory(&directory, git_common_dir, directory_identity)?;
                unlink_temporary(&directory, git_common_dir, directory_identity, temporary)?;
                Ok(read_repository_uuid_marker(git_common_dir)?
                    .ok_or_else(|| refusal("repository UUID marker disappeared after recovery"))?)
            }
            (Some(_), _) => Err(refusal(
                "repository UUID marker has conflicting or unrecognized recovery entries",
            )),
            (None, [temporary]) => {
                require_expected_uuid(&temporary.uuid, expected_uuid)?;
                unix::publish_temporary(git_common_dir, directory, directory_identity, temporary)?;
                Ok(read_repository_uuid_marker(git_common_dir)?
                    .ok_or_else(|| refusal("repository UUID marker disappeared after recovery"))?)
            }
            (None, []) => {
                if expected_uuid.is_some() {
                    return Err(refusal(
                        "bound repository UUID marker is missing; automatic marker repair is refused",
                    ));
                }
                let uuid = unix::new_uuid_v4(git_common_dir)?;
                let temporary = unix::create_temporary_marker(
                    git_common_dir,
                    &directory,
                    directory_identity,
                    &uuid,
                )?;
                unix::publish_temporary(git_common_dir, directory, directory_identity, &temporary)?;
                Ok(read_repository_uuid_marker(git_common_dir)?.ok_or_else(|| {
                    refusal("repository UUID marker disappeared after publication")
                })?)
            }
            (None, _) => Err(refusal(
                "multiple repository UUID marker recovery entries are present",
            )),
        }
    }
    #[cfg(not(unix))]
    {
        let _ = (git_common_dir, expected_uuid);
        Err(refusal(
            "durable repository UUID markers currently require Unix no-follow filesystem support",
        ))
    }
}
