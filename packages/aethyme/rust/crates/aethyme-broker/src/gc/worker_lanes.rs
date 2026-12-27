//! The artifact worker's run: admission, pacing, lanes and their budgets.

use super::*;

mod admission;
mod boot_hold;
mod budgets;
mod cohort_constants;
mod compact_budget;
mod cursor;
mod lane_gates;
mod lane_notes;
mod lanes;
mod pacing;
mod retirement_budgets;
mod run;
mod shares;
mod side_lanes;
mod start;
mod status;
mod sweep_loop;
mod uptime;
mod waiting;

use boot_hold::ARTIFACT_WORKER_POST_BOOT_HOLD_ENV;
#[cfg(test)]
pub(super) use boot_hold::{ARTIFACT_WORKER_POST_BOOT_HOLD, POST_BOOT_UPTIME_FOR_TEST};
pub(super) use boot_hold::{
    artifact_worker_post_boot_hold, cleanup_cohort_full_lap_interval_ms, interval_elapsed,
    post_boot_hold_remaining,
};
use budgets::CLEANUP_COHORT_FULL_LAP_INTERVAL;
pub(super) use budgets::{
    AUTO_CHECKOUT_CLEANUP_WORKER_RESERVE, AUTO_COMPACT_BACKFILL_PAGE_SIZE,
    AUTO_COMPACT_BACKFILL_RETRY_MS, AUTO_COMPACT_CHECKOUT_BATCH_SIZE,
    AUTO_COMPACT_CHECKOUT_RETRY_MS, AUTO_COMPACT_CHECKOUT_WORKER_ADMISSION_MINIMUM,
    AUTO_COMPACT_CHECKOUT_WORKER_RESERVE, artifact_worker_cache_pass_budget,
};
pub(super) use cohort_constants::{
    CLEANUP_COHORT_LAP_VERIFIED_KEY, CLEANUP_COHORT_UNRESOLVED_CURSOR_KEY,
    CLEANUP_COHORT_UNRESOLVED_RETRIED_KEY, CLEANUP_COHORT_UNRESOLVED_RETRY_INTERVAL,
    CLEANUP_COHORT_UNRESOLVED_RETRY_ROWS, CLEANUP_COHORT_UNRESOLVED_SCAN_ROWS,
    COMPACT_INDEX_CATCH_UP_BUDGET,
};
pub(super) use compact_budget::{
    compact_checkout_pending_is_due, compact_checkout_worker_pass_budget,
    run_compact_checkout_candidates,
};
use lane_gates::worker_lane_gates_open_for_test;
pub(super) use lane_gates::{
    artifact_worker_cache_lane_duration, artifact_worker_post_boot_hold_now,
};
pub(super) use lane_notes::{last_artifact_sweep_lane, note_artifact_sweep_lane};
pub use retirement_budgets::INLINE_ARTIFACT_SWEEP_BUDGET_MS;
pub(super) use retirement_budgets::{
    AUTO_CHECKOUT_CLEANUP_FOREGROUND_RESERVE, AUTO_CHECKOUT_CLEANUP_WORKER_PASS_BUDGET,
    INLINE_PARTIAL_PASS_SPACING_MS, PREPARATION_ROTATION_DEBT_PROBE_BUDGET,
    PREPARATION_ROTATION_DEBT_PROBE_MAX_ENTRIES, SESSION_RETIREMENT_GC_LOCK_POLL,
    SESSION_RETIREMENT_GC_LOCK_WAIT, SESSION_RETIREMENT_LOCK_BUSY_RETRY_MS,
    SESSION_RETIREMENT_WORKER_MAX_PASSES, SESSION_RETIREMENT_WORKER_PASS_BUDGET,
    SESSION_RETIREMENT_WORKER_RESERVE, SESSION_RETIREMENT_WORKER_RETRY_MS,
    SESSION_RETIREMENT_WORKER_RUN_BUDGET, worker_retirement_run_budget,
};
use uptime::host_uptime;
#[cfg(test)]
pub(super) use uptime::{AFTER_COHORT_INDEX_READ_FOR_TEST, WORKER_LANE_GATES_OPEN_FOR_TEST};
