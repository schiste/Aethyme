//! Ownership and permissions of the database file.

use super::*;

pub(super) fn validate_parent(path: &Path) -> io::Result<()> {
    let parent = path
        .parent()
        .ok_or_else(|| invalid_input("rotation journal has no parent"))?;
    let metadata = std::fs::symlink_metadata(parent)?;
    if metadata.file_type().is_symlink()
        || !metadata.is_dir()
        || metadata.uid() != effective_uid()
        || metadata.mode() & 0o022 != 0
    {
        return Err(invalid_data(
            "rotation journal parent is not private and real",
        ));
    }
    Ok(())
}

pub(super) fn validate_existing_file(path: &Path) -> io::Result<()> {
    match std::fs::symlink_metadata(path) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error),
        Ok(metadata) => {
            if metadata.file_type().is_symlink()
                || !metadata.is_file()
                || metadata.nlink() != 1
                || metadata.uid() != effective_uid()
                || metadata.mode() & 0o077 != 0
                || metadata.len() > MAX_DATABASE_BYTES
            {
                return Err(invalid_data("rotation journal file identity is unsafe"));
            }
            Ok(())
        }
    }
}

pub(super) fn tighten_database_permissions(path: &Path) -> io::Result<()> {
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC | libc::O_NONBLOCK)
        .open(path)?;
    let metadata = file.metadata()?;
    if !metadata.is_file()
        || metadata.uid() != effective_uid()
        || metadata.nlink() != 1
        || metadata.len() > MAX_DATABASE_BYTES
    {
        return Err(invalid_data("rotation journal file identity is unsafe"));
    }
    file.set_permissions(std::fs::Permissions::from_mode(0o600))?;
    Ok(())
}

pub(super) fn effective_uid() -> u32 {
    // SAFETY: `geteuid` has no pointer arguments and returns the caller's effective UID.
    unsafe { libc::geteuid() }
}
