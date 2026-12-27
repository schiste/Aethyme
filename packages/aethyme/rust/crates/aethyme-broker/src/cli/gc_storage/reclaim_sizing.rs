//! Sizing a whole-root reclaim plan.

use super::*;

/// How often a plan that found another whole-root plan in flight checks
/// whether it has finished.
const IN_FLIGHT_POLL: std::time::Duration = std::time::Duration::from_millis(250);

/// Size a whole-root plan's candidates within `budget` (`None`: unbounded,
/// for `--full-scan`).
///
/// Sizes another whole-root plan measured in the last
/// [`crate::reclaim::SIZE_REUSE_WINDOW_MS`] are reused, including those a
/// still-running plan has shared so far. When another plan holds the
/// in-flight marker, a budgeted plan waits for it within the same deadline
/// that bounds its walk, and walks only once it has finished; an unbounded
/// plan never waits. Fresh sizes are shared as they are measured. Sizes never
/// authorize a deletion, so reusing or skipping them leaves the plan's
/// decisions and digest exactly as they were. Returns the report and the
/// wait time and share count.
pub(super) fn size_whole_root_plan(
    root: &Path,
    candidates: &mut [crate::ReclaimCandidate],
    claim: Option<crate::reclaim::InFlightClaim>,
    budget: Option<std::time::Duration>,
) -> (crate::reclaim::SizingReport, SizingPhases) {
    use crate::reclaim::{
        Deadline, InFlightClaim, InFlightPlan, SizeCheckpoints, in_flight_holder_alive,
        measure_within_sharing, recent_sizes, wait_for_in_flight,
    };
    let window = crate::reclaim::SIZE_REUSE_WINDOW_MS;
    let alive = |holder: &InFlightPlan| in_flight_holder_alive(holder, now_ms());
    // One deadline for the wait and the walk together, so a budgeted plan
    // never spends more than its sizing budget on sizes, however it spends it.
    let deadline = budget.map_or_else(Deadline::never, Deadline::after);
    let wait_started = std::time::Instant::now();
    let (walk, deferred_to, _guard) = match claim {
        Some(InFlightClaim::Claimed(guard)) => (true, None, Some(guard)),
        // `--full-scan` promises sizes for everything, so it never defers:
        // waiting for another plan could not measure what that plan skips.
        // It walks alongside, which costs I/O and never correctness.
        Some(InFlightClaim::HeldBy(_)) if budget.is_none() => (true, None, None),
        // A budgeted plan waits within its budget. Whatever the holder has
        // measured so far -- it shares sizes every few seconds -- is reused
        // below either way, so a minutes-long `--full-scan` holder no longer
        // leaves it with nothing.
        Some(InFlightClaim::HeldBy(holder)) => {
            let mut waited_out = || deadline.passed();
            let mut pause = || std::thread::sleep(IN_FLIGHT_POLL);
            let finished = wait_for_in_flight(root, &alive, &mut waited_out, &mut pause);
            (finished, (!finished).then_some(holder), None)
        }
        None => (true, None, None),
    };
    let wait_ms = elapsed_ms(wait_started);
    let started = std::time::Instant::now();
    let recent = recent_sizes(root, now_ms(), window);
    let mut checkpoints = SizeCheckpoints::new(
        root,
        window,
        crate::reclaim::SIZE_CHECKPOINT_INTERVAL_MS,
        now_ms(),
    );
    let (mut report, _) = measure_within_sharing(
        candidates,
        &recent,
        walk,
        &mut || deadline.passed(),
        &mut |path, bytes| checkpoints.measured(path, bytes, now_ms()),
    );
    let (size_shares, failure) = checkpoints.finish(now_ms());
    if let Some(error) = failure {
        eprintln!("Warning: cannot save reclaim plan sizes for the next plan to reuse: {error}");
    }
    report.budget_ms = budget.map(duration_ms);
    report.deferred_to = deferred_to;
    report.elapsed_ms = elapsed_ms(started);
    (
        report,
        SizingPhases {
            in_flight_wait_ms: wait_ms,
            size_shares,
        },
    )
}

/// Timings and counts of the sizing phase beyond its report.
#[derive(Debug, Clone, Copy, Default)]
pub(super) struct SizingPhases {
    pub(super) in_flight_wait_ms: u64,
    /// Writes of fresh sizes to the shared size cache.
    pub(super) size_shares: usize,
}

pub(super) fn count_reclaimable(candidates: &[crate::ReclaimCandidate]) -> usize {
    candidates
        .iter()
        .filter(|candidate| candidate.reclaimable)
        .count()
}
