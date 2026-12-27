//! Publish a new marker.

use super::*;

pub(in super::super) fn publish_temporary(
    path: &Path,
    directory: File,
    directory_identity: DirectoryIdentity,
    temporary: &MarkerFile,
) -> Result<(), BrokerError> {
    let inventory = inspect_marker_inventory(path, &directory, directory_identity)?;
    if inventory.target.is_some()
        || inventory.temporaries.len() != 1
        || inventory.temporaries[0] != *temporary
        || temporary.identity.links != 1
    {
        return Err(refusal(
            "repository UUID marker changed before no-replace publication",
        ));
    }
    // A recovered temporary may have survived a crash before its data
    // reached stable storage. Re-sync the exact inventoried inode and its
    // directory entry before publishing the target name.
    sync_marker_file(path, &directory, directory_identity, temporary)?;
    sync_directory(&directory, path, directory_identity)?;
    let temporary_c = c_name(&temporary.name)?;
    let target_c = c_name(MARKER_NAME)?;
    // SAFETY: both names are single path components and the open directory
    // fd anchors both sides of this no-replace hard-link operation.
    let result = unsafe {
        libc::linkat(
            directory.as_raw_fd(),
            temporary_c.as_ptr(),
            directory.as_raw_fd(),
            target_c.as_ptr(),
            0,
        )
    };
    if result != 0 {
        return Err(BrokerError::Io {
            path: path.join(MARKER_NAME),
            source: io::Error::last_os_error(),
        });
    }
    sync_directory(&directory, path, directory_identity)?;
    let linked = inspect_marker_inventory(path, &directory, directory_identity)?;
    let target = linked
        .target
        .as_ref()
        .ok_or_else(|| refusal("repository UUID marker link was not published"))?;
    let linked_temp = linked
        .temporaries
        .first()
        .ok_or_else(|| refusal("repository UUID temporary disappeared after linking"))?;
    if target.identity.device != temporary.identity.device
        || target.identity.inode != temporary.identity.inode
        || linked_temp.identity.device != target.identity.device
        || linked_temp.identity.inode != target.identity.inode
        || target.uuid != temporary.uuid
    {
        return Err(refusal(
            "repository UUID marker hard-link pair does not match the reviewed temporary",
        ));
    }
    unlink_temporary(&directory, path, directory_identity, linked_temp)?;
    let final_inventory = inspect_marker_inventory(path, &directory, directory_identity)?;
    if final_inventory.temporaries.is_empty()
        && final_inventory
            .target
            .as_ref()
            .is_some_and(|marker| marker.uuid == temporary.uuid && marker.identity.links == 1)
    {
        Ok(())
    } else {
        Err(refusal(
            "repository UUID marker did not settle to one private file",
        ))
    }
}

pub(in super::super) fn create_temporary_marker(
    path: &Path,
    directory: &File,
    directory_identity: DirectoryIdentity,
    uuid: &str,
) -> Result<MarkerFile, BrokerError> {
    let bytes = format!("{MARKER_HEADER}{uuid}\n").into_bytes();
    for _ in 0..8 {
        let nonce = random_hex(path, 16)?;
        let name = format!("{TEMP_PREFIX}{nonce}{TEMP_SUFFIX}");
        let name_c = c_name(&name)?;
        // SAFETY: name_c is one component under the verified directory;
        // O_EXCL and O_NOFOLLOW prevent replacing another entry.
        let fd = unsafe {
            libc::openat(
                directory.as_raw_fd(),
                name_c.as_ptr(),
                libc::O_WRONLY
                    | libc::O_CREAT
                    | libc::O_EXCL
                    | libc::O_NOFOLLOW
                    | libc::O_CLOEXEC
                    | libc::O_NONBLOCK,
                0o600,
            )
        };
        if fd < 0 {
            let error = io::Error::last_os_error();
            if error.kind() == io::ErrorKind::AlreadyExists {
                continue;
            }
            return Err(BrokerError::Io {
                path: path.join(&name),
                source: error,
            });
        }
        // SAFETY: fd is a newly created descriptor owned by this function.
        let mut file = unsafe { File::from_raw_fd(fd) };
        file.set_permissions(fs::Permissions::from_mode(0o600))
            .map_err(|source| BrokerError::Io {
                path: path.join(&name),
                source,
            })?;
        file.write_all(&bytes).map_err(|source| BrokerError::Io {
            path: path.join(&name),
            source,
        })?;
        file.sync_all().map_err(|source| BrokerError::Io {
            path: path.join(&name),
            source,
        })?;
        let inventory = inspect_marker_inventory(path, directory, directory_identity)?;
        let marker = inventory
            .temporaries
            .into_iter()
            .find(|marker| marker.name == name)
            .ok_or_else(|| refusal("new repository UUID temporary was not inventoried"))?;
        if marker.uuid != uuid || marker.identity.links != 1 {
            return Err(refusal("new repository UUID temporary failed verification"));
        }
        sync_directory(directory, path, directory_identity)?;
        return Ok(marker);
    }
    Err(refusal(
        "could not allocate a unique repository UUID marker temporary",
    ))
}

pub(in super::super) fn new_uuid_v4(path: &Path) -> Result<String, BrokerError> {
    let bytes = random_bytes(path, 16)?;
    let mut bytes: [u8; 16] = bytes
        .try_into()
        .map_err(|_| refusal("random UUID source returned the wrong byte count"))?;
    bytes[6] = (bytes[6] & 0x0f) | 0x40;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    Ok(format!(
        "{:02x}{:02x}{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
        bytes[0],
        bytes[1],
        bytes[2],
        bytes[3],
        bytes[4],
        bytes[5],
        bytes[6],
        bytes[7],
        bytes[8],
        bytes[9],
        bytes[10],
        bytes[11],
        bytes[12],
        bytes[13],
        bytes[14],
        bytes[15]
    ))
}
