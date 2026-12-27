//! Asking the watcher to watch a worktree.

use super::*;

/// True while a watcher holds `ready.lock`, which it takes only after it
/// has replaced the previous watcher's epoch and counters. The probe takes
/// the lock shared, so two probes never mistake each other for a watcher,
/// and a watcher that died released it with its last descriptor.
pub(super) fn watcher_is_alive(directory: &Path) -> bool {
    let Ok(file) = fs::File::open(directory.join(READY)) else {
        return false;
    };
    matches!(SharedFileLock::try_acquire(file), Ok(None))
}

pub(super) fn is_commit_id(base: &str) -> bool {
    matches!(base.len(), 40 | 64) && base.bytes().all(|byte| byte.is_ascii_hexdigit())
}

/// Say this worktree is of interest, so the watcher starts or keeps
/// watching it. The file holds the path; its modification time is the
/// last time anyone asked.
pub(super) fn request_watch(directory: &Path, key: &str, canonical: &Path) {
    let path = directory.join(WANTED).join(key);
    let fresh = fs::metadata(&path)
        .and_then(|metadata| metadata.modified())
        .ok()
        .and_then(|modified| modified.elapsed().ok())
        .is_some_and(|age| age < WANTED_REFRESH);
    if fresh {
        return;
    }
    let Some(text) = canonical.to_str() else {
        return;
    };
    hint(fs::create_dir_all(directory.join(WANTED)));
    hint(write_atomically(&path, text.as_bytes()));
}
