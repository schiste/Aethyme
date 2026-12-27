//! Refusing residue that crosses a mount or lost its binding.

use super::*;

#[cfg(target_os = "linux")]
pub(super) fn mount_identity(fd: RawFd) -> std::io::Result<Vec<u8>> {
    let empty_path = CString::new("").expect("empty path has no NUL");
    // SAFETY: libc::statx is a plain C output structure with integer and
    // fixed array fields; all-zero is a valid initial buffer for statx.
    let mut stat: libc::statx = unsafe { std::mem::zeroed() };
    // SAFETY: `fd` is live and `AT_EMPTY_PATH` requests its mount identity.
    let result = unsafe {
        libc::syscall(
            libc::SYS_statx,
            fd,
            empty_path.as_ptr(),
            libc::AT_EMPTY_PATH | libc::AT_SYMLINK_NOFOLLOW,
            libc::STATX_MNT_ID,
            &mut stat,
        )
    };
    if result != 0 {
        return Err(std::io::Error::last_os_error());
    }
    if stat.stx_mask & libc::STATX_MNT_ID == 0 {
        return Err(std::io::Error::new(
            std::io::ErrorKind::Unsupported,
            "kernel did not provide a mount identity",
        ));
    }
    Ok(stat.stx_mnt_id.to_ne_bytes().to_vec())
}

#[cfg(target_os = "macos")]
pub(super) fn mount_identity(fd: RawFd) -> std::io::Result<Vec<u8>> {
    // SAFETY: libc::statfs is a plain C output structure with integer and
    // fixed array fields; all-zero is a valid initial buffer for fstatfs.
    let mut stat: libc::statfs = unsafe { std::mem::zeroed() };
    // SAFETY: `fd` is a live directory descriptor and `stat` is writable.
    if unsafe { libc::fstatfs(fd, &mut stat) } != 0 {
        return Err(std::io::Error::last_os_error());
    }
    // SAFETY: `fstatfs` fills `f_mntonname` as a NUL-terminated field.
    let mountpoint = unsafe { CStr::from_ptr(stat.f_mntonname.as_ptr()) }.to_bytes();
    if mountpoint.is_empty() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::Unsupported,
            "filesystem did not provide a mountpoint identity",
        ));
    }
    Ok(mountpoint.to_vec())
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
pub(super) fn verify_regular_file_mount(
    root: &PinnedOrphanRoot,
    parent_fd: RawFd,
    name: &CString,
    expected: OrphanFsMetadata,
) -> Result<(), String> {
    let file = open_regular_file_at(parent_fd, name)
        .map_err(|error| format!("cannot safely inspect disposable file: {error}"))?;
    let metadata = file
        .metadata()
        .map_err(|error| format!("cannot inspect disposable file: {error}"))?;
    if !metadata.is_file()
        || unix_file_identity(&metadata) != (expected.device, expected.inode)
        || filesystem_identity(file.as_raw_fd()).map_err(|error| error.to_string())?
            != root.filesystem_identity
        || mount_identity(file.as_raw_fd()).map_err(|error| error.to_string())?
            != root.mount_identity
    {
        return Err("disposable file changed identity or crossed a mount; preserved it".into());
    }
    Ok(())
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
pub(super) fn ensure_orphan_directory_bindings(
    root: &PinnedOrphanRoot,
    bindings: &[OrphanDirectoryBinding],
) -> Result<(), String> {
    root.ensure_binding()?;
    for binding in bindings {
        let named = stat_at(binding.parent_fd, &binding.name)
            .map_err(|error| format!("cannot recheck residue directory binding: {error}"))?;
        if !named.is_some_and(|entry| {
            entry.device == binding.identity.0
                && entry.inode == binding.identity.1
                && orphan_kind(entry.mode) == OrphanResidueKind::Directory
        }) {
            return Err("residue directory binding changed; preserved the remainder".into());
        }
    }
    Ok(())
}
