//! Walking the outputs.

use super::*;

impl Pass {
    /// Whether at least seven in eight of the first large files of `root`,
    /// depth first, already share every block. One in eight may be the
    /// tool's own bookkeeping (pnpm writes `.pnpm/lock.yaml` itself). A root
    /// with too few large files is walked.
    pub(super) fn already_shared(&self, root: &Path) -> bool {
        let mut stack = vec![root.to_path_buf()];
        let mut sampled = 0_usize;
        let mut shared = 0_usize;
        while let Some(directory) = stack.pop() {
            let Ok(entries) = fs::read_dir(&directory) else {
                continue;
            };
            for entry in entries.flatten() {
                let Ok(file_type) = entry.file_type() else {
                    continue;
                };
                if file_type.is_dir() {
                    stack.push(entry.path());
                    continue;
                }
                if !file_type.is_file() {
                    continue;
                }
                let path = entry.path();
                let Ok(metadata) = fs::symlink_metadata(&path) else {
                    continue;
                };
                // Bytecode is never shared, so it says nothing about the
                // tool's other files.
                if metadata.len() < MIN_SHARED_FILE_BYTES
                    || link_count(&metadata) != 1
                    || is_python_bytecode(&path)
                {
                    continue;
                }
                sampled += 1;
                if unshared_bytes(&path) == Some(0) {
                    shared += 1;
                }
                if sampled - shared > ALREADY_SHARED_SAMPLE / 8 {
                    return false;
                }
                if sampled >= ALREADY_SHARED_SAMPLE {
                    return true;
                }
            }
            if Instant::now() >= self.deadline {
                return false;
            }
        }
        false
    }

    pub(super) fn walk(&mut self, root: &Path, tick: &mut dyn FnMut() -> bool) {
        let device = device_of(root);
        let mut stack = vec![root.to_path_buf()];
        while let Some(directory) = stack.pop() {
            let Ok(entries) = fs::read_dir(&directory) else {
                continue;
            };
            for entry in entries.flatten() {
                if self.should_stop(tick) {
                    return;
                }
                let Ok(file_type) = entry.file_type() else {
                    continue;
                };
                let path = entry.path();
                if file_type.is_dir() {
                    // Stay on the root's volume: a mount point inside an
                    // output is not this checkout's bytes.
                    if device.is_none() || device_of(&path) == device {
                        stack.push(path);
                    }
                    continue;
                }
                if !file_type.is_file() {
                    continue;
                }
                if self.remove_if_stale_temporary(&path) {
                    continue;
                }
                let Ok(metadata) = fs::symlink_metadata(&path) else {
                    continue;
                };
                self.visit(&path, &metadata);
            }
        }
    }

    fn should_stop(&mut self, tick: &mut dyn FnMut() -> bool) -> bool {
        if self.stop.is_some() {
            return true;
        }
        let now = Instant::now();
        if now >= self.deadline {
            self.stop = Some("the output-sharing time budget ran out".into());
            return true;
        }
        if now.duration_since(self.last_tick) >= TICK_INTERVAL {
            self.last_tick = now;
            if !tick() {
                self.stop = Some("the shared-cache lease could not be renewed".into());
                return true;
            }
        }
        false
    }

    fn visit(&mut self, path: &Path, metadata: &fs::Metadata) {
        self.report.files_scanned += 1;
        self.report.bytes_scanned += metadata.len();
        let unshared = match timed(&mut self.spent.sizing, || unshared_bytes(path)) {
            Some(bytes) => bytes,
            None => {
                self.estimated = true;
                allocated_bytes(metadata)
            }
        };
        self.unique_before = self.unique_before.saturating_add(unshared);
        if metadata.len() < MIN_SHARED_FILE_BYTES {
            self.unique_after = self.unique_after.saturating_add(unshared);
            return;
        }
        if unshared == 0 {
            self.report.files_already_shared += 1;
            return;
        }
        if link_count(metadata) != 1 {
            self.report.files_left_alone += 1;
            self.unique_after = self.unique_after.saturating_add(unshared);
            return;
        }
        if is_python_bytecode(path) {
            self.report.files_skipped_bytecode += 1;
            self.report.bytes_skipped_bytecode += metadata.len();
            self.unique_after = self.unique_after.saturating_add(unshared);
            return;
        }
        match self.share_file(path, metadata) {
            Ok(Shared::FromPool) => {
                self.report.files_cloned_from_pool += 1;
                self.report.bytes_cloned_from_pool += metadata.len();
            }
            Ok(Shared::IntoPool) => {
                self.report.files_added_to_pool += 1;
                self.report.bytes_added_to_pool += metadata.len();
            }
            Ok(Shared::LeftAlone) => {
                self.report.files_left_alone += 1;
                self.unique_after = self.unique_after.saturating_add(unshared);
            }
            Err(error) => {
                self.report.files_failed += 1;
                self.unique_after = self.unique_after.saturating_add(unshared);
                if clone_unsupported(&error) {
                    self.stop = Some(format!("a clone failed, so sharing stopped: {error}"));
                }
            }
        }
    }
}
