//! The marker of a reclaim in flight and its guard.

use super::*;

/// The process running a whole-root plan, as its in-flight marker names it.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct InFlightPlan {
    pub pid: u32,
    /// The process start time, which tells a reused pid from the holder.
    #[serde(default)]
    pub process_start: Option<u64>,
    pub started_at_ms: i64,
}

impl InFlightPlan {
    /// This process.
    pub fn current(now_ms: i64) -> Self {
        let pid = std::process::id();
        Self {
            pid,
            process_start: i32::try_from(pid)
                .ok()
                .and_then(crate::gates::process_start_time),
            started_at_ms: now_ms,
        }
    }
}

/// Whether the process a marker names is still the one that wrote it: the
/// same pid with the same start time. Without a start time, a live pid is
/// trusted only for [`IN_FLIGHT_UNVERIFIED_MAX_AGE_MS`]. A dead or reused pid
/// makes the marker stale, so a plan killed mid-run never wedges the next.
pub fn in_flight_holder_alive(holder: &InFlightPlan, now_ms: i64) -> bool {
    match holder.process_start {
        Some(start) => {
            let live = i32::try_from(holder.pid)
                .ok()
                .and_then(crate::gates::process_start_time);
            live == Some(start)
        }
        None => {
            crate::blockers::process_alive(i64::from(holder.pid))
                && now_ms.saturating_sub(holder.started_at_ms) < IN_FLIGHT_UNVERIFIED_MAX_AGE_MS
        }
    }
}

/// The outcome of claiming the whole-root plan marker.
#[derive(Debug)]
pub enum InFlightClaim {
    /// This plan holds the marker until the guard drops.
    Claimed(InFlightGuard),
    /// Another live plan holds it.
    HeldBy(InFlightPlan),
}

/// Removes the in-flight marker on drop, if it is still this plan's.
#[derive(Debug)]
pub struct InFlightGuard {
    pub(super) path: PathBuf,
    pub(super) holder: InFlightPlan,
}

impl Drop for InFlightGuard {
    fn drop(&mut self) {
        // A marker left behind is harmless: it names this process, so the next
        // plan treats it as stale once this process has exited.
        if read_in_flight(&self.path).as_ref() == Some(&self.holder)
            && let Err(error) = std::fs::remove_file(&self.path)
        {
            eprintln!("Warning: cannot remove the reclaim plan in-flight marker: {error}");
        }
    }
}

pub(super) fn read_in_flight(path: &Path) -> Option<InFlightPlan> {
    ensure_regular_snapshot(path).ok()?;
    serde_json::from_slice(&std::fs::read(path).ok()?).ok()
}
