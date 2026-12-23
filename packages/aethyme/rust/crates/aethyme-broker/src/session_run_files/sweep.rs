//! Bounded, paced removal of matching files in one directory.

use std::io;
use std::path::Path;
use std::time::{Duration, Instant, SystemTime};

#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize)]
pub(super) struct Swept {
    pub(super) removed: usize,
    /// Files of this kind that are not due.
    pub(super) kept: usize,
    /// Locks somebody held, or that changed since they were judged.
    pub(super) in_use: usize,
    pub(super) failed: usize,
    /// A limit ended the sweep: the next run continues.
    pub(super) stopped: bool,
}

/// Remove files of `directory` until `cap` were tried. `due` answers `None`
/// for a file of another kind and whether to remove one of this kind;
/// `remove` answers whether the file is gone. A symlink in place of the
/// directory is not followed.
pub(super) fn sweep(
    directory: &Path,
    cap: usize,
    deadline: Instant,
    due: impl Fn(&str, &Path) -> Option<bool>,
    remove: impl Fn(&Path) -> io::Result<bool>,
) -> Swept {
    let mut swept = Swept::default();
    if !std::fs::symlink_metadata(directory).is_ok_and(|meta| meta.is_dir()) {
        return swept;
    }
    let Ok(entries) = std::fs::read_dir(directory) else {
        swept.failed += 1;
        return swept;
    };
    let mut tried = 0usize;
    for entry in entries.flatten() {
        let (name, path) = (entry.file_name(), entry.path());
        match name.to_str().and_then(|name| due(name, &path)) {
            None => continue,
            Some(false) => {
                swept.kept += 1;
                continue;
            }
            Some(true) => {}
        }
        if tried >= cap
            || Instant::now() >= deadline
            || !crate::gc::unattended_pacing::before_unattended_unlink(Some(deadline))
        {
            swept.stopped = true;
            break;
        }
        tried += 1;
        match remove(&path) {
            Ok(true) => {
                swept.removed += 1;
                crate::gc::unattended_pacing::after_unattended_unlink(0);
            }
            Ok(false) => swept.in_use += 1,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(_) => swept.failed += 1,
        }
    }
    swept
}

/// Unlink a lock file nobody holds, under its own lock. False when it is
/// held, younger than `min_age`, or no longer the file that was opened.
pub(super) fn remove_idle_lock(path: &Path, min_age: Duration) -> io::Result<bool> {
    if !is_file_older_than(path, min_age) {
        return Ok(false);
    }
    // Never creates: a file removed since the listing stays removed.
    let file = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(path)?;
    let Some(lock) = crate::file_lock::ExclusiveFileLock::try_acquire(file)? else {
        return Ok(false);
    };
    // Judged again under the lock, which keeps the path from changing: the
    // only way to unlink or replace the file needs this lock.
    if !lock.names_path(path) || !is_file_older_than(path, min_age) {
        return Ok(false);
    }
    std::fs::remove_file(path)?;
    drop(lock);
    Ok(true)
}

/// A regular file (never a link) last modified at least `age` ago.
pub(super) fn is_file_older_than(path: &Path, age: Duration) -> bool {
    std::fs::symlink_metadata(path)
        .ok()
        .filter(|meta| meta.file_type().is_file())
        .and_then(|meta| SystemTime::now().duration_since(meta.modified().ok()?).ok())
        .is_some_and(|since| since >= age)
}
