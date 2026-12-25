//! The retry delay for a stop reason.

use super::*;

/// The retry a slice's stop forces on top of the lap-based one: memory
/// pressure that outlasted the pacer backs off ten minutes, a load-throttled
/// slice keeps the lap-based cadence but waits at least
/// [`ARTIFACT_WORKER_LOAD_THROTTLE_GAP_MS`], repeated Git removal
/// failures ten minutes and a failure one minute, whatever was removed; a
/// slice that removed nothing but kept checkouts at the last step waits at
/// least a minute; a pacer wait the slice deadline cut short is paid before
/// the next slice.
pub(in super::super) fn capacity_stop_retry_ms(
    stop: CapacitySliceStop,
    lap_retry_ms: Option<i64>,
    removed: usize,
    kept_only_passes: usize,
    unpaid: Duration,
) -> Option<i64> {
    let at_least = |retry: Option<i64>, floor: i64| Some(retry.unwrap_or(0).max(floor));
    let retry = match stop {
        CapacitySliceStop::MemoryBackoff => {
            return Some(ARTIFACT_WORKER_CAPACITY_REMOVAL_PRESSURE_RETRY_MS);
        }
        CapacitySliceStop::RemovalFailures => {
            return Some(ARTIFACT_WORKER_CAPACITY_REMOVAL_RETRY_MS);
        }
        CapacitySliceStop::Failed => at_least(
            lap_retry_ms,
            ARTIFACT_WORKER_CAPACITY_REMOVAL_LOCK_BUSY_RETRY_MS,
        ),
        CapacitySliceStop::LoadThrottled => {
            at_least(lap_retry_ms, ARTIFACT_WORKER_LOAD_THROTTLE_GAP_MS)
        }
        CapacitySliceStop::MemoryWarningThrottled => {
            at_least(lap_retry_ms, ARTIFACT_WORKER_MEMORY_WARNING_THROTTLE_GAP_MS)
        }
        CapacitySliceStop::SliceDeadline => at_least(
            lap_retry_ms,
            i64::try_from(unpaid.as_millis()).unwrap_or(i64::MAX).max(1),
        ),
        _ => lap_retry_ms,
    };
    if removed == 0 && kept_only_passes > 0 {
        at_least(retry, ARTIFACT_WORKER_CAPACITY_REMOVAL_LAP_RETRY_MS)
    } else {
        retry
    }
}

/// Git removal failures one slice tolerates before it stops.
pub(in super::super) const ARTIFACT_WORKER_CAPACITY_REMOVAL_FAILURES: usize = 2;

/// How long the GC lock stays free after a pass that held it for `held`.
/// After a pass in which Git deleted a checkout, at least as long (so a
/// removing slice holds it at most half the time). After a pass that only
/// judged, the fixed gap, long enough for a waiting command's poll: a
/// foreground command that wants the lock announces itself and the slice
/// yields to it before its next pass, so judging no longer sleeps as long
/// as it worked.
pub(in super::super) fn capacity_lock_gap(held: Duration, deleted: bool) -> Duration {
    if deleted {
        held.max(ARTIFACT_WORKER_GC_LOCK_YIELD)
    } else {
        ARTIFACT_WORKER_GC_LOCK_YIELD
    }
}

/// A capacity slice's combined report and its summary, both `None` when no
/// slice ran.
pub(in super::super) type CapacitySliceRun = (
    Option<crate::AutoCleanupReport>,
    Option<CapacitySliceSummary>,
);

/// What a capacity slice that ran tells its worker run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct CapacitySliceSummary {
    pub(in super::super) trigger: CheckoutRemovalTrigger,
    pub(in super::super) stop: CapacitySliceStop,
    /// The closed-checkout lap had groups left (or the inventory was not
    /// complete) when the slice ended.
    pub(in super::super) lap_unfinished: bool,
    pub(in super::super) inventory_unavailable: bool,
    /// The slice ran at least one removal pass.
    pub(in super::super) selection_ran: bool,
    /// Memory or load pressure kept the slice from selection.
    pub(in super::super) blocked: bool,
}
