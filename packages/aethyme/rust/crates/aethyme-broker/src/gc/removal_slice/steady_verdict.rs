//! Whether and when steady removal continues.

use super::*;

/// The wait after the `streak`-th consecutive steady slice that finished
/// the lap (or could not move it) with nothing removed: 5, 10, 20, then 30
/// minutes.
pub(in super::super) fn steady_idle_retry_ms(streak: u32) -> i64 {
    let doublings = streak.saturating_sub(1).min(3);
    (ARTIFACT_WORKER_STEADY_IDLE_RETRY_MS << doublings)
        .min(ARTIFACT_WORKER_STEADY_IDLE_RETRY_MAX_MS)
}

/// The wait before the next steady slice, before the stop's own floor
/// ([`capacity_stop_retry_ms`]): a minute after a removal, the short lock
/// back-off when the GC lock was contended, a minute while the lap is
/// unfinished and still moving, otherwise (the lap ended, or did not move)
/// the idle ladder.
pub(in super::super) fn steady_removal_retry_ms(
    removed: usize,
    lock_contended: bool,
    lap_idle: bool,
    idle_streak: u32,
) -> i64 {
    if removed > 0 {
        ARTIFACT_WORKER_STEADY_REMOVED_RETRY_MS
    } else if lock_contended {
        ARTIFACT_WORKER_CAPACITY_REMOVAL_LOCK_BUSY_RETRY_MS
    } else if !lap_idle {
        ARTIFACT_WORKER_STEADY_LAP_UNFINISHED_RETRY_MS
    } else {
        steady_idle_retry_ms(idle_streak)
    }
}

/// Whether a steady slice that removed nothing counts toward the idle
/// back-off: its passes reached the end of the lap, or none of them moved
/// the lap cursor or judged anything (an inventory that cannot progress must
/// not wake the worker every minute).
pub(in super::super) fn steady_slice_lap_idle(lap_completed: bool, lap_progressed: bool) -> bool {
    lap_completed || !lap_progressed
}

/// What a steady pass that selected nothing does next: stop at the end of
/// the lap, go on while it moved the lap cursor or judged a checkout (each
/// judged group is behind the cursor or in the priority memo, so the next
/// pass judges others), and stop otherwise.
pub(in super::super) fn steady_pass_continues(
    lap_ended: bool,
    cursor_moved: bool,
    examined: usize,
) -> Option<CapacitySliceStop> {
    if lap_ended {
        Some(CapacitySliceStop::LapComplete)
    } else if cursor_moved || examined > 0 {
        None
    } else {
        Some(CapacitySliceStop::NothingSelected)
    }
}
