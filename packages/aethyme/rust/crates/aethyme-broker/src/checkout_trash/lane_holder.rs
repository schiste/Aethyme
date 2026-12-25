//! Who holds the catch-up lane.

use super::*;

/// Holder-line prefix naming the repository whose catch-up lane holds the
/// lane lock.
pub(super) const CATCHUP_LANE_REPOSITORY_PREFIX: &str = "repository ";

/// Who a catch-up lane lock's holder line names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct CatchupLaneHolder {
    pub(crate) pid: i64,
    /// `None` for a line written by something other than a lane (an older
    /// release's probe wrote `pid <n> since <ms>` alone).
    pub(crate) repository: Option<PathBuf>,
}

impl CatchupLaneHolder {
    /// The named process still exists.
    pub(crate) fn alive(&self) -> bool {
        crate::blockers::process_alive(self.pid)
    }
}

/// What a probe of a catch-up lane lock found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum CatchupLaneProbe {
    /// Nobody holds the lock: no lane, whatever its holder line says (a
    /// lane killed without running its drop leaves its line behind).
    Free,
    /// Someone holds the lock; its holder line, if it has one.
    Held(Option<CatchupLaneHolder>),
}

/// Probe the lane lock at `path`: a non-blocking take that writes nothing
/// and is released at once, then, only when the lock is held, its holder
/// line. A missing directory reads as free; any other failure to open or
/// lock reads as held by an unknown holder, so a probe never mistakes
/// trouble for a free lane.
///
/// Like [`try_catchup_lane_lock`], a lock taken on a file the idle-lock
/// reaper has since unlinked proves nothing: the probe checks that `path`
/// still names the locked file and probes again otherwise (counter
/// `checkout_lane_lock_take_path_retry`). One that keeps losing the race
/// reads as held (counter `checkout_lane_lock_take_retries_exhausted`).
pub(crate) fn probe_catchup_lane_lock(path: &Path) -> CatchupLaneProbe {
    for _ in 0..LANE_LOCK_REOPEN_ATTEMPTS {
        let opened = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(path);
        match opened.map(crate::file_lock::ExclusiveFileLock::try_acquire) {
            Ok(Ok(Some(free))) => {
                run_after_lane_lock_hook();
                if free.names_path(path) {
                    return CatchupLaneProbe::Free;
                }
                crate::phase_telemetry::add("checkout_lane_lock_take_path_retry", Duration::ZERO);
            }
            // No directory for it: nobody can hold it.
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return CatchupLaneProbe::Free;
            }
            Ok(Ok(None)) | Ok(Err(_)) | Err(_) => {
                return CatchupLaneProbe::Held(catchup_lane_holder(path));
            }
        }
    }
    crate::phase_telemetry::add("checkout_lane_lock_take_retries_exhausted", Duration::ZERO);
    CatchupLaneProbe::Held(catchup_lane_holder(path))
}

/// The holder line of the lane lock at `path`, read without taking the
/// lock; `None` when it is empty, missing or unreadable. Meaningful only
/// while the lock is held ([`probe_catchup_lane_lock`]).
pub(crate) fn catchup_lane_holder(path: &Path) -> Option<CatchupLaneHolder> {
    let text = std::fs::read_to_string(path).ok()?;
    let pid = text.lines().find_map(|line| {
        line.strip_prefix("pid ")?
            .split_whitespace()
            .next()?
            .parse()
            .ok()
    })?;
    let repository = text.lines().find_map(|line| {
        line.strip_prefix(CATCHUP_LANE_REPOSITORY_PREFIX)
            .map(PathBuf::from)
    });
    Some(CatchupLaneHolder { pid, repository })
}
