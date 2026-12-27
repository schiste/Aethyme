//! Encoding and decoding debt records.

use super::*;

pub(crate) fn encode(debt: &RotationDebt) -> io::Result<Vec<u8>> {
    serde_json::to_vec(debt)
        .map_err(|error| invalid_record(&format!("could not encode debt: {error}")))
}

pub(super) fn decode_retained(
    file: ReadComponent,
    repository: &str,
    root_identity: &DirectoryIdentity,
) -> io::Result<RetainedRotationDebt> {
    let debt: RotationDebt = serde_json::from_slice(&file.bytes)
        .map_err(|error| invalid_record(&format!("rotation witness is malformed: {error}")))?;
    debt.validate()?;
    if let Some(error) =
        unproven_renumbered_record(&debt.cache_root, root_identity, "rotation witness")
    {
        return Err(error);
    }
    if debt.repository != repository
        || !debt.cache_root.same_directory(root_identity)
        || file.bytes != encode(&debt)?
    {
        return Err(invalid_record(
            "rotation witness does not match its location",
        ));
    }
    Ok(RetainedRotationDebt {
        debt,
        marker: file.identity,
    })
}

pub(super) struct ReadComponent {
    pub(super) bytes: Vec<u8>,
    pub(super) identity: FileIdentity,
}

pub(super) fn read_component(parent_fd: RawFd, name: &CStr) -> io::Result<Option<ReadComponent>> {
    // SAFETY: parent_fd is a live directory fd and name is a NUL-terminated
    // single component. openat returns a new descriptor on success.
    let fd = unsafe {
        libc::openat(
            parent_fd,
            name.as_ptr(),
            libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_CLOEXEC | libc::O_NONBLOCK,
        )
    };
    if fd < 0 {
        let error = io::Error::last_os_error();
        if error.kind() == io::ErrorKind::NotFound {
            return Ok(None);
        }
        return Err(error);
    }
    // SAFETY: fd is the fresh descriptor returned by the successful openat
    // above; ownership is transferred to File exactly once.
    let file = unsafe { File::from_raw_fd(fd) };
    let before = file.metadata()?;
    if !is_private_owned_file(&before) {
        return Err(invalid_record(
            "rotation witness must be a private, owner-controlled regular file",
        ));
    }
    if before.len() > MAX_RECORD_BYTES {
        return Err(invalid_record("rotation witness exceeds its size limit"));
    }
    let identity = FileIdentity {
        device: before.dev(),
        inode: before.ino(),
    };
    let mut reader = file.take(MAX_RECORD_BYTES + 1);
    let mut bytes = Vec::with_capacity(before.len() as usize);
    reader.read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_RECORD_BYTES {
        return Err(invalid_record("rotation witness exceeds its size limit"));
    }
    let after = reader.get_ref().metadata()?;
    if !is_private_owned_file(&after)
        || after.dev() != identity.device
        || after.ino() != identity.inode
        || after.len() != bytes.len() as u64
        || before.len() != bytes.len() as u64
    {
        return Err(invalid_record("rotation witness changed while being read"));
    }
    Ok(Some(ReadComponent { bytes, identity }))
}
