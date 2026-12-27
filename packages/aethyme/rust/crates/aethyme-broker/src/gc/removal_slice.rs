//! The capacity and steady removal slices: their limits, verdicts and runs.

use super::*;

mod blocked_retry;
mod deferral;
mod due_checks;
mod limits;
mod pass_checks;
mod pressure_verdict;
mod slice_entry_removal;
mod slice_inner_removal;
mod slice_removal;
mod steady_verdict;
mod stop;
mod stop_retry;
mod tally;
mod test_controls;
mod test_idle;
mod trigger;
mod worker_constants;

use blocked_retry::{
    ARTIFACT_WORKER_CAPACITY_REMOVAL_OUT_OF_TIME_STREAK_KEY,
    ARTIFACT_WORKER_CAPACITY_REMOVALS_PER_SLICE,
};
pub(super) use blocked_retry::{
    ARTIFACT_WORKER_CAPACITY_REMOVAL_RETRY_AFTER_KEY, out_of_time_retry_ms,
    pressure_blocked_retry_ms,
};
pub(crate) use limits::CapacitySliceLimits;
pub(super) use limits::{capacity_allowance_per_run, steady_slice_may_continue};
pub(super) use pass_checks::{
    capacity_slice_selection_ran, capacity_slice_stop_before_pass, slice_made_no_progress,
};
pub(crate) use pressure_verdict::SlicePressure;
pub(super) use pressure_verdict::capacity_slice_blocked_by_pressure;
pub(super) use steady_verdict::{
    steady_pass_continues, steady_removal_retry_ms, steady_slice_lap_idle,
};
pub(crate) use stop::CapacitySliceStop;
pub(super) use stop::capacity_removal_retry_ms;
pub(crate) use stop_retry::CapacitySliceSummary;
use stop_retry::{ARTIFACT_WORKER_CAPACITY_REMOVAL_FAILURES, CapacitySliceRun};
pub(super) use stop_retry::{capacity_lock_gap, capacity_stop_retry_ms};
use tally::SliceBlockedBy;
pub(super) use tally::{percent_of, tally_worker_run_slice};
pub(crate) use trigger::CheckoutRemovalTrigger;
use trigger::{
    ARTIFACT_WORKER_STEADY_IDLE_RETRY_MAX_MS, ARTIFACT_WORKER_STEADY_KEPT_ONLY_PASSES,
    ARTIFACT_WORKER_STEADY_LAP_UNFINISHED_RETRY_MS, ARTIFACT_WORKER_STEADY_REMOVAL_LAST_RUN_KEY,
    ARTIFACT_WORKER_STEADY_REMOVAL_SLICE, ARTIFACT_WORKER_STEADY_REMOVALS_PER_SLICE,
    ARTIFACT_WORKER_STEADY_REMOVED_RETRY_MS,
};
pub(super) use trigger::{
    ARTIFACT_WORKER_STEADY_IDLE_RETRY_MS, ARTIFACT_WORKER_STEADY_REMOVAL_HARD_RETRY_AFTER_KEY,
    ARTIFACT_WORKER_STEADY_REMOVAL_IDLE_STREAK_KEY, ARTIFACT_WORKER_STEADY_REMOVAL_RETRY_AFTER_KEY,
    SANDBOXED_WORKER_WAIT_KEY, SANDBOXED_WORKER_WAIT_MS,
};
pub(super) use worker_constants::{
    ARTIFACT_WORKER_CACHE_LANE_MIN, ARTIFACT_WORKER_CACHE_PASS_SLICE,
    ARTIFACT_WORKER_CAPACITY_REMOVAL_LAP_PROGRESS_RETRY_MS,
    ARTIFACT_WORKER_CAPACITY_REMOVAL_LAP_RETRY_MS,
    ARTIFACT_WORKER_CAPACITY_REMOVAL_LOCK_BUSY_RETRY_MS,
    ARTIFACT_WORKER_CAPACITY_REMOVAL_MIN_SLICE, ARTIFACT_WORKER_CAPACITY_REMOVAL_PRESSURE_RETRY_MS,
    ARTIFACT_WORKER_CAPACITY_REMOVAL_RETRY_MS, ARTIFACT_WORKER_CAPACITY_REMOVAL_SLICE,
    ARTIFACT_WORKER_GC_LOCK_YIELD, ARTIFACT_WORKER_LOAD_THROTTLE_GAP_MS,
    ARTIFACT_WORKER_MEMORY_WARNING_THROTTLE_GAP_MS,
};
use worker_constants::{
    ARTIFACT_WORKER_CAPACITY_KEPT_ONLY_PASSES, ARTIFACT_WORKER_CAPACITY_REMOVAL_PASS_BUDGET,
    ARTIFACT_WORKER_LOAD_BLOCKED_RETRY_MS, ARTIFACT_WORKER_LOAD_THROTTLED_REMOVALS,
};
