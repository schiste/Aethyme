//! Claiming the right to install.

use super::*;

pub(crate) fn claim_installer(
    root: &Path,
    uid: u32,
) -> io::Result<crate::file_lock::ExclusiveFileLock> {
    let lock_path = root.join(".install.lock");
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC | libc::O_NONBLOCK)
        .open(&lock_path)?;
    let identity = file.metadata()?;
    private_file(&identity, uid, 1)?;
    if identity.len() != 0 {
        return Err(invalid("service installer lock must be empty"));
    }
    let claim = crate::file_lock::ExclusiveFileLock::try_acquire(file)?.ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::WouldBlock,
            "another service installer is active",
        )
    })?;
    let named = fs::symlink_metadata(&lock_path)?;
    if named.dev() != identity.dev() || named.ino() != identity.ino() {
        return Err(invalid("service installer lock identity changed"));
    }
    Ok(claim)
}

/// Create `directory` (private, under `home`) and take its installer claim.
/// Callers that must decide what to replace before publishing hold this
/// claim across the decision and [`install_exact_files_claimed`].
pub(crate) fn claim_service_directory(
    home: &Path,
    directory: &Path,
    uid: u32,
) -> io::Result<crate::file_lock::ExclusiveFileLock> {
    let relative = directory
        .strip_prefix(home)
        .map_err(|_| invalid("service helpers are outside the reviewed home"))?;
    let root = ensure_directories(home, relative, uid, true)?;
    claim_installer(&root, uid)
}
