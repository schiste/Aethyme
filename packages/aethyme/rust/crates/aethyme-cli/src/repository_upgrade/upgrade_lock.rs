//! The upgrade lock and state directory.

use super::*;

pub(super) struct UpgradeLock {
    pub(super) file: File,
}

#[cfg(unix)]
impl Drop for UpgradeLock {
    fn drop(&mut self) {
        // SAFETY: `self.file` is still owned by `self` for the duration of
        // `drop`, so the descriptor is valid. `flock` takes it by value and
        // dereferences nothing. Discarding the result is deliberate: an unlock
        // failure cannot be acted on here, and closing the descriptor releases
        // the lock.
        let _ = unsafe { libc::flock(self.file.as_raw_fd(), libc::LOCK_UN) };
    }
}

pub(super) fn acquire_upgrade_lock(repo: &Path) -> Result<UpgradeLock, String> {
    let common_dir = git_common_dir(repo)?;
    let state_dir = common_dir.join("aethyme-upgrades");
    ensure_private_directory(&state_dir)?;
    let lock_path = state_dir.join("upgrade.lock");
    let mut options = OpenOptions::new();
    options.create(true).read(true).write(true);
    #[cfg(unix)]
    options.custom_flags(libc::O_NOFOLLOW);
    let mut file = options
        .open(&lock_path)
        .map_err(|error| format!("open repository upgrade lock: {error}"))?;
    set_private_file_mode(&lock_path)?;
    #[cfg(unix)]
    {
        // SAFETY: `file` is a live `File` opened above and still owned here,
        // so `as_raw_fd` yields a valid descriptor. `flock` takes the descriptor
        // by value and only sets an advisory lock on it; it dereferences
        // nothing and cannot invalidate the borrow.
        let result = unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) };
        if result != 0 {
            return Err(
                "another repository upgrade or recovery holds the exclusive upgrade lock".into(),
            );
        }
    }
    #[cfg(not(unix))]
    {
        return Err("transactional repository upgrades require Unix file locking".into());
    }
    file.set_len(0)
        .map_err(|error| format!("initialize repository upgrade lock: {error}"))?;
    writeln!(file, "pid={}", std::process::id())
        .map_err(|error| format!("initialize repository upgrade lock: {error}"))?;
    file.sync_all()
        .map_err(|error| format!("sync repository upgrade lock: {error}"))?;
    Ok(UpgradeLock { file })
}

fn git_common_dir(repo: &Path) -> Result<PathBuf, String> {
    let path = PathBuf::from(git(repo, &["rev-parse", "--git-common-dir"])?);
    Ok(if path.is_absolute() {
        path
    } else {
        repo.join(path)
    })
}

pub(super) fn upgrade_state_dir(repo: &Path) -> Result<PathBuf, String> {
    let canonical = repo
        .canonicalize()
        .map_err(|error| format!("resolve repository root: {error}"))?;
    let worktree_key = sha256(&path_bytes(&canonical));
    let directory = git_common_dir(repo)?
        .join("aethyme-upgrades")
        .join(worktree_key);
    ensure_private_directory(&directory)?;
    Ok(directory)
}
