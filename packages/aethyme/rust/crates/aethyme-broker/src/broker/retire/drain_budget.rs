//! The share of a run kept for the trash drain.

use super::*;

/// The share of a retirement run's window kept for the trash drain, as
/// `(numerator, denominator)`: a third normally, half while the trash is
/// behind ([`crate::checkout_trash::TrashBacklog::behind`]). The phases
/// before the drain share the rest (each keeps its own floor), so the drain
/// never runs on whatever they left, and they never get less than half.
const fn trash_drain_share(behind: bool) -> (u32, u32) {
    if behind { (1, 2) } else { (1, 3) }
}

/// When the phases before the drain must end: the window less the drain's
/// share.
pub(super) fn retirement_sweep_deadline(
    started: Instant,
    window: std::time::Duration,
    behind: bool,
) -> Instant {
    let (numerator, denominator) = trash_drain_share(behind);
    started + window - window * numerator / denominator
}

/// The drain's deadline: the lane's own, or its full share from `now` when
/// the phases before it ran past their deadline (a phase's floor may), so
/// the drain always gets its budget and never more than that past the lane.
pub(super) fn trash_drain_deadline(
    deadline: Instant,
    now: Instant,
    window: std::time::Duration,
    behind: bool,
) -> Instant {
    let (numerator, denominator) = trash_drain_share(behind);
    deadline.max(now + window * numerator / denominator)
}

/// Runs in a row in which the trash grew: one more when `pending` is above
/// `previous_pending`, reset when it fell, kept when unchanged.
pub(super) fn next_trash_growing_runs(
    previous_runs: u32,
    previous_pending: usize,
    pending: usize,
) -> u32 {
    match pending.cmp(&previous_pending) {
        std::cmp::Ordering::Greater => previous_runs.saturating_add(1),
        std::cmp::Ordering::Less => 0,
        std::cmp::Ordering::Equal => previous_runs,
    }
}
