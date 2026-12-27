//! What asked for a removal.

use super::*;

/// What makes the background worker's checkout removal slice run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CheckoutRemovalTrigger {
    /// Registered checkouts are at three quarters of `[worktrees]
    /// max_checkouts`: the capacity limits and retries apply.
    Pressure,
    /// No capacity pressure: closed checkouts whose work landed (merged pull
    /// request, due cleanup request, or the landing proof the lap accepts)
    /// are removed at a steady background rate, so the checkout count
    /// follows merges instead of drifting up to the pressure threshold.
    Steady,
}

impl CheckoutRemovalTrigger {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Pressure => "pressure",
            Self::Steady => "steady",
        }
    }

    pub(in super::super) fn selection(self) -> crate::auto_cleanup::RemovalSelection {
        match self {
            Self::Pressure => crate::auto_cleanup::RemovalSelection::Probe,
            Self::Steady => crate::auto_cleanup::RemovalSelection::Steady,
        }
    }

    pub(in super::super) fn telemetry_phase(self) -> &'static str {
        match self {
            Self::Pressure => "artifact_worker_capacity_removal_trigger_pressure",
            Self::Steady => "artifact_worker_capacity_removal_trigger_steady",
        }
    }
}

/// Removals one steady (no pressure) slice makes at most. With the minute
/// between slices that removed something, at most about 240 an hour, far
/// above the rate checkouts land at, while the pacer still bounds the I/O.
pub(in super::super) const ARTIFACT_WORKER_STEADY_REMOVALS_PER_SLICE: usize = 4;

/// Passes that removed nothing one steady slice may run.
pub(in super::super) const ARTIFACT_WORKER_STEADY_KEPT_ONLY_PASSES: usize = 2;

/// Wall time of one steady slice, pacer waits included.
pub(in super::super) const ARTIFACT_WORKER_STEADY_REMOVAL_SLICE: Duration = Duration::from_secs(60);

/// After a steady slice that removed something: the next one may run a
/// minute later, so more landed checkouts go at a gentle background rate.
pub(in super::super) const ARTIFACT_WORKER_STEADY_REMOVED_RETRY_MS: i64 = 60_000;

/// After a steady slice that removed nothing but moved the lap on without
/// reaching its end: the rest of the lap is judged a minute later instead of
/// waiting out the idle back-off.
pub(in super::super) const ARTIFACT_WORKER_STEADY_LAP_UNFINISHED_RETRY_MS: i64 = 60_000;

/// How long commands inside an agent sandbox leave a due worker to one
/// outside it. A worker inherits its caller's sandbox, where it can neither
/// list processes nor write the repository's Git directory, so it closes no
/// session and snapshots no checkout while it holds the host's only slot.
pub(in super::super) const SANDBOXED_WORKER_WAIT_MS: i64 = 15 * 60_000;

/// When a sandboxed command first left a due worker to another command, in
/// epoch milliseconds; empty once a worker was launched.
pub(in super::super) const SANDBOXED_WORKER_WAIT_KEY: &str = "artifact_worker.sandboxed_wait_since";

/// After the first steady slice in a row that reached the end of the lap
/// (or could not move it) with nothing removed.
pub(in super::super) const ARTIFACT_WORKER_STEADY_IDLE_RETRY_MS: i64 = 5 * 60_000;

/// The longest wait between steady slices that keep removing nothing.
pub(in super::super) const ARTIFACT_WORKER_STEADY_IDLE_RETRY_MAX_MS: i64 = 30 * 60_000;

pub(in super::super) const ARTIFACT_WORKER_STEADY_REMOVAL_RETRY_AFTER_KEY: &str =
    "gc.artifact_sweep.steady_removal_retry_after_ms";

/// Consecutive steady slices that removed nothing.
pub(in super::super) const ARTIFACT_WORKER_STEADY_REMOVAL_IDLE_STREAK_KEY: &str =
    "gc.artifact_sweep.steady_removal_idle_streak";

/// A steady retry no new landing shortens: a slice stopped by memory
/// pressure, failed removals, a failure or a held lock, or a worker run that
/// could not reach its slice. Load never sets it.
pub(in super::super) const ARTIFACT_WORKER_STEADY_REMOVAL_HARD_RETRY_AFTER_KEY: &str =
    "gc.artifact_sweep.steady_removal_hard_retry_after_ms";

/// When the last steady slice started; a cleanup request that became due
/// after it makes the next steady slice due at once.
pub(in super::super) const ARTIFACT_WORKER_STEADY_REMOVAL_LAST_RUN_KEY: &str =
    "gc.artifact_sweep.steady_removal_last_run_ms";
