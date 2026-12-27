//! Remembering a probe, and the newest time it saw.

use super::*;

impl WorktreeActivity {
    /// The newest evidence: the index, HEAD or a changed file.
    pub(crate) fn newest_ms(&self) -> i64 {
        self.status
            .newest_ms
            .map_or(self.metadata_ms, |changed| changed.max(self.metadata_ms))
    }
}

pub(super) fn remember_probe(worktree: &Path, timed_out: bool) {
    LAST_PROBE.with(|last| {
        *last.borrow_mut() = Some((worktree.to_path_buf(), Instant::now(), timed_out));
    });
}

/// Whether this thread probed `worktree` just before, as a telemetry key.
pub(crate) fn probed_just_before(worktree: &Path) -> &'static str {
    LAST_PROBE.with(|last| match last.borrow().as_ref() {
        Some((path, ended, timed_out))
            if path == worktree && ended.elapsed() <= PROBED_JUST_BEFORE =>
        {
            if *timed_out {
                "after_timed_out_probe"
            } else {
                "after_probe"
            }
        }
        _ => "no_probe",
    })
}

pub(super) fn mtime_ms(path: &Path) -> Option<i64> {
    let modified = std::fs::symlink_metadata(path).ok()?.modified().ok()?;
    let since = modified.duration_since(UNIX_EPOCH).ok()?;
    i64::try_from(since.as_millis()).ok()
}
