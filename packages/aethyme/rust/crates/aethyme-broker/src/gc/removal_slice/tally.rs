//! What one worker run tallied.

use super::*;

/// What one worker run's capacity slices did so far, so a slice record and
/// the run's metrics row say how many slices the run held, what they
/// removed and how much of the run went on Git deleting versus waiting.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct WorkerRunTally {
    pub(crate) slices: usize,
    pub(crate) removed: usize,
    pub(crate) deleting: Duration,
    pub(crate) waiting: Duration,
}

std::thread_local! {
    /// The current worker run's tally, keyed by the instant the run started:
    /// the worker runs its slices one after another on one thread, and a
    /// slice of another run starts a new tally.
    pub(in super::super) static WORKER_RUN_TALLY: std::cell::Cell<Option<(Instant, WorkerRunTally)>> =
        const { std::cell::Cell::new(None) };
}

/// Add one slice to the tally of the worker run started at
/// `worker_started` and return the run's tally so far.
pub(in super::super) fn tally_worker_run_slice(
    worker_started: Instant,
    removed: usize,
    deleting: Duration,
    waiting: Duration,
) -> WorkerRunTally {
    WORKER_RUN_TALLY.with(|cell| {
        let mut tally = match cell.get() {
            Some((started, tally)) if started == worker_started => tally,
            _ => WorkerRunTally::default(),
        };
        tally.slices = tally.slices.saturating_add(1);
        tally.removed = tally.removed.saturating_add(removed);
        tally.deleting = tally.deleting.saturating_add(deleting);
        tally.waiting = tally.waiting.saturating_add(waiting);
        cell.set(Some((worker_started, tally)));
        tally
    })
}

/// `part` as whole percent of `whole`, at most 100; 0 for an empty whole.
pub(in super::super) fn percent_of(part: Duration, whole: Duration) -> u64 {
    if whole.is_zero() {
        return 0;
    }
    let percent = part.as_nanos().saturating_mul(100) / whole.as_nanos();
    u64::try_from(percent).unwrap_or(100).min(100)
}

/// What kept a slice from selection; see
/// [`capacity_slice_blocked_by_pressure`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in super::super) enum SliceBlockedBy {
    Memory,
    Load,
}
