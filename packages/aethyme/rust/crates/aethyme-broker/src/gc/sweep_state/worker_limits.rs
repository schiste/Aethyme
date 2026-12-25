//! The worker's environment, pass limits and lap rest.

use super::*;

/// Internal marker which keeps Broker::open from starting a second inline GC
/// pass before the continuation worker takes its scoped recovery path.
pub(crate) const ARTIFACT_SWEEP_WORKER_ENV: &str = "AETHYME_GC_ARTIFACT_SWEEP_WORKER";

/// Hidden `broker gc` action of the trash catch-up lane process.
pub(crate) const TRASH_CATCHUP_ACTION: &str = "__trash-catchup";

/// Hidden `broker gc` action of the checkout retirement lane process.
pub(crate) const RETIRE_LANE_ACTION: &str = "__retire-lane";

/// When the worker that started a trash catch-up lane process started
/// (epoch ms), for its `catchup_start_delay_ms`.
pub(crate) const TRASH_CATCHUP_WORKER_STARTED_ENV: &str = "AETHYME_TRASH_CATCHUP_WORKER_STARTED_MS";

pub(in super::super) const ARTIFACT_SWEEP_WORKER_NO_PROGRESS_PASSES: usize = 3;

/// Positive partial deletion is progress, but must not let one detached worker
/// run indefinitely while another process keeps replenishing the cache.
pub(in super::super) const ARTIFACT_SWEEP_WORKER_MAX_PASSES: usize = 8;

/// Discovery pages count as progress; the wall-time budget still bounds the worker.
pub(in super::super) const AUTO_CHECKOUT_CLEANUP_WORKER_MAX_PASSES: usize = 4096;

/// Pressure can multiply one sweep budget by twelve. Cap the worker's entire
/// lifetime as well as each individual pass, retaining the cursor/request for
/// a later normal open when this deadline expires.
pub(in super::super) const ARTIFACT_SWEEP_WORKER_MAX_DURATION: Duration =
    Duration::from_secs(5 * 60);

/// The share of one worker run the checkout retirement lane may use: the
/// backlog sweep, then the trash drain.
pub(in super::super) const CHECKOUT_RETIREMENT_WORKER_BUDGET: Duration = Duration::from_secs(180);

pub(in super::super) const ARTIFACT_SWEEP_WORKER_RETRY_MS: i64 = 10 * 60_000;

/// How long the worker's cache lane rests after it went round every closed
/// session and reclaimed nothing. Short against the 24 h an artifact may stay;
/// low disk space or any recovery request ends it at once.
pub(in super::super) const ARTIFACT_SWEEP_EMPTY_LAP_REST_MS: i64 = 4 * 60 * 60_000;

/// Blockers that put off a removal already found and proved due, because
/// something was busy, changed meanwhile or the pass ran out of time: trying
/// again soon helps.
pub(in super::super) const ARTIFACT_SWEEP_POSTPONED_REASONS: [&str; 6] = [
    "removal_budget_expired_before_admission",
    "removal_budget_expired_after_admission",
    "worktree_lifecycle_contended",
    "artifact_use_contended",
    "closed_checkout_session_changed",
    "closed_checkout_ownership_or_live_alias_changed",
];

/// The empty lap after the cursor went forward from `before` to `after`, and
/// whether that lap is now whole: the cursor wrapped and is back where the lap
/// began.
pub(in super::super) fn empty_lap_step(
    (start, wrapped): (i64, bool),
    before: i64,
    after: i64,
) -> ((i64, bool), bool) {
    let wraps_now = after < before;
    let whole = (wrapped && wraps_now) || (wrapped && after != before && after >= start);
    ((start, wrapped || wraps_now), whole)
}
