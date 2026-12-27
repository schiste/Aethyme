//! The runtime directory and small named locks.

use super::*;

pub(super) fn repository_runtime_directory(main_root: &Path) -> io::Result<std::path::PathBuf> {
    let root = main_root.canonicalize()?;
    let state_dir = root.join(".aethyme");
    ensure_real_directory(&state_dir)?;
    let run_dir = state_dir.join("run");
    ensure_real_directory(&run_dir)?;
    let canonical_run = run_dir.canonicalize()?;
    if canonical_run != run_dir || !canonical_run.starts_with(&root) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!(
                "broker runtime path is not a real directory under the primary repository: {}",
                run_dir.display()
            ),
        ));
    }

    Ok(canonical_run)
}

/// Open the lock that orders `command-metrics.jsonl` appends (shared) against
/// the GC trim that replaces that log (exclusive). It lives in `.aethyme/run`,
/// not beside the log, and is never unlinked, so every holder locks one inode.
pub(crate) fn open_command_metrics_lock(main_root: &Path) -> io::Result<File> {
    let path = repository_runtime_lock_path(main_root, "command-metrics.lock")?;
    let file = open_lock_file_nofollow(&path)?;
    verify_named_lock_file(&path, &file)?;
    Ok(file)
}

/// Open the stable rendezvous file for one gate-verdict cache shard. The
/// repository owns a fixed number of files, independent of verdict retention.
pub(crate) fn open_gate_verdict_lock(main_root: &Path, shard: u16) -> io::Result<File> {
    let path = repository_runtime_lock_path(main_root, &format!("gate-verdict-{shard:03x}.lock"))?;
    let file = open_lock_file_nofollow(&path)?;
    verify_named_lock_file(&path, &file)?;
    Ok(file)
}

/// Claim one complete CLI scheduling pass, including repository watches.
/// The file remains persistent so a second inode cannot split ownership.
pub(crate) fn acquire_pr_watch_tick_lock(main_root: &Path) -> io::Result<ExclusiveFileLock> {
    let path = repository_runtime_lock_path(main_root, "pr-watch-tick.lock")?;
    let file = open_lock_file_nofollow(&path)?;
    let lock = ExclusiveFileLock::try_acquire(file)?.ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::WouldBlock,
            "another PR watch tick is running; retry after it finishes",
        )
    })?;
    if repository_runtime_lock_path(main_root, "pr-watch-tick.lock")? != path {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "broker PR watch lock path changed while it was acquired",
        ));
    }
    verify_named_lock_file(&path, &lock.file)?;
    Ok(lock)
}
