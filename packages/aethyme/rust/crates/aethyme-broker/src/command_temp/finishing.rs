//! Ending a run.

use super::*;

impl CommandTemp {
    /// End the run. Only the directory this guard created (same device and
    /// inode) is considered: when it is empty it goes with one `rmdir`, its
    /// alias too; otherwise it stays, alias included, and a marker in the
    /// done container hands it to the retirement run.
    pub(super) fn finish(&mut self) {
        let _span = crate::phase_telemetry::span("command_temp_finish");
        let run = self.run_dir();
        let same = std::fs::symlink_metadata(&run).is_ok_and(|metadata| {
            metadata.is_dir() && (metadata.dev(), metadata.ino()) == (self.device, self.inode)
        });
        if !same {
            crate::phase_telemetry::add("command_temp_kept_changed", Duration::ZERO);
            return;
        }
        // `rmdir` removes only an empty directory: nothing is unlinked.
        if std::fs::remove_dir(&run).is_ok() {
            if let Some(alias) = self.alias.take() {
                remove_alias(&alias, &run);
            }
            crate::phase_telemetry::add("command_temp_removed_empty", Duration::ZERO);
            return;
        }
        let (bytes, complete) =
            crate::session_scratch::measure(&run, Instant::now() + FINISH_MEASURE_BUDGET);
        let marker = FinishedMarker {
            device: self.device,
            inode: self.inode,
            alias: self.alias.take(),
            bytes,
            complete,
        };
        match write_marker(&self.scratch, &self.name, &marker) {
            Ok(()) => {
                crate::phase_telemetry::add("command_temp_finished", Duration::ZERO);
                // After the marker, never before: the retirement pass clears
                // a signal before it lists the done container.
                match crate::session_scratch::signal_finished_run(&self.scratch) {
                    Some(true) => {
                        crate::phase_telemetry::add("command_temp_finish_signaled", Duration::ZERO);
                    }
                    Some(false) => crate::phase_telemetry::add(
                        "command_temp_finish_signal_failed",
                        Duration::ZERO,
                    ),
                    None => {}
                }
                if marker.large() {
                    RETIREMENT_WANTED.store(true, Ordering::Release);
                }
            }
            // Left unmarked: the session's own retirement removes it.
            Err(_) => crate::phase_telemetry::add("command_temp_finish_failed", Duration::ZERO),
        }
    }
}

/// Whether this process runs inside a run of the session scratch
/// `scratch`: it was given a command temp directory (`marker`), it is still
/// its `TMPDIR`, and it resolves into this scratch's live container. A run
/// of another session, or a stale marker, does not count.
pub(super) fn runs_inside(
    scratch: &Path,
    marker: Option<&std::ffi::OsStr>,
    tmpdir: Option<&std::ffi::OsStr>,
) -> bool {
    let (Some(marker), Some(tmpdir)) = (marker, tmpdir) else {
        return false;
    };
    if marker != tmpdir {
        return false;
    }
    let live = std::fs::canonicalize(scratch.join(LIVE_CONTAINER));
    let run = std::fs::canonicalize(tmpdir);
    matches!((live, run), (Ok(live), Ok(run)) if run.parent() == Some(live.as_path()))
}
