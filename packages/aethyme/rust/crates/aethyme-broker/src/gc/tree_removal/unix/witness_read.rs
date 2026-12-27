//! Keeping a copy of the witness file.

use super::*;

pub(super) struct WitnessBackup {
    pub(super) identity: TreeObjectIdentity,
    pub(super) mode: u32,
    pub(super) bytes: Vec<u8>,
}

pub(super) fn read_witness(parent_fd: RawFd, name: &CString) -> io::Result<WitnessBackup> {
    let flags = libc::O_RDONLY | libc::O_CLOEXEC | libc::O_NOFOLLOW | libc::O_NONBLOCK;
    // SAFETY: `parent_fd` is a live pinned directory, `name` is one
    // NUL-terminated component, and `O_NOFOLLOW` rejects a symlink leaf.
    let fd = unsafe { libc::openat(parent_fd, name.as_ptr(), flags) };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: openat returned a fresh owned descriptor.
    let file = unsafe { File::from_raw_fd(fd) };
    let before = file.metadata()?;
    if !before.is_file() || before.nlink() != 1 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "tree witness must be a regular file with one link",
        ));
    }
    if before.len() > MAX_WITNESS_RESTORE_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "tree witness exceeds the bounded restore size",
        ));
    }
    let identity = TreeObjectIdentity {
        device: before.dev(),
        inode: before.ino(),
    };
    let mut reader = file.take(MAX_WITNESS_RESTORE_BYTES + 1);
    let mut bytes = Vec::with_capacity(before.len() as usize);
    reader.read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_WITNESS_RESTORE_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "tree witness exceeds the bounded restore size",
        ));
    }
    let after = reader.get_ref().metadata()?;
    if !after.is_file()
        || after.nlink() != 1
        || after.dev() != identity.device
        || after.ino() != identity.inode
        || after.len() != bytes.len() as u64
    {
        return Err(changed_entry_error());
    }
    Ok(WitnessBackup {
        identity,
        mode: before.mode() & 0o7777,
        bytes,
    })
}
