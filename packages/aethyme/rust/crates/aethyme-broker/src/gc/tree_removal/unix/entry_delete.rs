//! Unlinking one entry through its parent handle.

use super::*;

pub(super) fn unlink_at(parent_fd: RawFd, name: &CString, directory: bool) -> io::Result<()> {
    let flags = if directory { libc::AT_REMOVEDIR } else { 0 };
    // SAFETY: `parent_fd` remains open for the walk and `name` is a single
    // NUL-terminated component. `unlinkat` never follows a symlink at the
    // final component.
    let result = unsafe { libc::unlinkat(parent_fd, name.as_ptr(), flags) };
    if result == 0 {
        return Ok(());
    }
    let error = io::Error::last_os_error();
    Err(error)
}
