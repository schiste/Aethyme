//! Locks that guard the registry.

use super::*;

pub(super) fn registry_outside_root(host_database: &Path, root: &Path) -> io::Result<()> {
    let registry = crate::broker::lifecycle::canonical_prefix(&registry_directory(host_database)?)
        .map_err(invalid)?;
    if registry.starts_with(root) {
        return Err(invalid(
            "worktree registry must reside outside the root it coordinates",
        ));
    }
    Ok(())
}

/// One stable host-domain lock excludes root admission for the entire orphan
/// removal. It is never unlinked or truncated. Contention refuses admission
/// promptly; a crashed remover releases the OS lock without stale tombstones.
pub(super) fn registry_lock(
    host_database: &Path,
    create: bool,
) -> io::Result<crate::file_lock::ExclusiveFileLock> {
    let path = registry_path(host_database)?.with_extension("lock");
    if create {
        let parent = path
            .parent()
            .ok_or_else(|| invalid("registry lock has no parent"))?;
        fs::create_dir_all(parent)?;
        real_directory(parent)?;
        crate::host_state::protect_host_state_path(parent, true)?;
    }
    let mut options = OpenOptions::new();
    options
        .read(true)
        .write(true)
        .create(create)
        .truncate(false);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC);
    }
    let file = options.open(&path)?;
    regular_file(&path)?;
    let metadata = file.metadata()?;
    if !metadata.is_file() {
        return Err(invalid("registry lock changed type"));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let named = fs::symlink_metadata(&path)?;
        if metadata.nlink() != 1 || named.ino() != metadata.ino() || named.dev() != metadata.dev() {
            return Err(invalid(
                "registry lock object changed or has multiple links",
            ));
        }
    }
    let claim = crate::file_lock::ExclusiveFileLock::try_acquire(file)?.ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::WouldBlock,
            "worktree history is being updated or reclaimed; retry after GC completes",
        )
    })?;
    regular_file(&path)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let named = fs::symlink_metadata(&path)?;
        if named.nlink() != 1 || named.ino() != metadata.ino() || named.dev() != metadata.dev() {
            return Err(invalid(
                "registry lock object changed while acquiring exclusion",
            ));
        }
    }
    Ok(claim)
}

/// Foreground creation waits briefly for another registrar or remover. Each
/// attempt repeats the lock object's type, identity and pathname checks. GC
/// keeps its nonblocking acquisition so it yields to an admitted foreground
/// operation rather than waiting while holding other cleanup resources.
pub(super) fn registration_lock(
    host_database: &Path,
    wait: Duration,
) -> io::Result<crate::file_lock::ExclusiveFileLock> {
    let deadline = Instant::now() + wait;
    loop {
        match registry_lock(host_database, true) {
            Ok(claim) => return Ok(claim),
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                #[cfg(all(test, any(target_os = "macos", target_os = "linux")))]
                tests::observe_registration_contention();
                let remaining = deadline.saturating_duration_since(Instant::now());
                if remaining.is_zero() {
                    return Err(io::Error::new(
                        io::ErrorKind::WouldBlock,
                        "worktree history coordination remained busy through the bounded registration wait; retry the command",
                    ));
                }
                std::thread::sleep(REGISTRATION_LOCK_RETRY.min(remaining));
            }
            Err(error) => return Err(error),
        }
    }
}
