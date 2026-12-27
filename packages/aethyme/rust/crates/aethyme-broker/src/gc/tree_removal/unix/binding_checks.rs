//! Whether a name still refers to what was opened.

use super::*;

pub(super) fn ensure_bindings(
    pinned: &PinnedTreeRemoval,
    bindings: &[DirectoryBinding],
) -> io::Result<()> {
    pinned.ensure_root_binding()?;
    for binding in bindings {
        ensure_named_directory(binding.parent_fd, &binding.name, binding.identity)?;
    }
    Ok(())
}

pub(super) fn ensure_named_entry(
    parent_fd: RawFd,
    name: &CString,
    expected: TreeObjectIdentity,
) -> io::Result<()> {
    match stat_at(parent_fd, name)? {
        Some(entry) if entry.identity == expected => Ok(()),
        _ => Err(changed_entry_error()),
    }
}

pub(super) fn ensure_named_regular_file(
    parent_fd: RawFd,
    name: &CString,
    expected: TreeObjectIdentity,
) -> io::Result<()> {
    match stat_at(parent_fd, name)? {
        Some(entry) if entry.is_regular && entry.identity == expected => Ok(()),
        _ => Err(changed_entry_error()),
    }
}

pub(super) fn ensure_named_directory(
    parent_fd: RawFd,
    name: &CString,
    expected: TreeObjectIdentity,
) -> io::Result<()> {
    match stat_at(parent_fd, name)? {
        Some(entry) if entry.is_directory && entry.identity == expected => Ok(()),
        _ => Err(changed_entry_error()),
    }
}
