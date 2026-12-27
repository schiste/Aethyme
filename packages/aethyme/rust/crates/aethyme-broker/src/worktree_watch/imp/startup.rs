//! Starting the watcher thread.

use super::*;

/// Every requested worktree: key, path and time since it was last asked about.
pub(super) fn wanted(directory: &Path) -> Vec<(String, PathBuf, Duration)> {
    let Ok(entries) = fs::read_dir(directory.join(WANTED)) else {
        return Vec::new();
    };
    entries
        .flatten()
        .filter_map(|entry| {
            let key = entry.file_name().into_string().ok()?;
            if key.starts_with('.') {
                return None;
            }
            let age = entry.metadata().ok()?.modified().ok()?.elapsed().ok()?;
            let path = PathBuf::from(fs::read_to_string(entry.path()).ok()?);
            Some((key, path, age))
        })
        .collect()
}

/// What a running watcher holds. Commands trust the directory only while
/// `ready.lock` is held, and it is taken only after the new epoch is on
/// disk.
pub(crate) struct Started {
    pub(super) _lock: ExclusiveFileLock,
    pub(super) _ready: ExclusiveFileLock,
    pub(crate) epoch: String,
}

/// Take the watcher's locks and start a new epoch. `None` when another
/// watcher holds the lock, or `stop` was set while waiting for it.
pub(crate) fn start(directory: &Path, stop: &AtomicBool) -> io::Result<Option<Started>> {
    for name in [WANTED, SEEN, ANSWERS, CLAIMS] {
        fs::create_dir_all(directory.join(name))?;
    }
    crate::host_state::protect_host_state_path(directory, true)?;
    // Probes hold the lock shared for an instant, so retry briefly.
    let mut lock = None;
    for _ in 0..50 {
        lock = ExclusiveFileLock::try_acquire(open_lock_file(&directory.join(LOCK))?)?;
        if lock.is_some() || stop.load(Ordering::Relaxed) {
            break;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    let Some(lock) = lock else {
        return Ok(None);
    };
    // A new epoch outdates every counter, claim and answer of earlier
    // watchers. Counters and claims are removed outright; only this
    // watcher writes counters, and a claim naming an old epoch is inert.
    for folder in [SEEN, CLAIMS] {
        for entry in fs::read_dir(directory.join(folder))?.flatten() {
            hint(fs::remove_file(entry.path()));
        }
    }
    remove_stale_temporaries(directory);
    let epoch = format!("{}-{}", std::process::id(), now_ms());
    write_atomically(&directory.join(EPOCH), epoch.as_bytes())?;
    // Only now may a command trust what it reads here. Between taking
    // `watch.lock` and this point the directory still held the previous
    // watcher's epoch and counters, and a command that believed a watcher
    // was alive would have reused an answer from before that watcher died.
    let mut ready = None;
    for _ in 0..250 {
        ready = ExclusiveFileLock::try_acquire(open_lock_file(&directory.join(READY))?)?;
        if ready.is_some() || stop.load(Ordering::Relaxed) {
            break;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    let Some(ready) = ready else {
        return Ok(None);
    };
    Ok(Some(Started {
        _lock: lock,
        _ready: ready,
        epoch,
    }))
}
