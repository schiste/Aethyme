//! Where intents are and reading the pending one.

use super::*;

pub(crate) fn intent_path(directory: &Path, session_id: i64) -> Result<PathBuf, String> {
    if session_id <= 0 {
        return Err("archive cleanup intent session id must be positive".into());
    }
    Ok(directory.join(format!("{session_id}.json")))
}

/// The intent directory is rooted at the broker's primary repository, not a
/// candidate worktree or the archive. That keeps the record available after a
/// partial worktree removal and outside the archive's frozen file set.
pub(crate) fn intent_directory(main_root: &Path) -> PathBuf {
    main_root.join(INTENT_DIRECTORY_RELATIVE)
}

/// Read one session's pending intent from the authoritative repository root.
/// Missing state is the only empty result; malformed or uninspectable state
/// must retain the candidate.
pub(crate) fn read_pending_for_session(
    main_root: &Path,
    session_id: i64,
    deadline: Instant,
) -> Result<Option<ArchiveCleanupIntent>, String> {
    if session_id <= 0 {
        return Err("archive cleanup intent session id must be positive".into());
    }
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    {
        read_pending_for_session_unix(main_root, session_id, deadline)
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    {
        read_pending_for_session_other(main_root, session_id, deadline)
    }
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
fn read_pending_for_session_other(
    main_root: &Path,
    session_id: i64,
    deadline: Instant,
) -> Result<Option<ArchiveCleanupIntent>, String> {
    let mut directory = main_root.to_path_buf();
    for component in [".aethyme", "run", "archive-cleanup-intents"] {
        check_deadline(deadline)?;
        directory.push(component);
        match fs::symlink_metadata(&directory) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => {
                return Err(format!(
                    "cannot inspect archive cleanup intent directory: {error}"
                ));
            }
            Ok(metadata) if metadata.is_dir() && !metadata.file_type().is_symlink() => {}
            Ok(_) => return Err("archive cleanup intent path is not a real directory".into()),
        }
    }
    let path = intent_path(&directory, session_id)?;
    check_deadline(deadline)?;
    match fs::symlink_metadata(&path) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(format!("cannot inspect archive cleanup intent: {error}")),
        Ok(_) => Err("archive cleanup intents require no-follow file support".into()),
    }
}
