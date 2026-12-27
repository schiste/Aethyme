//! Removing scratch files and components.

use super::*;

pub(super) fn remove_scratch(
    parent_fd: RawFd,
    name: &CStr,
    expected: &ReadComponent,
) -> io::Result<()> {
    let current = read_component(parent_fd, name)?
        .ok_or_else(|| invalid_record("rotation scratch disappeared before removal"))?;
    if current.identity != expected.identity || current.bytes != expected.bytes {
        return Err(invalid_record("rotation scratch changed before removal"));
    }
    ensure_component_identity(parent_fd, name, expected.identity)?;
    unlink_component(parent_fd, name)
}

pub(super) fn unlink_component(parent_fd: RawFd, name: &CStr) -> io::Result<()> {
    // SAFETY: parent_fd is a live directory descriptor and name is a
    // NUL-terminated single component. Callers revalidate the exact inode and
    // hold the repository-scoped cooperative lease before unlinking.
    if unsafe { libc::unlinkat(parent_fd, name.as_ptr(), 0) } == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}
