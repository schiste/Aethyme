//! Why a slice stopped and when to retry.

use super::*;

/// How long capacity pressure alone waits before the next removal slice:
/// none after a removal, briefly after a held lock (or a yield to a
/// foreground waiter) or a lap that progressed but did not end, and the full
/// back-off only once a lap ended (or could not progress) with nothing
/// removable.
pub(in super::super) fn capacity_removal_retry_ms(
    removed: usize,
    lock_busy: bool,
    lap_unfinished: bool,
    progressed: bool,
    selection_ran: bool,
) -> Option<i64> {
    if removed > 0 {
        None
    } else if lock_busy {
        Some(ARTIFACT_WORKER_CAPACITY_REMOVAL_LOCK_BUSY_RETRY_MS)
    } else if !selection_ran {
        // The budget ran out before one removal pass could start (counting
        // checkouts, for example): nothing was judged, so nothing is known to
        // be unremovable.
        Some(ARTIFACT_WORKER_CAPACITY_REMOVAL_LAP_RETRY_MS)
    } else if lap_unfinished && progressed {
        Some(ARTIFACT_WORKER_CAPACITY_REMOVAL_LAP_PROGRESS_RETRY_MS)
    } else {
        Some(ARTIFACT_WORKER_CAPACITY_REMOVAL_RETRY_MS)
    }
}

/// Why a capacity removal slice stopped.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CapacitySliceStop {
    /// It made its allowance of removals.
    Cap,
    /// Too little of its budget was left for another pass.
    Budget,
    /// Memory pressure outlasted the pacer's pause budget, before a pass or
    /// while paying for a removal.
    MemoryBackoff,
    /// Load (or Linux I/O pressure) stayed elevated through a pre-pass
    /// check's bounded wait: the slice made its throttled allowance of
    /// removals ([`ARTIFACT_WORKER_LOAD_THROTTLED_REMOVALS`]) and stopped;
    /// the next slice runs at the normal cadence, no sooner than
    /// [`ARTIFACT_WORKER_LOAD_THROTTLE_GAP_MS`].
    LoadThrottled,
    /// Memory pressure stayed at the warning level through a pre-pass
    /// check's bounded wait: the slice made its throttled allowance of
    /// removals ([`ARTIFACT_WORKER_LOAD_THROTTLED_REMOVALS`]) and stopped;
    /// the next slice waits at least
    /// [`ARTIFACT_WORKER_MEMORY_WARNING_THROTTLE_GAP_MS`], which a new
    /// landing does not shorten. Only critical memory pressure is
    /// `memory_backoff`.
    MemoryWarningThrottled,
    /// The slice's deadline cut a pacer wait short; the rest is owed before
    /// the next slice.
    SliceDeadline,
    /// A foreground command was waiting for the GC lock.
    YieldedToForeground,
    /// A pass selected nothing to remove and moved neither the lap cursor
    /// nor the priority lane on (or, under pressure, any pass that selected
    /// nothing).
    NothingSelected,
    /// Steady removal: a pass that selected nothing reached the end of the
    /// closed-checkout lap.
    LapComplete,
    /// Its allowance of passes that removed nothing ran out.
    KeptOnlyLimit,
    /// Another process held the GC lock.
    LockBusy,
    /// A pass or its bookkeeping failed.
    Failed,
    /// Git failed to remove checkouts `ARTIFACT_WORKER_CAPACITY_REMOVAL_FAILURES`
    /// times in this slice.
    RemovalFailures,
    /// Another repository's worker kept the host deleter slot through the
    /// bounded wait right before a removal; the removal was put off.
    HostDeleterBusy,
}

impl CapacitySliceStop {
    #[cfg(test)]
    pub(crate) const ALL: [Self; 14] = [
        Self::Cap,
        Self::Budget,
        Self::MemoryBackoff,
        Self::LoadThrottled,
        Self::MemoryWarningThrottled,
        Self::SliceDeadline,
        Self::YieldedToForeground,
        Self::NothingSelected,
        Self::LapComplete,
        Self::KeptOnlyLimit,
        Self::LockBusy,
        Self::Failed,
        Self::RemovalFailures,
        Self::HostDeleterBusy,
    ];

    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Cap => "cap",
            Self::Budget => "budget",
            Self::MemoryBackoff => "memory_backoff",
            Self::LoadThrottled => "load_throttled",
            Self::MemoryWarningThrottled => "memory_warning_throttled",
            Self::SliceDeadline => "slice_deadline",
            Self::YieldedToForeground => "yielded_to_foreground",
            Self::NothingSelected => "nothing_selected",
            Self::LapComplete => "lap_complete",
            Self::KeptOnlyLimit => "kept_only_limit",
            Self::LockBusy => "lock_busy",
            Self::Failed => "failed",
            Self::RemovalFailures => "removal_failures",
            Self::HostDeleterBusy => "host_deleter_busy",
        }
    }

    pub(in super::super) fn telemetry_phase(self) -> &'static str {
        match self {
            Self::Cap => "artifact_worker_capacity_removal_stop_cap",
            Self::Budget => "artifact_worker_capacity_removal_stop_budget",
            Self::MemoryBackoff => "artifact_worker_capacity_removal_stop_memory_backoff",
            Self::LoadThrottled => "artifact_worker_capacity_removal_stop_load_throttled",
            Self::MemoryWarningThrottled => {
                "artifact_worker_capacity_removal_stop_memory_warning_throttled"
            }
            Self::SliceDeadline => "artifact_worker_capacity_removal_stop_slice_deadline",
            Self::YieldedToForeground => {
                "artifact_worker_capacity_removal_stop_yielded_to_foreground"
            }
            Self::NothingSelected => "artifact_worker_capacity_removal_stop_nothing_selected",
            Self::LapComplete => "artifact_worker_capacity_removal_stop_lap_complete",
            Self::KeptOnlyLimit => "artifact_worker_capacity_removal_stop_kept_only_limit",
            Self::LockBusy => "artifact_worker_capacity_removal_stop_lock_busy",
            Self::Failed => "artifact_worker_capacity_removal_stop_failed",
            Self::RemovalFailures => "artifact_worker_capacity_removal_stop_removal_failures",
            Self::HostDeleterBusy => "artifact_worker_capacity_removal_stop_host_deleter_busy",
        }
    }
}
