//! Putting the witness back after a failed removal.

use super::*;

pub(super) fn restore_witness<M>(
    parent_fd: RawFd,
    name: &CString,
    backup: &WitnessBackup,
    before_mutation: &mut M,
) -> io::Result<TreeObjectIdentity>
where
    M: FnMut() -> io::Result<()>,
{
    before_mutation()?;
    let flags = libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL | libc::O_CLOEXEC | libc::O_NOFOLLOW;
    // O_EXCL is the final no-overwrite check: a writer-created replacement
    // is left intact rather than replaced with the retained witness bytes.
    // SAFETY: `parent_fd` is a live pinned directory and `name` is one
    // NUL-terminated component. The flags create a new regular file without
    // following a symlink or replacing an existing entry.
    let fd = unsafe { libc::openat(parent_fd, name.as_ptr(), flags, 0o600 as libc::c_uint) };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: openat returned a fresh owned descriptor.
    let mut file = unsafe { File::from_raw_fd(fd) };
    before_mutation()?;
    file.write_all(&backup.bytes)?;
    before_mutation()?;
    // SAFETY: `file` owns a valid descriptor for the newly created witness.
    // The retained mode is the mode read from the original validated file.
    if unsafe { libc::fchmod(file.as_raw_fd(), backup.mode as libc::mode_t) } != 0 {
        return Err(io::Error::last_os_error());
    }
    before_mutation()?;
    file.sync_all()?;
    let metadata = file.metadata()?;
    let identity = TreeObjectIdentity {
        device: metadata.dev(),
        inode: metadata.ino(),
    };
    drop(file);
    ensure_named_regular_file(parent_fd, name, identity)?;
    Ok(identity)
}

pub(super) fn restore_after_failure<M>(
    error: io::Error,
    witness_removed: bool,
    root_fd: RawFd,
    witness: Option<&CString>,
    backup: Option<&WitnessBackup>,
    before_mutation: &mut M,
) -> io::Error
where
    M: FnMut() -> io::Result<()>,
{
    if !witness_removed {
        return error;
    }
    let Some((witness, backup)) = witness.zip(backup) else {
        return io::Error::new(
            error.kind(),
            format!("{error}; removed witness has no retained restore data"),
        );
    };
    match restore_witness(root_fd, witness, backup, before_mutation) {
        Ok(_) => error,
        Err(restore_error) => io::Error::new(
            error.kind(),
            format!("{error}; could not restore the tree witness: {restore_error}"),
        ),
    }
}

pub(super) fn changed_entry_error() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        "tree entry changed while it was being removed",
    )
}
