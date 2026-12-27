//! What one run resolved and whether it still holds.

use super::*;

/// One installed resolution and what the run has seen since.
pub(crate) struct RunState {
    pub(crate) resolution: CleanupConfigResolution,
    /// The working-copy stamps, refreshed when only an mtime moved.
    pub(super) stamps: Mutex<Vec<Option<FileStamp>>>,
    /// The working copy changed during the run: read it from now on.
    pub(super) changed: AtomicBool,
    /// `[cleanup] venv_markers` of the default branch's tip, read once per
    /// run on the first calling thread.
    pub(super) tip_venv_markers: std::sync::OnceLock<Result<Vec<String>, ()>>,
    /// The tip-only markers were counted in the phase metrics.
    pub(super) tip_venv_markers_counted: AtomicBool,
}

impl RunState {
    pub(super) fn new(resolution: CleanupConfigResolution) -> Self {
        let stamps = Mutex::new(resolution.working_stamps.clone());
        Self {
            resolution,
            stamps,
            changed: AtomicBool::new(false),
            tip_venv_markers: std::sync::OnceLock::new(),
            tip_venv_markers_counted: AtomicBool::new(false),
        }
    }

    /// Whether the working copy's config changed since the resolution: a
    /// stat per file, and a hash only when a file kept its size but its
    /// mtime moved. Once changed, it stays changed for the run (counted
    /// once).
    pub(super) fn working_copy_changed(&self, main_root: &Path) -> bool {
        if self.changed.load(Ordering::Acquire) {
            return true;
        }
        let changed = self.stamps_moved(main_root);
        if changed && !self.changed.swap(true, Ordering::AcqRel) {
            crate::phase_telemetry::add(
                "cleanup_config_source_working_copy_changed_during_run",
                Duration::ZERO,
            );
        }
        changed
    }

    /// [`Self::working_copy_changed`]'s comparison, without the sticky flag.
    fn stamps_moved(&self, main_root: &Path) -> bool {
        let Ok(mut stamps) = self.stamps.lock() else {
            return true;
        };
        let relpaths = aethyme_config::candidate_relpaths("config");
        if stamps.len() != relpaths.len() {
            return true;
        }
        for (relpath, recorded) in relpaths.iter().zip(stamps.iter_mut()) {
            let path = main_root.join(relpath);
            let now = match std::fs::symlink_metadata(&path) {
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
                Ok(metadata) if metadata.is_file() => {
                    Some((metadata.len(), metadata.modified().ok()))
                }
                _ => return true,
            };
            match (recorded.as_mut(), now) {
                (None, None) => {}
                (Some(stamp), Some((len, modified)))
                    if stamp.len == len && stamp.modified == modified => {}
                (Some(stamp), Some((len, modified))) if stamp.len == len => {
                    let repo = crate::GitRepo::at_known_root(main_root);
                    match repo.hash_file_as(relpath, &path) {
                        Ok(blob) if blob == stamp.blob => stamp.modified = modified,
                        _ => return true,
                    }
                }
                _ => return true,
            }
        }
        false
    }
}
