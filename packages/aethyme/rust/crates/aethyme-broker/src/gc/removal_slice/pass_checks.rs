//! Whether a slice may run another pass.

use super::*;

/// Whether a capacity slice that has removal allowance left stops before
/// its next pass, given the budget left and whether a foreground command
/// waits for the GC lock (read only when the slice would otherwise go on).
pub(in super::super) fn capacity_slice_stop_before_pass(
    remaining: Duration,
    foreground_waiting: impl FnOnce() -> bool,
) -> Option<CapacitySliceStop> {
    if remaining < ARTIFACT_WORKER_CAPACITY_REMOVAL_MIN_SLICE {
        Some(CapacitySliceStop::Budget)
    } else if foreground_waiting() {
        Some(CapacitySliceStop::YieldedToForeground)
    } else {
        None
    }
}

/// Whether a capacity slice reached selection: it ran a removal pass, or it
/// found the GC lock held (another pass was selecting).
pub(in super::super) fn capacity_slice_selection_ran(passes: usize, lock_busy: bool) -> bool {
    passes > 0 || lock_busy
}

/// Whether a slice that removed nothing also moved nothing: it never reached
/// selection, or its inventory stayed unavailable without the path index or
/// cursor advancing. Only such slices back off past one minute; one whose
/// inventory work progressed retries in a minute.
pub(in super::super) fn slice_made_no_progress(
    removed: usize,
    selection_ran: bool,
    inventory_unavailable: bool,
    progressed: bool,
) -> bool {
    removed == 0 && (!selection_ran || (inventory_unavailable && !progressed))
}
