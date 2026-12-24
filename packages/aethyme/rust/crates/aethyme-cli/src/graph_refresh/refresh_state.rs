//! The refresh lock and state directory.

use super::*;

pub(super) fn acquire_refresh_lock(repository: &GitRepo) -> Result<GraphRefreshLock, String> {
    let directory = graph_refresh_state_dir(repository)?;
    let path = directory.join("refresh.lock");
    let mut file = OpenOptions::new()
        .create(true)
        .read(true)
        .write(true)
        .truncate(false)
        .open(&path)
        .map_err(|error| format!("open graph refresh lock: {error}"))?;
    #[cfg(unix)]
    {
        // SAFETY: `file` is a live `File` opened above and still owned here,
        // so `as_raw_fd` yields a valid descriptor. `flock` takes the descriptor
        // by value and only sets an advisory lock on it; it dereferences
        // nothing and cannot invalidate the borrow.
        let result = unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) };
        if result != 0 {
            return Err("another graph refresh or recovery holds the repository lock".into());
        }
    }
    #[cfg(not(unix))]
    {
        return Err("transactional graph refresh requires Unix file locking".into());
    }
    file.set_len(0)
        .map_err(|error| format!("initialize graph refresh lock: {error}"))?;
    writeln!(file, "pid={}", std::process::id())
        .map_err(|error| format!("initialize graph refresh lock: {error}"))?;
    file.sync_all()
        .map_err(|error| format!("sync graph refresh lock: {error}"))?;
    Ok(GraphRefreshLock { file })
}

fn graph_refresh_state_dir(repository: &GitRepo) -> Result<PathBuf, String> {
    let canonical = repository
        .root()
        .canonicalize()
        .map_err(|error| format!("resolve graph refresh repository: {error}"))?;
    let key = sha256(canonical.to_string_lossy().as_bytes());
    let directory = repository
        .git_common_dir()
        .map_err(|error| error.to_string())?
        .join("aethyme-graph-refresh")
        .join(key);
    if let Ok(metadata) = std::fs::symlink_metadata(&directory)
        && (metadata.file_type().is_symlink() || !metadata.is_dir())
    {
        return Err("graph refresh state path must be a private directory".into());
    }
    std::fs::create_dir_all(&directory)
        .map_err(|error| format!("create graph refresh state directory: {error}"))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&directory, std::fs::Permissions::from_mode(0o700))
            .map_err(|error| format!("protect graph refresh state directory: {error}"))?;
    }
    Ok(directory)
}

pub(super) fn journal_path(repository: &GitRepo, digest: &str) -> Result<PathBuf, String> {
    Ok(graph_refresh_state_dir(repository)?.join(format!("{digest}.rollback.json")))
}
