//! The limits of one slice.

use super::*;

/// Whether a worker run takes another steady slice right after this one:
/// a steady slice that ran passes, stopped only because its own time or
/// removal allowance ran out (`budget`, `cap`, `kept_only_limit`), with the
/// lap unfinished and its inventory available. Memory pressure, load, a
/// foreground waiter, a held lock, failures, a pacer debt, the end of the
/// lap and a pass that moved nothing all end the run's slices; the run's
/// budget bounds the rest.
pub(in super::super) fn steady_slice_may_continue(summary: &CapacitySliceSummary) -> bool {
    summary.trigger == CheckoutRemovalTrigger::Steady
        && summary.selection_ran
        && !summary.blocked
        && summary.lap_unfinished
        && !summary.inventory_unavailable
        && matches!(
            summary.stop,
            CapacitySliceStop::Budget | CapacitySliceStop::Cap | CapacitySliceStop::KeptOnlyLimit
        )
}

/// The capacity removal time one worker run may spend across its slices:
/// with the cache lane due (its duration given), all but
/// `ARTIFACT_WORKER_CACHE_LANE_MIN` of that lane; otherwise the whole run.
pub(in super::super) fn capacity_allowance_per_run(cache_lane: Option<Duration>) -> Duration {
    cache_lane.map_or(ARTIFACT_SWEEP_WORKER_MAX_DURATION, |lane| {
        lane.saturating_sub(ARTIFACT_WORKER_CACHE_LANE_MIN)
    })
}

/// Limits of one capacity removal slice.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct CapacitySliceLimits {
    /// Removals one slice makes at most. Only removals count: a checkout
    /// judged and kept costs none of it.
    pub(crate) removals: usize,
    /// Passes that removed nothing one slice may run.
    pub(crate) kept_only_passes: usize,
    /// Wall time of the slice, pacer waits included.
    pub(crate) budget: Duration,
    /// Selection and revalidation budget of one removal pass.
    pub(crate) pass_budget: Duration,
    /// The cache lane time this worker run keeps from capacity slices,
    /// reported in the slice record.
    pub(crate) cache_lane_reserved: Duration,
}

impl CapacitySliceLimits {
    pub(crate) const WORKER: Self = Self {
        removals: ARTIFACT_WORKER_CAPACITY_REMOVALS_PER_SLICE,
        kept_only_passes: ARTIFACT_WORKER_CAPACITY_KEPT_ONLY_PASSES,
        budget: ARTIFACT_WORKER_CAPACITY_REMOVAL_SLICE,
        pass_budget: ARTIFACT_WORKER_CAPACITY_REMOVAL_PASS_BUDGET,
        cache_lane_reserved: Duration::ZERO,
    };

    /// These limits for a slice `trigger` ran: unchanged under capacity
    /// pressure; a steady slice keeps at most the steady allowance of
    /// removals, kept-only passes and wall time.
    pub(crate) fn for_trigger(self, trigger: CheckoutRemovalTrigger) -> Self {
        match trigger {
            CheckoutRemovalTrigger::Pressure => self,
            CheckoutRemovalTrigger::Steady => Self {
                removals: self.removals.min(ARTIFACT_WORKER_STEADY_REMOVALS_PER_SLICE),
                kept_only_passes: self
                    .kept_only_passes
                    .min(ARTIFACT_WORKER_STEADY_KEPT_ONLY_PASSES),
                budget: self.budget.min(ARTIFACT_WORKER_STEADY_REMOVAL_SLICE),
                ..self
            },
        }
    }
}
