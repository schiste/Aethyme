//! Repairing or removing the layout of one checkout key.

use super::*;

impl Run<'_, '_> {
    /// Recreate a missing marker directory, with both locks held. Creating
    /// the directory leaves the lock files (and so the inodes any opener
    /// holds) alone, so it cannot race an admission opening the lock; the
    /// alternative, removing the lock file, would.
    pub(super) fn repair_layout(&mut self, marker_dir: &Path) {
        if self.limits.apply {
            if super::super::super::ensure_real_directory(marker_dir).is_err() {
                self.report.failed += 1;
                return;
            }
            if sync_directory(self.runtime_dir).is_err() {
                self.report.failed += 1;
            }
        }
        self.report.layout_repaired += 1;
    }

    pub(super) fn try_lock(&mut self, path: &Path, expected: bool) -> LockTry {
        if !expected {
            return LockTry::Absent;
        }
        let file = match open_existing_lock_readwrite(path) {
            Ok(file) => file,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return LockTry::Absent,
            Err(_) => {
                self.report.failed += 1;
                return LockTry::Failed;
            }
        };
        match super::super::super::ExclusiveFileLock::try_acquire(file) {
            Ok(Some(lock)) => {
                if super::super::super::verify_named_lock_file(path, &lock.file).is_err() {
                    self.report.failed += 1;
                    return LockTry::Failed;
                }
                LockTry::Got(lock)
            }
            Ok(None) => {
                self.report.kept_live += 1;
                LockTry::Held
            }
            Err(_) => {
                self.report.failed += 1;
                LockTry::Failed
            }
        }
    }

    /// Remove marker directory, checkout lock and init lock, in that order,
    /// while holding both locks (see the module documentation).
    pub(super) fn remove_layout(
        &mut self,
        marker_dir: &Path,
        lock_path: &Path,
        init_path: &Path,
        lock: Option<super::super::super::ExclusiveFileLock>,
        init: super::super::super::ExclusiveFileLock,
    ) {
        let marker_dir_exists = path_exists(marker_dir).unwrap_or(true);
        let files = usize::from(marker_dir_exists) + usize::from(lock.is_some()) + 1;
        // A layout is removed whole or not at all: it needs room for all of
        // its files under the cap and the key's permits.
        if !self.may_remove(files as u64) {
            return;
        }
        if self.limits.apply {
            if marker_dir_exists {
                // Fails when anything appeared since the inventory: kept.
                if fs::remove_dir(marker_dir).is_err() {
                    self.report.failed += 1;
                    return;
                }
            }
            if let Some(lock) = &lock
                && (super::super::super::verify_named_lock_file(lock_path, &lock.file).is_err()
                    || fs::remove_file(lock_path).is_err())
            {
                self.report.failed += 1;
                return;
            }
            if super::super::super::verify_named_lock_file(init_path, &init.file).is_err()
                || fs::remove_file(init_path).is_err()
            {
                self.report.failed += 1;
                return;
            }
            if sync_directory(self.runtime_dir).is_err() {
                self.report.failed += 1;
            }
        }
        self.report.layout_removed += 1;
        for _ in 0..files {
            self.removed_one_file();
        }
    }
}
