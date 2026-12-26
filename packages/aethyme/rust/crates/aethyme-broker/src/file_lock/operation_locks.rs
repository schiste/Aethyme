//! Environment and session command locks.

use super::*;

/// Serialize one environment's external lifecycle effects. The lock lives
/// outside the removable environment directory and is never unlinked. Process
/// exit releases ownership, so an interrupted destroy can safely resume.
pub(crate) fn try_acquire_environment_operation_lock(
    root: &Path,
    env_id: &str,
) -> io::Result<ExclusiveFileLock> {
    use sha2::{Digest, Sha256};
    std::fs::create_dir_all(root)?;
    let root = root.canonicalize()?;
    let directory = root.join("operation-locks");
    ensure_real_directory(&directory)?;
    let name = format!("{:x}.lock", Sha256::digest(env_id.as_bytes()));
    let path = directory.join(name);
    let file = open_lock_file_nofollow(&path)?;
    let lock = ExclusiveFileLock::try_acquire(file)?.ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::WouldBlock,
            format!("environment {env_id} has a lifecycle operation in progress; retry after it finishes"),
        )
    })?;
    verify_named_lock_file(&path, &lock.file)?;
    Ok(lock)
}

/// Claim the cooperative commit lane for one session without serializing
/// commits from other worktrees through the repository-wide Git write lock.
/// The lock file is unlinked only under its own lock, a day after the session
/// was cleaned (`session_run_files`), and a contender checks after locking
/// that the path still names its file, so two never hold it at once. A busy lane refuses immediately; it never queues behind a
/// commit hook that may be waiting for another repository operation.
pub(crate) fn try_acquire_session_commit_lock(
    main_root: &Path,
    session_id: i64,
) -> io::Result<ExclusiveFileLock> {
    try_session_command(main_root, session_id, "commit")
}

impl ExclusiveFileLock {
    /// Only submissions for the same session contend. Its ordinary Git writes
    /// and unrelated sessions do not wait behind a running gate.
    pub(crate) fn for_submission(main_root: &Path, session_id: i64) -> io::Result<Self> {
        try_session_command(main_root, session_id, "submit")
    }
}

fn try_session_command(
    main_root: &Path,
    session_id: i64,
    command: &'static str,
) -> io::Result<ExclusiveFileLock> {
    if session_id <= 0 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("session {command} lock requires a positive session id"),
        ));
    }
    let name = format!("session-{command}-{session_id}.lock");
    let path = repository_runtime_lock_path(main_root, &name)?;
    let file = open_lock_file_nofollow(&path)?;
    let lock = ExclusiveFileLock::try_acquire(file)?.ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::WouldBlock,
            format!("another broker {command} is running for session {session_id}"),
        )
    })?;
    if repository_runtime_lock_path(main_root, &name)? != path {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("broker session {command} lock path changed while it was acquired"),
        ));
    }
    verify_named_lock_file(&path, &lock.file)?;
    Ok(lock)
}
