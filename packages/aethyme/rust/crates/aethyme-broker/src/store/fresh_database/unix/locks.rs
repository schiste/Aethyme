//! Bootstrap and binding locks.

use super::*;

pub(super) fn acquire_bootstrap_lock(paths: &DbPaths) -> Result<File, BrokerError> {
    verify_parent(paths)?;
    let mut options = OpenOptions::new();
    options
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC | libc::O_NONBLOCK);
    let file = options
        .open(&paths.lock_path)
        .map_err(|source| io_error(&paths.lock_path, source))?;
    let metadata = file
        .metadata()
        .map_err(|source| io_error(&paths.lock_path, source))?;
    let identity = checked_private_file(&metadata, 1, "bootstrap lock")?;
    if metadata.len() != 0 {
        return Err(refusal("bootstrap lock file contains unexpected bytes"));
    }
    verify_named_file(&paths.lock_path, identity, 1, "bootstrap lock")?;
    let deadline = Instant::now() + FRESH_DATABASE_LOCK_TIMEOUT;
    loop {
        match file.try_lock() {
            Ok(()) => break,
            Err(std::fs::TryLockError::WouldBlock) if Instant::now() < deadline => {
                thread::sleep(Duration::from_millis(20));
            }
            Err(std::fs::TryLockError::WouldBlock) => {
                return Err(refusal(
                    "fresh repository database bootstrap lock was busy for five seconds",
                ));
            }
            Err(std::fs::TryLockError::Error(source)) => {
                return Err(io_error(&paths.lock_path, source));
            }
        }
    }
    verify_parent(paths)?;
    verify_named_file(&paths.lock_path, identity, 1, "bootstrap lock")?;
    Ok(file)
}

pub(in super::super) fn acquire_repository_binding_lock(
    repo_root: &Path,
    requested_db_path: &Path,
) -> Result<File, BrokerError> {
    let paths = prepare_paths(repo_root, requested_db_path)?;
    acquire_bootstrap_lock(&paths)
}

pub(in super::super) fn acquire_repository_binding_lock_for_explicit_recovery(
    repo_root: &Path,
    requested_db_path: &Path,
) -> Result<File, BrokerError> {
    let paths = prepare_paths_for_explicit_recovery(repo_root, requested_db_path)?;
    if lstat_optional(&paths.final_path)?.is_none() {
        return Err(refusal(
            "explicit repository binding recovery requires an existing broker database",
        ));
    }
    if lstat_optional(&paths.stage_path)?.is_some() {
        return Err(refusal(
            "explicit repository binding recovery refuses an unfinished fresh database stage",
        ));
    }
    let lock = acquire_bootstrap_lock(&paths)?;
    verify_parent(&paths)?;
    if lstat_optional(&paths.final_path)?.is_none() || lstat_optional(&paths.stage_path)?.is_some()
    {
        return Err(refusal(
            "broker database names changed while waiting for explicit recovery",
        ));
    }
    let header = read_header(&paths)?;
    if header.binding.is_none() {
        return Err(refusal(
            "explicit repository binding recovery requires a current schema-54 binding row",
        ));
    }
    Ok(lock)
}
