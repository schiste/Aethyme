//! What the catch-up lane is bounded by and what it reports.

use super::*;

/// How long, and how many laps, catch-up runs back to back.
/// What one pass over the stale, unconfirmable trash rows did: rows whose
/// mover's start time was unreadable, so no process table can prove it gone.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct StaleTrashReconcile {
    /// Rows confirmed (pending flipped) by this pass.
    pub(crate) confirmed: usize,
    /// Rows dropped: no entry by that name in a trash that is present.
    pub(crate) dropped_missing: usize,
    /// Kept: not a day old yet.
    pub(crate) too_young: usize,
    /// Kept: something else (another inode, a file, a link) has the name.
    pub(crate) identity_changed: usize,
    /// Kept: the session is open, or another open session uses its path.
    pub(crate) session_in_use: usize,
    /// Kept: the trash could not be read as recorded (absent, unmarked,
    /// another device, an unmounted volume).
    pub(crate) trash_unavailable: usize,
    /// Confirmed rows dropped: no entry by that name in a trash that is
    /// present, private, marked and on the recorded device.
    pub(crate) confirmed_dropped_missing: usize,
    /// Rows (confirmed or pending) rebound to the device their trash is on
    /// now after a remount ([`crate::checkout_trash::rebind_rows`]).
    pub(crate) rebound: usize,
    /// Rows recording another device than their verified trash's current
    /// one that failed their own proof (each cause is counted as
    /// `checkout_trash_rebind_refused_<cause>`).
    pub(crate) rebind_refused: usize,
    /// Trash directories whose proven rows recorded more than one old
    /// device (several remounts since they were written): an observation;
    /// each row was rebound on its own proof.
    pub(crate) rebind_proven_old_devices_mixed: usize,
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct TrashCatchupBounds {
    /// Wall time for all laps together.
    pub(crate) total: std::time::Duration,
    /// Wall time for one lap.
    pub(crate) lap_max: std::time::Duration,
    pub(crate) max_laps: usize,
    /// Keep draining while any entry is deletable (the operator's command),
    /// not only while the trash is behind.
    pub(crate) until_empty: bool,
    /// When the host lane is held by another repository's lane, try again
    /// this often within `total` (the worker), instead of ending.
    pub(crate) lane_retry: Option<std::time::Duration>,
}

impl TrashCatchupBounds {
    /// The worker's lane process: up to [`TRASH_CATCHUP_MAX_LAPS`] laps of
    /// `checkout_trash::TRASH_CATCHUP_MAX`, until no entry is deletable
    /// (the worker starts it whenever the trash holds entries, so all of
    /// its trash deletion runs unthrottled), waiting for another
    /// repository's lane every [`TRASH_CATCHUP_LANE_RETRY`].
    pub(crate) fn worker() -> Self {
        let lap_max = crate::checkout_trash::TRASH_CATCHUP_MAX;
        Self {
            total: lap_max * TRASH_CATCHUP_MAX_LAPS as u32,
            lap_max,
            max_laps: TRASH_CATCHUP_MAX_LAPS,
            until_empty: true,
            lane_retry: Some(TRASH_CATCHUP_LANE_RETRY),
        }
    }
}

/// Whose catch-up lane holds the host lane lock.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CatchupLaneState {
    Free,
    ThisRepository,
    OtherRepository,
}

/// Why a continuing catch-up lane ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TrashCatchupEnd {
    /// The trash is no longer behind (or empty).
    CaughtUp,
    /// The lane's wall-clock cap was reached.
    Cap,
    /// Critical memory pressure.
    Pressure,
    /// A slice removed nothing although it had time (entries in use or
    /// failing, or an incomplete open-file observation).
    NoProgress,
    /// The deleter lock stayed held elsewhere.
    DeleterBusy,
    /// Another catch-up lane runs on this host, or the host state directory
    /// is unavailable.
    LaneBusy,
}

impl TrashCatchupEnd {
    pub(crate) const fn as_str(self) -> &'static str {
        match self {
            Self::CaughtUp => "caught_up",
            Self::Cap => "cap",
            Self::Pressure => "pressure",
            Self::NoProgress => "no_progress",
            Self::DeleterBusy => "deleter_busy",
            Self::LaneBusy => "lane_busy",
        }
    }
}

/// What one continuing catch-up lane did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct TrashCatchupReport {
    pub(crate) end: TrashCatchupEnd,
    pub(crate) slices: u32,
    pub(crate) entries_removed: usize,
    pub(crate) unlinks: usize,
    pub(crate) bytes: u64,
    /// Rows rebound after a remount, and rows refused a rebind, over the
    /// lap's slices ([`crate::checkout_trash::RebindTally`]).
    pub(crate) rebind: crate::checkout_trash::RebindTally,
    /// Time spent inside drains (the rest is gaps and lock waits).
    pub(crate) drain_time: std::time::Duration,
    pub(crate) elapsed: std::time::Duration,
    /// Slices that found the deleter lock held elsewhere.
    pub(crate) busy_retries: u32,
    /// When the first slice started (`None`: none did).
    pub(crate) first_slice_at: Option<Instant>,
    /// The lap found the host lane held by another repository's lane.
    /// The lap found the host lane held by this repository's own lane
    /// (any other holder, whatever its holder line says, is waited for).
    pub(crate) lane_held_by_own_repository: bool,
}

impl TrashCatchupReport {
    pub(super) fn new() -> Self {
        Self {
            end: TrashCatchupEnd::CaughtUp,
            slices: 0,
            entries_removed: 0,
            unlinks: 0,
            bytes: 0,
            rebind: crate::checkout_trash::RebindTally::default(),
            drain_time: std::time::Duration::ZERO,
            elapsed: std::time::Duration::ZERO,
            busy_retries: 0,
            first_slice_at: None,
            lane_held_by_own_repository: false,
        }
    }
}
