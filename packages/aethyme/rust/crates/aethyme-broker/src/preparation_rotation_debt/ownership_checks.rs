//! Whether sources and files are unchanged and owned by this user.

use super::*;

pub(super) fn ensure_original_source_unchanged(
    root_fd: RawFd,
    debt: &RotationDebt,
    current_name: &CStr,
    retired_name: &CStr,
    committed_name: &CStr,
) -> io::Result<()> {
    let current = directory_identity_at(root_fd, current_name)?;
    if !current.is_some_and(|identity| identity.same_directory(&debt.original_store))
        || entry_exists(root_fd, retired_name)?
        || entry_exists(root_fd, committed_name)?
    {
        return Err(invalid_record(
            "original cache store changed before rotation debt publication",
        ));
    }
    Ok(())
}

pub(super) fn current_effective_uid() -> u32 {
    // SAFETY: geteuid has no pointer or memory preconditions.
    unsafe { libc::geteuid() }
}

pub(super) fn is_private_owned_file(metadata: &std::fs::Metadata) -> bool {
    metadata.is_file()
        && metadata.nlink() == 1
        && metadata.uid() == current_effective_uid()
        && metadata.mode() & 0o077 == 0
}

pub(super) fn is_owned_cache_directory(metadata: &std::fs::Metadata) -> bool {
    metadata.is_dir() && metadata.uid() == current_effective_uid() && metadata.mode() & 0o022 == 0
}
