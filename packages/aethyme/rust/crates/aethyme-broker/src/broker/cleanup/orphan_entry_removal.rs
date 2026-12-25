//! Removing one orphan entry, or the emptied root.

use super::*;

#[cfg(any(target_os = "linux", target_os = "macos"))]
impl PinnedOrphanRoot {
    pub(super) fn remove_empty(&self) -> Result<OrphanRemovePass, String> {
        self.ensure_binding()?;
        // SAFETY: the pinned parent descriptor is live and the leaf name is
        // the recorded root binding. The kernel removes it only if it is empty.
        let result = unsafe {
            libc::unlinkat(
                self.parent.as_raw_fd(),
                self.name.as_ptr(),
                libc::AT_REMOVEDIR,
            )
        };
        if result == 0 {
            return Ok(OrphanRemovePass::Complete);
        }
        let error = std::io::Error::last_os_error();
        if error.kind() == std::io::ErrorKind::DirectoryNotEmpty {
            Ok(OrphanRemovePass::Retry)
        } else if error.kind() == std::io::ErrorKind::NotFound {
            Ok(OrphanRemovePass::Complete)
        } else {
            Err(format!("cannot remove the verified orphan root: {error}"))
        }
    }
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
pub(super) fn unlink_orphan_entry(
    parent_fd: RawFd,
    name: &CString,
    directory: bool,
) -> std::io::Result<()> {
    let flags = if directory { libc::AT_REMOVEDIR } else { 0 };
    // SAFETY: the parent descriptor is pinned and the final component is one
    // NUL-terminated name. `unlinkat` never follows a symlink leaf.
    if unsafe { libc::unlinkat(parent_fd, name.as_ptr(), flags) } == 0 {
        Ok(())
    } else {
        Err(std::io::Error::last_os_error())
    }
}
