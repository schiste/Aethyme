//! Timing of the deleter lock and of the continuing catch-up lane.

use super::*;

/// How long a retirement drain waits for the host-wide deleter lock: a
/// little more than one catch-up slice ([`TRASH_CATCHUP_SLICE`]), which
/// releases it between slices.
pub(super) const DELETER_LOCK_WAIT: std::time::Duration = std::time::Duration::from_secs(35);

/// How often that wait tries the lock again: well under the catch-up
/// lane's gap between slices.
pub(super) const DELETER_LOCK_POLL: std::time::Duration = std::time::Duration::from_millis(100);

/// One catch-up slice: the deleter lock is held this long at most, then
/// released for [`TRASH_CATCHUP_GAP`] so another drain can take it.
pub(crate) const TRASH_CATCHUP_SLICE: std::time::Duration = std::time::Duration::from_secs(30);

/// The gap between catch-up slices.
pub(super) const TRASH_CATCHUP_GAP: std::time::Duration = std::time::Duration::from_secs(1);

/// The longest wait between slice attempts while another deleter keeps the
/// host deleter lock.
const TRASH_CATCHUP_BUSY_GAP_MAX: std::time::Duration = std::time::Duration::from_secs(16);

/// The wait after the `streak`-th consecutive slice attempt that found the
/// deleter lock held: 1, 2, 4, 8, then 16 seconds. On Mockup the flat one
/// second made 20,435 attempts in a week, each re-reading the trash rows and
/// the backlog, while the holder deleted for tens of minutes.
pub(super) fn trash_catchup_busy_gap(streak: u32) -> std::time::Duration {
    let doublings = streak.saturating_sub(1).min(5);
    (TRASH_CATCHUP_GAP * 2u32.pow(doublings)).min(TRASH_CATCHUP_BUSY_GAP_MAX)
}

/// The gap between catch-up slices while foreground work (a dependency
/// install, a gate) writes to a volume the trash is on: the lane keeps
/// reclaiming, but leaves the disk to the work an agent waits on.
pub(super) const TRASH_CATCHUP_FOREGROUND_GAP: std::time::Duration =
    std::time::Duration::from_secs(5);

/// How long the catch-up lane keeps retrying a deleter lock held elsewhere
/// before it ends.
pub(super) const TRASH_CATCHUP_BUSY_MAX: std::time::Duration = std::time::Duration::from_secs(120);

/// How long a starting lane retries the lane lock, so a retirement run's
/// momentary probe of it never turns a lane away.
pub(super) const TRASH_CATCHUP_LANE_LOCK_WAIT: std::time::Duration =
    std::time::Duration::from_secs(1);

/// Back-to-back laps one worker (or one `gc trash drain`) runs at most,
/// each up to `checkout_trash::TRASH_CATCHUP_MAX`.
pub(crate) const TRASH_CATCHUP_MAX_LAPS: usize = 3;

/// How often a worker's lane retries a host lane held by another
/// repository's lane.
pub(super) const TRASH_CATCHUP_LANE_RETRY: std::time::Duration = std::time::Duration::from_secs(45);

/// File beside the lane lock in which a waiting lane names its repository.
pub(crate) const TRASH_CATCHUP_WAITER_FILE: &str = "checkout-trash-catchup.waiting";

/// A waiter note older than this is ignored (a waiter refreshes it at
/// every retry).
pub(super) const TRASH_CATCHUP_WAITER_FRESH: std::time::Duration =
    std::time::Duration::from_secs(120);

/// How long apart a lane that could not take the host lane probes it twice
/// before concluding its own repository's live lane holds it.
pub(super) const TRASH_CATCHUP_OWN_RECHECK: std::time::Duration =
    std::time::Duration::from_millis(200);

/// File name of the host-wide lock that keeps a second catch-up lane out.
pub(crate) const TRASH_CATCHUP_LOCK_FILE: &str = "checkout-trash-catchup.lock";
