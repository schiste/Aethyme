//! Reading identities and existence through handles.

use super::*;

pub(super) fn identity_for_directory(directory: &File) -> io::Result<DirectoryIdentity> {
    let metadata = directory.metadata()?;
    if !is_owned_cache_directory(&metadata) {
        return Err(invalid_record(
            "cache directory must be user-owned and not group/world-writable",
        ));
    }
    Ok(DirectoryIdentity {
        device: metadata.dev(),
        inode: metadata.ino(),
        filesystem_id: filesystem_id(directory.as_raw_fd())?,
    })
}

pub(super) fn directory_identity_at(
    parent_fd: RawFd,
    name: &CStr,
) -> io::Result<Option<DirectoryIdentity>> {
    match open_directory_at(parent_fd, name) {
        Ok(directory) => identity_for_directory(&directory).map(Some),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

fn filesystem_id(fd: RawFd) -> io::Result<String> {
    let mut stat = MaybeUninit::<libc::statfs>::zeroed();
    // SAFETY: fd is a live directory descriptor and stat points to writable
    // storage for the complete statfs result.
    if unsafe { libc::fstatfs(fd, stat.as_mut_ptr()) } != 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: fstatfs returned success and initialized the complete structure.
    let stat = unsafe { stat.assume_init() };
    let fsid = std::ptr::addr_of!(stat.f_fsid).cast::<u8>();
    // SAFETY: fsid points to the live f_fsid field and the length is exactly
    // that field's initialized size; the slice is read-only.
    let bytes = unsafe { std::slice::from_raw_parts(fsid, mem::size_of_val(&stat.f_fsid)) };
    let mut encoded = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        use std::fmt::Write as _;
        write!(&mut encoded, "{byte:02x}").expect("writing to String cannot fail");
    }
    Ok(encoded)
}

pub(super) fn entry_exists(parent_fd: RawFd, name: &CStr) -> io::Result<bool> {
    let mut stat = MaybeUninit::<libc::stat>::uninit();
    // SAFETY: parent_fd is a live directory descriptor; name is a valid
    // component and stat points to writable storage for fstatat's result.
    if unsafe {
        libc::fstatat(
            parent_fd,
            name.as_ptr(),
            stat.as_mut_ptr(),
            libc::AT_SYMLINK_NOFOLLOW,
        )
    } == 0
    {
        return Ok(true);
    }
    let error = io::Error::last_os_error();
    if error.kind() == io::ErrorKind::NotFound {
        Ok(false)
    } else {
        Err(error)
    }
}
