//! Creating files and directories with exact modes.

use super::*;

pub(super) fn create_regular_exclusive(parent_fd: RawFd, name: &CStr) -> io::Result<File> {
    // SAFETY: parent_fd is a live directory fd and name is a NUL-terminated
    // single component. O_EXCL creates a new descriptor without following links.
    let fd = unsafe {
        libc::openat(
            parent_fd,
            name.as_ptr(),
            libc::O_WRONLY
                | libc::O_CREAT
                | libc::O_EXCL
                | libc::O_NOFOLLOW
                | libc::O_CLOEXEC
                | libc::O_NONBLOCK,
            0o600 as libc::mode_t as libc::c_uint,
        )
    };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: fd is the fresh descriptor returned by the successful openat
    // above; ownership is transferred to File exactly once.
    let file = unsafe { File::from_raw_fd(fd) };
    normalize_created_file_mode(&file, 0o600 as libc::mode_t)?;
    let metadata = file.metadata()?;
    if !is_private_owned_file(&metadata) {
        return Err(invalid_record(
            "new rotation witness is not a private regular file",
        ));
    }
    Ok(file)
}

pub(super) fn normalize_created_file_mode(file: &File, mode: libc::mode_t) -> io::Result<()> {
    // SAFETY: file is a live descriptor for an entry created by this call.
    if unsafe { libc::fchmod(file.as_raw_fd(), mode) } != 0 {
        return Err(io::Error::last_os_error());
    }
    let metadata = file.metadata()?;
    if !is_private_owned_file(&metadata) || u64::from(metadata.mode() & 0o777) != u64::from(mode) {
        return Err(invalid_record(
            "new private storage file did not retain its required owner mode",
        ));
    }
    Ok(())
}

pub(super) fn normalize_created_directory_mode(
    parent_fd: RawFd,
    name: &CStr,
    mode: libc::mode_t,
) -> io::Result<()> {
    let before = stat_component(parent_fd, name)?;
    if before.st_mode & libc::S_IFMT != libc::S_IFDIR || before.st_uid != current_effective_uid() {
        return Err(invalid_record(
            "new preparation-cache namespace is not an owner-controlled directory",
        ));
    }
    // SAFETY: parent_fd is pinned and name is a single component. The
    // no-follow flag prevents changing a replacement symlink target.
    if unsafe { libc::fchmodat(parent_fd, name.as_ptr(), mode, libc::AT_SYMLINK_NOFOLLOW) } != 0 {
        return Err(io::Error::last_os_error());
    }
    let after = stat_component(parent_fd, name)?;
    if after.st_mode & libc::S_IFMT != libc::S_IFDIR
        || after.st_uid != current_effective_uid()
        || after.st_dev != before.st_dev
        || after.st_ino != before.st_ino
        || after.st_mode & 0o777 != mode
    {
        return Err(invalid_record(
            "new preparation-cache namespace identity or owner mode changed",
        ));
    }
    Ok(())
}

pub(super) fn stat_component(parent_fd: RawFd, name: &CStr) -> io::Result<libc::stat> {
    let mut stat = MaybeUninit::<libc::stat>::uninit();
    // SAFETY: parent_fd is live and name is a single NUL-terminated
    // component; stat points to writable storage.
    if unsafe {
        libc::fstatat(
            parent_fd,
            name.as_ptr(),
            stat.as_mut_ptr(),
            libc::AT_SYMLINK_NOFOLLOW,
        )
    } != 0
    {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: fstatat returned success and initialized the result.
    Ok(unsafe { stat.assume_init() })
}
