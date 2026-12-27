//! Records and stale pool temporaries.

use super::*;

impl Pass {
    pub(super) fn save_record(&mut self) {
        let temporary = self.temporary_name(&self.pool.clone());
        let saved = timed(&mut self.spent.record, || {
            self.entries
                .save(&self.pool, &temporary, super::super::now_ms())
        });
        if saved.is_err() {
            remove_temporary(&temporary);
            self.report.verification_record_write_failed = true;
        }
    }

    /// Remove temporaries an interrupted earlier pass left in the pool and
    /// its buckets.
    pub(super) fn sweep_pool_temporaries(&mut self) {
        let Ok(buckets) = fs::read_dir(&self.pool) else {
            return;
        };
        for bucket in buckets.flatten() {
            if !bucket.file_type().is_ok_and(|kind| kind.is_dir()) {
                self.remove_if_stale_temporary(&bucket.path());
                continue;
            }
            let Ok(entries) = fs::read_dir(bucket.path()) else {
                continue;
            };
            for entry in entries.flatten() {
                self.remove_if_stale_temporary(&entry.path());
            }
        }
    }

    /// Remove `path` if it is a regular file named like one of this pass's
    /// temporaries by a process that is no longer alive.
    pub(super) fn remove_if_stale_temporary(&mut self, path: &Path) -> bool {
        let Some(pid) = path
            .file_name()
            .and_then(|name| name.to_str())
            .and_then(temporary_owner)
        else {
            return false;
        };
        if pid == std::process::id() || process_alive(pid) {
            return false;
        }
        if !fs::symlink_metadata(path).is_ok_and(|metadata| metadata.is_file()) {
            return false;
        }
        match fs::remove_file(path) {
            Ok(()) => {
                self.report.stale_temporaries_removed += 1;
                true
            }
            Err(_) => false,
        }
    }

    pub(super) fn temporary_name(&mut self, directory: &Path) -> PathBuf {
        self.temp_counter += 1;
        directory.join(format!(
            ".aethyme-share-{}-{}.tmp",
            std::process::id(),
            self.temp_counter
        ))
    }
}
