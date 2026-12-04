//! Retire a closed session's checkout once, at close: decide, rename, delete.
//!
//! A closed checkout used to wait for a removal lane that re-read every live
//! session and re-resolved every live path per page, kept it for any of
//! some fifteen reasons, paused on memory pressure, and only began after a
//! 24 hour grace. On a busy repository that removed one checkout per 45
//! minutes against dozens created.
//!
//! [`Broker::retire_closed_checkout`] decides once, with hard preconditions
//! only (a broker-owned checkout of a closed session that no open session
//! uses, holding no lease, running no gate or operation, used by no
//! process). A failed precondition keeps the checkout for the next run under
//! a named counter. Then:
//!
//! - a checkout whose commits are all on a delivery target, with no tracked
//!   change, no untracked file and no protected ignored file, is moved into
//!   the trash at once (its content is in Git; ignored leftovers are
//!   catalogued regenerable output, or the plan refuses);
//! - any other checkout gets a recovery archive first (bundle of the
//!   unlanded commits, staged and unstaged patches, untracked files,
//!   protected ignored files), written and read back by the existing
//!   archive writer, which then moves the checkout into the trash. An
//!   archive larger than [`RETIRE_ARCHIVE_MAX_BYTES`] keeps the checkout
//!   and is shown by `broker status` by session id.
//!
//! Moving into the trash is a `renameat(2)` into the pool's private broker
//! trash plus dropping the Git registration, only for a spawned session's
//! checkout inside a broker-owned pool (`checkout_trash`); the host deleter
//! later unlinks only the entries recorded here at rename time.
//! [`Broker::run_checkout_retirement`] is the worker lane: it walks closed
//! sessions that still have a checkout by session-id cursor, with the open
//! sessions' paths resolved once per run, then drains the trash.

use super::*;
use std::time::Instant;

/// Meta key: when the retirement lane is next due (epoch ms). Absent means
/// due, so a repository's existing leftovers are judged on the first run.
pub(crate) const CHECKOUT_RETIREMENT_DUE_KEY: &str = "checkout_retirement.due_at_ms";
/// Meta key: the last session id the backlog sweep judged.
const CHECKOUT_RETIREMENT_CURSOR_KEY: &str = "checkout_retirement.cursor";
/// Meta key: the last cleaned session id the leftover-folder lap judged.
const CHECKOUT_RETIREMENT_CLEANED_CURSOR_KEY: &str = "checkout_retirement.cleaned_cursor";
/// Meta key: the trash entries this repository recorded when it moved a
/// checkout in (JSON: trash directory, then entry name, then device, inode,
/// session, failed deletions and whether the rename is still unconfirmed).
/// The deleter deletes nothing else. Every change is a compare-and-set.
pub(crate) const CHECKOUT_RETIREMENT_TRASH_ROWS_KEY: &str = "checkout_retirement.trash_rows";
/// Meta key: progress of the last runs, for `broker status` (JSON).
pub(crate) const CHECKOUT_RETIREMENT_PROGRESS_KEY: &str = "checkout_retirement.progress";
/// Meta key: sessions whose recovery archive would exceed the cap (JSON
/// array of session ids).
pub(crate) const CHECKOUT_RETIREMENT_TOO_LARGE_KEY: &str = "checkout_retirement.archive_too_large";
/// Meta key: sessions kept because a merge, rebase, cherry-pick, revert or
/// bisect is in progress or the index holds unmerged entries (JSON array).
pub(crate) const CHECKOUT_RETIREMENT_IN_PROGRESS_KEY: &str =
    "checkout_retirement.operation_in_progress";
/// Meta key: remembered keeps (JSON: session id to key, reason, time and
/// attempts), so a kept checkout is not re-planned every lap.
pub(crate) const CHECKOUT_RETIREMENT_KEEPS_KEY: &str = "checkout_retirement.keeps";
/// The decision a remembered keep was made by. A keep records a verdict of
/// the retirement decision as it stood: one recorded by an older decision is
/// discarded on read and the checkout is judged afresh. A record without this
/// field (version 0) predates phase 2b: it was written by 0.8.217 (phase 2)
/// or by the pre-phase-2 chain of plan, archive and orphan proofs. Raise this
/// when the decision changes what a reason means.
pub(crate) const KEEP_DECISION_VERSION: u32 = 2;
/// Meta key: when a retirement judgement or park pass last stood down
/// because this process is sandboxed (epoch ms), shown by `broker status`
/// until a pass that is not sandboxed runs.
pub(crate) const CHECKOUT_RETIREMENT_SANDBOXED_KEY: &str = "checkout_retirement.sandboxed_at_ms";
/// Meta key: when a lap that was not sandboxed last ran (epoch ms), written
/// at most every [`UNSANDBOXED_LAP_RECORD_GAP_MS`]; `broker status` judges
/// how stale the sandboxed stand-down is by it.
pub(crate) const CHECKOUT_RETIREMENT_UNSANDBOXED_LAP_KEY: &str =
    "checkout_retirement.unsandboxed_lap_ms";
const UNSANDBOXED_LAP_RECORD_GAP_MS: i64 = 10 * 60 * 1_000;
/// Meta key: sessions whose checkout the broker confirmed moved into the
/// trash (JSON array), kept after the entry is deleted until the session is
/// recorded as cleaned: the tombstone that lets a lost cleaned record be
/// reconciled.
pub(crate) const CHECKOUT_RETIREMENT_TRASHED_SESSIONS_KEY: &str =
    "checkout_retirement.trashed_sessions";
/// Meta key: the last pin `prune_retired_pins` checked (its cursor).
const CHECKOUT_RETIREMENT_PIN_CURSOR_KEY: &str = "checkout_retirement.pin_cursor";
/// Pins checked for containment per run, at most.
#[cfg(not(test))]
const RETIRED_PIN_CHECKS_PER_RUN: usize = 64;
#[cfg(test)]
const RETIRED_PIN_CHECKS_PER_RUN: usize = 2;
/// Commits named by one checkout's HEAD reflog, per-worktree refs and
/// bisect state that are checked for pinning, at most; more keeps it.
const RETIRE_PIN_CANDIDATES_MAX: usize = 2_000;
/// The largest recovery archive retirement writes on its own.
pub(crate) const RETIRE_ARCHIVE_MAX_BYTES: u64 = 512 * 1024 * 1024;
/// Closed sessions read per page.
const RETIRE_PAGE: usize = 64;
/// Meta key: sessions whose checkout was retired through a recovery
/// archive, with that archive (JSON: session id to its path); see
/// `Broker::lookup_recovery_archive`.
pub(crate) const ARCHIVED_SESSIONS_KEY: &str = "checkout_retirement.archived_sessions";
/// Recorded archived sessions at most; the lowest ids go first.
const ARCHIVED_SESSIONS_MAX: usize = 65_536;
/// Meta key: closed or cleaned sessions last kept as superseded at their
/// path, with the row that superseded them (JSON: session id to that id).
pub(crate) const CHECKOUT_RETIREMENT_SUPERSEDED_KEY: &str = "checkout_retirement.superseded";
/// Remembered superseded sessions at most; the lowest ids go first.
const RETIRE_SUPERSEDED_MAX: usize = 16_384;
/// The longest a retirement run spends expiring retired-commit pins.
const RETIRE_PIN_PRUNE_BUDGET: std::time::Duration = std::time::Duration::from_secs(20);
/// Expiring retired-commit pins runs at most this often (ms).
const RETIRE_PIN_PRUNE_INTERVAL_MS: i64 = 30 * 60 * 1_000;
/// When pins were last expired (epoch ms).
const CHECKOUT_RETIREMENT_PINS_PRUNED_AT_KEY: &str = "checkout_retirement.pins_pruned_at_ms";
/// Reaping idle per-repository lane lock files runs at most this often (ms).
const LANE_LOCK_REAP_INTERVAL_MS: i64 = 60 * 60 * 1_000;
/// When idle lane lock files were last reaped (epoch ms).
const CHECKOUT_LANE_LOCK_REAPED_AT_KEY: &str = "checkout_retirement.lane_locks_reaped_at_ms";
/// A lane lock file is reaped once unused this long (the 24 h litter rule).
const LANE_LOCK_REAP_MIN_AGE: std::time::Duration = std::time::Duration::from_secs(24 * 60 * 60);
/// Old lane lock files one reap pass opens at most.
const LANE_LOCK_REAP_MAX_ATTEMPTS: usize = 500;
/// Closed checkouts on disk at or above which the closed lap gets
/// [`RETIRE_LAP_BACKLOG_MIN_SHARE`] instead of [`RETIRE_LAP_MIN_SHARE`].
const RETIRE_LAP_BACKLOG_AT: usize = 50;
/// Room for one inspection with its whole allowance and the steps around it
/// (45 s before the 60 s allowance: 0.8.143's three cut inspections each had
/// the whole lap and still ran out).
const RETIRE_LAP_BACKLOG_MIN_SHARE: std::time::Duration = std::time::Duration::from_secs(75);

/// Whether reaping idle lane lock files is due: never done, or done at least
/// [`LANE_LOCK_REAP_INTERVAL_MS`] ago (a clock that went back counts as due).
fn lane_lock_reap_due(last_ms: Option<i64>, now_ms: i64) -> bool {
    last_ms.is_none_or(|last| now_ms < last || now_ms - last >= LANE_LOCK_REAP_INTERVAL_MS)
}

/// Whether expiring retired-commit pins is due: never done, or done at least
/// [`RETIRE_PIN_PRUNE_INTERVAL_MS`] ago (a clock that went back counts as
/// due).
fn retire_pin_prune_due(last_ms: Option<i64>, now_ms: i64) -> bool {
    last_ms.is_none_or(|last| now_ms < last || now_ms - last >= RETIRE_PIN_PRUNE_INTERVAL_MS)
}

/// The closed lap's floor: larger while many closed checkouts wait (still
/// bounded by the lane's deadline).
fn closed_lap_floor(closed_folders: usize) -> std::time::Duration {
    if closed_folders >= RETIRE_LAP_BACKLOG_AT {
        RETIRE_LAP_BACKLOG_MIN_SHARE
    } else {
        RETIRE_LAP_MIN_SHARE
    }
}
/// The least time a retirement run gives the strip pass, the closed lap
/// and the cleaned lap, whatever the phases before them used (bounded by
/// the lane's own deadline).
const RETIRE_STRIP_MIN_SHARE: std::time::Duration = std::time::Duration::from_secs(20);
const RETIRE_LAP_MIN_SHARE: std::time::Duration = std::time::Duration::from_secs(20);
const RETIRE_CLEANED_LAP_MIN_SHARE: std::time::Duration = std::time::Duration::from_secs(10);
/// The least time a retirement run gives the park step.
const RETIRE_PARK_MIN_SHARE: std::time::Duration = std::time::Duration::from_secs(10);
const RETIRE_IDLE_STRIP_MIN_SHARE: std::time::Duration = std::time::Duration::from_secs(15);
/// The idle strip's floor while at least [`RETIRE_IDLE_STRIP_BACKLOG_AT`]
/// idle open sessions wait: the pass drains them within a day instead of
/// examining a handful per run (it still yields the disk to foreground work).
const RETIRE_IDLE_STRIP_BACKLOG_MIN_SHARE: std::time::Duration = std::time::Duration::from_secs(45);
const RETIRE_IDLE_STRIP_BACKLOG_AT: usize = 40;
/// Next run when nothing is left to do.
const RETIRE_IDLE_RECHECK_MS: i64 = 10 * 60 * 1_000;
/// Next run while a lap or the trash is unfinished.
const RETIRE_BUSY_RECHECK_MS: i64 = 60 * 1_000;
/// Runs in a row without shrinking before `broker status` says so.
pub(crate) const RETIRE_STALLED_RUNS: u32 = 3;
/// Runs in a row in which the trash grew before `broker status` says so.
pub(crate) const TRASH_GROWING_RUNS_ADVICE_AT: u32 = 3;
/// The least time the recovery-archive bound gets in a retirement run, even
/// when the phases before it used the lane (it runs before the drain).
const RETIRE_ARCHIVE_BOUND_RESERVE: std::time::Duration = std::time::Duration::from_secs(20);
/// The recovery-archive bound runs at most this often (ms) while its last
/// pass found the archives within the bound: on the busiest repository it
/// used 105 s and 339 s of two runs (listing 2,390 archives on a contended
/// disk) to find them at a third of the bound, with the laps not reached.
const RETIRE_ARCHIVE_BOUND_INTERVAL_MS: i64 = 30 * 60 * 1_000;

/// Whether the recovery-archive bound is due this run: this run wrote a
/// recovery archive, none is recorded, or the last pass found the archives
/// over the bound, does not know their total (an archive it neither measured
/// nor had a usable earlier size of, or a failed listing; an absent pool
/// alone waits), removed some and left aged-out archives to remove when its budget ended, is at least
/// [`RETIRE_ARCHIVE_BOUND_INTERVAL_MS`] old, or the clock went back. A
/// `partial` pass that knows the total waits like a complete one: its
/// listing's cursor resumes at the interval.
fn archive_bound_due(
    last: Option<super::archive_bound::LastArchiveBound>,
    archived_this_run: bool,
    now_ms: i64,
) -> bool {
    archived_this_run
        || last.is_none_or(|last| {
            last.over_bound
                || !(last.total_known || last.only_pool_absent)
                || last.eviction_unfinished
                || now_ms < last.observed_at_ms
                || now_ms - last.observed_at_ms >= RETIRE_ARCHIVE_BOUND_INTERVAL_MS
        })
}

/// How long the open sessions' paths may take to resolve, from the start
/// of a lane of `window`: all of it but the closed lap's floor, and never
/// less than a third. A resolution that runs out keeps nothing, so a fixed
/// third threw away 80 s and 63 s of resolution on the busiest repository
/// (683 open checkouts, 60 s allowed) and left the closed lap unreached.
fn open_paths_allowance(
    window: std::time::Duration,
    closed_floor: std::time::Duration,
) -> std::time::Duration {
    window.saturating_sub(closed_floor).max(window / 3)
}

/// Whether the closed lap runs before the strip passes: while at least
/// [`RETIRE_LAP_BACKLOG_AT`] closed checkouts wait. Retiring a closed
/// checkout removes its regenerable directories with it, and on the busiest
/// repository 7 of 334 closed checkouts still had any to strip, while the
/// strip passes used 38 s of the window before the lap.
fn closed_lap_first(closed_folders: usize) -> bool {
    closed_folders >= RETIRE_LAP_BACKLOG_AT
}
/// How long a retirement drain waits for the host-wide deleter lock: a
/// little more than one catch-up slice ([`TRASH_CATCHUP_SLICE`]), which
/// releases it between slices.
const DELETER_LOCK_WAIT: std::time::Duration = std::time::Duration::from_secs(35);
/// How often that wait tries the lock again: well under the catch-up
/// lane's gap between slices.
const DELETER_LOCK_POLL: std::time::Duration = std::time::Duration::from_millis(100);
/// One catch-up slice: the deleter lock is held this long at most, then
/// released for [`TRASH_CATCHUP_GAP`] so another drain can take it.
pub(crate) const TRASH_CATCHUP_SLICE: std::time::Duration = std::time::Duration::from_secs(30);
/// The gap between catch-up slices.
const TRASH_CATCHUP_GAP: std::time::Duration = std::time::Duration::from_secs(1);
/// The gap between catch-up slices while foreground work (a dependency
/// install, a gate) writes to a volume the trash is on: the lane keeps
/// reclaiming, but leaves the disk to the work an agent waits on.
const TRASH_CATCHUP_FOREGROUND_GAP: std::time::Duration = std::time::Duration::from_secs(5);
/// How long the catch-up lane keeps retrying a deleter lock held elsewhere
/// before it ends.
const TRASH_CATCHUP_BUSY_MAX: std::time::Duration = std::time::Duration::from_secs(120);
/// How long a starting lane retries the lane lock, so a retirement run's
/// momentary probe of it never turns a lane away.
const TRASH_CATCHUP_LANE_LOCK_WAIT: std::time::Duration = std::time::Duration::from_secs(1);
/// Back-to-back laps one worker (or one `gc trash drain`) runs at most,
/// each up to `checkout_trash::TRASH_CATCHUP_MAX`.
pub(crate) const TRASH_CATCHUP_MAX_LAPS: usize = 3;
/// How often a worker's lane retries a host lane held by another
/// repository's lane.
const TRASH_CATCHUP_LANE_RETRY: std::time::Duration = std::time::Duration::from_secs(45);
/// File beside the lane lock in which a waiting lane names its repository.
pub(crate) const TRASH_CATCHUP_WAITER_FILE: &str = "checkout-trash-catchup.waiting";
/// A waiter note older than this is ignored (a waiter refreshes it at
/// every retry).
const TRASH_CATCHUP_WAITER_FRESH: std::time::Duration = std::time::Duration::from_secs(120);
/// How long apart a lane that could not take the host lane probes it twice
/// before concluding its own repository's live lane holds it.
const TRASH_CATCHUP_OWN_RECHECK: std::time::Duration = std::time::Duration::from_millis(200);
/// File name of the host-wide lock that keeps a second catch-up lane out.
pub(crate) const TRASH_CATCHUP_LOCK_FILE: &str = "checkout-trash-catchup.lock";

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
    fn new() -> Self {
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

/// The volumes (device numbers) the trash rows' entries are on, each once.
fn trash_row_devices(rows: &crate::checkout_trash::TrashRows) -> Vec<u64> {
    let mut devices: Vec<u64> = rows
        .values()
        .flat_map(|entries| entries.values().map(|row| row.device))
        .collect();
    devices.sort_unstable();
    devices.dedup();
    devices
}

/// How one trash drain takes the deleter lock and paces itself.
#[derive(Clone, Copy)]
struct DrainOptions {
    /// How long to wait for the host-wide deleter lock.
    lock_wait: std::time::Duration,
    /// Stop at the first reading of critical memory pressure (the
    /// continuing catch-up lane) instead of slowing to the floor.
    yield_on_memory_critical: bool,
    /// The host-pressure reading.
    sample: fn() -> crate::checkout_trash::HostPressure,
    /// Deleter threads, each over its own entries and at its share of the
    /// rate (1: the sequential drain).
    threads: u32,
}

impl Default for DrainOptions {
    fn default() -> Self {
        Self {
            lock_wait: std::time::Duration::ZERO,
            yield_on_memory_critical: false,
            sample: crate::checkout_trash::sample_host_pressure,
            threads: 1,
        }
    }
}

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
fn retirement_sweep_deadline(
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
fn trash_drain_deadline(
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
fn next_trash_growing_runs(previous_runs: u32, previous_pending: usize, pending: usize) -> u32 {
    match pending.cmp(&previous_pending) {
        std::cmp::Ordering::Greater => previous_runs.saturating_add(1),
        std::cmp::Ordering::Less => 0,
        std::cmp::Ordering::Equal => previous_runs,
    }
}

/// A remembered keep is judged again after this long, by attempt: 1 h, then
/// 6 h, then every 24 h. A changed HEAD or index is judged at once.
const RETIRE_KEEP_BACKOFF_MS: [i64; 3] = [3_600_000, 6 * 3_600_000, 24 * 3_600_000];
/// Remembered keeps at most; the oldest go first.
const RETIRE_KEEPS_MAX: usize = 4_096;
/// The longest one process-use observation may take: the run's single one,
/// or the fresh one a caller outside the lane takes before a rename.
const RETIRE_PROCESS_USE_BUDGET: std::time::Duration = std::time::Duration::from_secs(10);
/// How long the one retry of a run's open-file observation may let `lsof`
/// run, after the first ran out of its 10 s.
const RETIRE_PROCESS_USE_RETRY_LIMIT: std::time::Duration = std::time::Duration::from_secs(30);

/// Why an open-file observation came back incomplete, judged from how long
/// it took, not from its words.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ProcessUseFailure {
    /// It used (nearly) its whole budget: `lsof` ran out of time.
    TimedOut,
    /// It ended well within its budget: the listing was refused or failed
    /// outright (a sandboxed process, a missing `lsof`).
    Refused,
}

/// [`ProcessUseFailure`] of an incomplete observation that took `elapsed`
/// of `budget`: timed out from 90 % of the budget on.
pub(crate) fn process_use_failure(
    elapsed: std::time::Duration,
    budget: std::time::Duration,
) -> ProcessUseFailure {
    if elapsed >= budget.mul_f64(0.9) {
        ProcessUseFailure::TimedOut
    } else {
        ProcessUseFailure::Refused
    }
}
/// An archive (written, read back, re-planned, then the checkout moved) is
/// started only with at least this much of the lane's deadline left;
/// otherwise the lap stops at that checkout and the next run starts with it.
#[allow(dead_code)] // Phase 5 of the checkout lifecycle redesign deletes this.
const RETIRE_ARCHIVE_MIN_BUDGET: std::time::Duration = std::time::Duration::from_secs(90);

/// A lane judgement granted at least this much of its 5-minute slice had a
/// full one: cut short, it would be cut again.
#[allow(dead_code)] // Phase 5 of the checkout lifecycle redesign deletes this.
const RETIRE_FULL_SLICE: std::time::Duration = std::time::Duration::from_secs(4 * 60);
/// A checkout that ran out of time is left to the lane process while one ran
/// within this long (ms); otherwise the worker tries it.
#[allow(dead_code)] // Phase 5 of the checkout lifecycle redesign deletes this.
const RETIRE_LANE_RECENT_MS: i64 = 2 * 3_600_000;

/// Keep details are cut to this many bytes.
const RETIRE_KEEP_DETAIL_MAX: usize = 400;
/// Inline retirement after an automatic close runs only with at least this
/// much of the caller's deadline left, and uses at most this much.
const RETIRE_INLINE_MIN_BUDGET: std::time::Duration = std::time::Duration::from_secs(15);
const RETIRE_INLINE_BUDGET: std::time::Duration = std::time::Duration::from_secs(10);

thread_local! {
    /// Set while the retirement lane (or inline retirement) runs on this
    /// thread: a refused trash move then keeps the checkout instead of
    /// falling back to a synchronous `git worktree remove`.
    static RETIREMENT_LANE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// The open-file observation of the retirement run judging the checkout
    /// on this thread: the rename reuses it instead of taking another.
    static RUN_PROCESS_USE: std::cell::RefCell<Option<std::rc::Rc<crate::reclaim::OpenFileSnapshot>>> =
        const { std::cell::RefCell::new(None) };
    /// The session whose abandoned operation state was just archived: its
    /// move into the trash does not refuse for that state.
    static OPERATION_STATE_ARCHIVED: std::cell::Cell<Option<i64>> =
        const { std::cell::Cell::new(None) };
    /// The session whose checkout a snapshot holds, and whether its recorded
    /// holder was judged past the retirement deadline: its move into the
    /// trash neither refuses for an operation in progress nor pins reflog
    /// commits (the snapshot's envelope pins them).
    static SNAPSHOT_COVERS: std::cell::Cell<Option<(i64, bool)>> =
        const { std::cell::Cell::new(None) };
    /// The session whose checkout identity the caller proved under its own
    /// claim: the reuse guard may pass a creation time it cannot read.
    static IDENTITY_PROVEN_BY_CALLER: std::cell::Cell<Option<i64>> =
        const { std::cell::Cell::new(None) };
    /// Live sessions' resolved checkout paths, by session id and recorded
    /// path, while the lane runs on this thread: each live-checkout check of
    /// the lane resolves only sessions it has not seen (a new session, or one
    /// whose recorded path changed) instead of every live path again.
    static LANE_LIVE_PATHS: std::cell::RefCell<
        Option<std::collections::HashMap<(i64, String), crate::auto_cleanup::ResolvedWorktreePath>>,
    > = const { std::cell::RefCell::new(None) };
}

/// Whether the retirement lane runs on this thread.
pub(super) fn in_retirement_lane() -> bool {
    RETIREMENT_LANE.with(std::cell::Cell::get)
}

/// Marks this thread as the retirement lane until dropped.
pub(super) struct RetirementLaneScope {
    previous: bool,
    installed_live_paths: bool,
    /// The lane archives unknown ignored directories file by file.
    _ignored_directories: crate::cleanup_resolve::ArchiveIgnoredDirectoriesScope,
}

impl RetirementLaneScope {
    pub(super) fn enter() -> Self {
        let previous = RETIREMENT_LANE.with(|cell| cell.replace(true));
        let installed_live_paths = LANE_LIVE_PATHS.with(|cache| {
            let mut cache = cache.borrow_mut();
            if cache.is_none() {
                *cache = Some(std::collections::HashMap::new());
                true
            } else {
                false
            }
        });
        Self {
            previous,
            installed_live_paths,
            _ignored_directories: crate::cleanup_resolve::ArchiveIgnoredDirectoriesScope::enter(),
        }
    }
}

impl Drop for RetirementLaneScope {
    fn drop(&mut self) {
        RETIREMENT_LANE.with(|cell| cell.set(self.previous));
        if self.installed_live_paths {
            LANE_LIVE_PATHS.with(|cache| *cache.borrow_mut() = None);
        }
    }
}

/// Resolve the checkout paths of `sessions`, in order, by `deadline`
/// (`None` past it). Inside the retirement lane a path this run already
/// resolved for the same session and recorded path is reused, so the
/// repeated live-checkout checks of one archive cost a database read
/// instead of canonicalizing every live checkout again; outside the lane
/// every path is resolved.
pub(super) fn resolve_live_paths_for_lane(
    sessions: &[Session],
    deadline: Option<Instant>,
) -> Option<Vec<crate::auto_cleanup::ResolvedWorktreePath>> {
    let cached = LANE_LIVE_PATHS.with(|cache| cache.borrow().is_some());
    if !cached {
        return crate::auto_cleanup::resolve_live_worktree_paths(sessions, deadline);
    }
    LANE_LIVE_PATHS.with(|cache| {
        let mut cache = cache.borrow_mut();
        let cache = cache.as_mut()?;
        let missing = sessions
            .iter()
            .filter(|session| !cache.contains_key(&(session.id, session.worktree_path.clone())))
            .cloned()
            .collect::<Vec<_>>();
        let reused = sessions.len() - missing.len();
        // The ones not resolved yet, in parallel (see
        // `resolve_live_worktree_paths`).
        let resolved = crate::auto_cleanup::resolve_live_worktree_paths(&missing, deadline)?;
        for (session, path) in missing.iter().zip(resolved) {
            cache.insert((session.id, session.worktree_path.clone()), path);
        }
        if reused > 0 {
            crate::phase_telemetry::add(
                "checkout_retirement_live_paths_reused",
                std::time::Duration::ZERO,
            );
        }
        sessions
            .iter()
            .map(|session| {
                cache
                    .get(&(session.id, session.worktree_path.clone()))
                    .cloned()
            })
            .collect()
    })
}

thread_local! {
    /// Commits a verified recovery archive's bundle carries for the checkout
    /// being moved on this thread: they, and their ancestors, need no pin.
    static ARCHIVED_COMMITS: std::cell::RefCell<Vec<String>> =
        const { std::cell::RefCell::new(Vec::new()) };
}

/// Marks commits as carried by a verified archive until dropped.
pub(super) struct ArchivedCommitsScope(Vec<String>);

impl ArchivedCommitsScope {
    pub(super) fn enter(commits: Vec<String>) -> Self {
        Self(ARCHIVED_COMMITS.with(|cell| cell.replace(commits)))
    }
}

impl Drop for ArchivedCommitsScope {
    fn drop(&mut self) {
        let previous = std::mem::take(&mut self.0);
        ARCHIVED_COMMITS.with(|cell| *cell.borrow_mut() = previous);
    }
}

/// Shares the run's open-file observation with the rename until dropped.
struct RunProcessUseScope(Option<std::rc::Rc<crate::reclaim::OpenFileSnapshot>>);

impl RunProcessUseScope {
    fn enter(snapshot: std::rc::Rc<crate::reclaim::OpenFileSnapshot>) -> Self {
        Self(RUN_PROCESS_USE.with(|cell| cell.replace(Some(snapshot))))
    }
}

impl Drop for RunProcessUseScope {
    fn drop(&mut self) {
        let previous = self.0.take();
        RUN_PROCESS_USE.with(|cell| *cell.borrow_mut() = previous);
    }
}

/// Tells the move into the trash that the caller proved `session_id`'s
/// checkout identity itself (parking, under its lifecycle claim), until
/// dropped. It answers only the reuse guard's "creation time unknown"; every
/// other reuse refusal still applies.
pub(super) struct CheckoutIdentityProvenScope(Option<i64>);

impl CheckoutIdentityProvenScope {
    pub(super) fn enter(session_id: i64) -> Self {
        Self(IDENTITY_PROVEN_BY_CALLER.with(|cell| cell.replace(Some(session_id))))
    }
}

impl Drop for CheckoutIdentityProvenScope {
    fn drop(&mut self) {
        IDENTITY_PROVEN_BY_CALLER.with(|cell| cell.set(self.0));
    }
}

/// Tells the move into the trash that a snapshot holds `session_id`'s
/// checkout until dropped (see [`SNAPSHOT_COVERS`]). `holder_overridden` is
/// set when the recorded holder's liveness was overridden by the deadline.
pub(super) struct SnapshotCoversScope(Option<(i64, bool)>);

impl SnapshotCoversScope {
    pub(super) fn enter(session_id: i64, holder_overridden: bool) -> Self {
        Self(SNAPSHOT_COVERS.with(|cell| cell.replace(Some((session_id, holder_overridden)))))
    }
}

impl Drop for SnapshotCoversScope {
    fn drop(&mut self) {
        SNAPSHOT_COVERS.with(|cell| cell.set(self.0));
    }
}

/// A hard stop of the retirement decision: counted, never overridden.
pub(super) fn retire_hard_stop(code: &'static str) -> Result<RetireOutcome, BrokerOpError> {
    crate::phase_telemetry::add(
        super::retire_deadline::hard_stop_counter(code),
        std::time::Duration::ZERO,
    );
    Ok(RetireOutcome::Kept(code))
}

/// Lets `session_id`'s move into the trash pass its archived operation
/// state until dropped.
#[allow(dead_code)] // Phase 5 of the checkout lifecycle redesign deletes this.
struct OperationStateArchivedScope(Option<i64>);

impl OperationStateArchivedScope {
    #[allow(dead_code)] // Phase 5 of the checkout lifecycle redesign deletes this.
    fn enter(session_id: i64) -> Self {
        Self(OPERATION_STATE_ARCHIVED.with(|cell| cell.replace(Some(session_id))))
    }
}

impl Drop for OperationStateArchivedScope {
    fn drop(&mut self) {
        OPERATION_STATE_ARCHIVED.with(|cell| cell.set(self.0));
    }
}

thread_local! {
    /// The session whose checkout `finish` is removing on this thread, after
    /// proving it clean and delivered under the lifecycle claim.
    static FINISH_RETIREMENT: std::cell::Cell<Option<i64>> =
        const { std::cell::Cell::new(None) };
}

/// Whether `finish` is removing `session_id`'s proven checkout on this
/// thread: the removal moves it into the trash in one rename instead of
/// `git worktree remove` deleting it under the lifecycle claim.
pub(super) fn in_finish_retirement(session_id: i64) -> bool {
    FINISH_RETIREMENT.with(std::cell::Cell::get) == Some(session_id)
}

/// Marks `finish`'s removal of `session_id`'s checkout until dropped.
pub(super) struct FinishRetirementScope(Option<i64>);

impl FinishRetirementScope {
    pub(super) fn enter(session_id: i64) -> Self {
        Self(FINISH_RETIREMENT.with(|cell| cell.replace(Some(session_id))))
    }
}

impl Drop for FinishRetirementScope {
    fn drop(&mut self) {
        FINISH_RETIREMENT.with(|cell| cell.set(self.0));
    }
}

/// Meta key: why `finish` left a session's checkout in the pool (JSON:
/// session id to [`FinishKeep`]), read by the retirement lane.
pub(crate) const FINISH_KEEPS_KEY: &str = "checkout_retirement.finish_keeps";
/// Recorded finish keeps at most; the lowest ids go first.
const FINISH_KEEPS_MAX: usize = 16_384;

/// Why `finish` did not retire a checkout, recorded on the session.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct FinishKeep {
    /// `keep_worktree`, `dirty`, `not_proven_safe`, `not_broker_owned`,
    /// `policy_disabled`, `cleanup_plan_unsafe` or `removal_failed`.
    pub reason: String,
    pub at_ms: i64,
}

impl Broker {
    /// Record why `finish` left `session_id`'s checkout in the pool, and
    /// count it (`finish_retire_kept_<reason>`).
    pub(super) fn record_finish_keep(&self, session_id: i64, reason: &'static str) {
        crate::phase_telemetry::add(
            match reason {
                "keep_worktree" => "finish_retire_kept_keep_worktree",
                "dirty" => "finish_retire_kept_dirty",
                "not_proven_safe" => "finish_retire_kept_not_proven_safe",
                "not_broker_owned" => "finish_retire_kept_not_broker_owned",
                "policy_disabled" => "finish_retire_kept_policy_disabled",
                "cleanup_plan_unsafe" => "finish_retire_kept_cleanup_plan_unsafe",
                "removal_failed" => "finish_retire_kept_removal_failed",
                _ => "finish_retire_kept_other",
            },
            std::time::Duration::ZERO,
        );
        let at_ms = crate::clock::epoch_ms();
        crate::warn_unrecorded(
            "record why finish kept a checkout",
            self.update_meta_json(
                FINISH_KEEPS_KEY,
                |stored: &mut std::collections::BTreeMap<i64, FinishKeep>| {
                    stored.insert(
                        session_id,
                        FinishKeep {
                            reason: reason.to_string(),
                            at_ms,
                        },
                    );
                    while stored.len() > FINISH_KEEPS_MAX {
                        stored.pop_first();
                    }
                },
            ),
        );
    }

    /// Why `finish` left `session_id`'s checkout in the pool, if recorded.
    pub(crate) fn finish_keep(&self, session_id: i64) -> Option<FinishKeep> {
        self.meta_json::<std::collections::BTreeMap<i64, FinishKeep>>(FINISH_KEEPS_KEY)
            .remove(&session_id)
    }
}

/// `text` cut to [`RETIRE_KEEP_DETAIL_MAX`] bytes on a character boundary.
fn bounded_detail(text: &str) -> String {
    let mut end = text.len().min(RETIRE_KEEP_DETAIL_MAX);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    text[..end].to_string()
}

#[cfg(test)]
thread_local! {
    /// Test seam: the archive cap.
    static RETIRE_ARCHIVE_MAX_BYTES_FOR_TEST: std::cell::Cell<Option<u64>> =
        const { std::cell::Cell::new(None) };
    /// Test seam: runs after the plan, before the lifecycle claim.
    pub(super) static BEFORE_RETIRE_CLAIM: std::cell::RefCell<Option<Box<dyn FnMut()>>> =
        const { std::cell::RefCell::new(None) };
    /// Test seam: runs once a retirement run resolved the open paths.
    pub(super) static AFTER_OPEN_PATHS: std::cell::RefCell<Option<Box<dyn FnMut()>>> =
        const { std::cell::RefCell::new(None) };
}

#[cfg(test)]
type BeforeTimedStep = Box<dyn FnMut(&mut RetireRun, &'static str)>;

#[cfg(test)]
thread_local! {
    /// Test seam: runs before a judgement's `plan`, `archive` or
    /// `operation` (abandoned-operation archive) starts.
    static BEFORE_TIMED_STEP: std::cell::RefCell<Option<BeforeTimedStep>> =
        const { std::cell::RefCell::new(None) };
}

#[cfg(test)]
fn run_before_timed_step(run: &mut RetireRun, step: &'static str) {
    BEFORE_TIMED_STEP.with(|hook| {
        if let Some(hook) = hook.borrow_mut().as_mut() {
            hook(run, step);
        }
    });
}

#[cfg(not(test))]
#[allow(dead_code)] // Phase 5 of the checkout lifecycle redesign deletes this.
fn run_before_timed_step(_run: &mut RetireRun, _step: &'static str) {}

/// Use `cap` as the archive cap on this test thread until the guard drops.
#[cfg(test)]
pub(crate) fn retire_archive_cap_for_test(cap: u64) -> RetireArchiveCapRestore {
    RetireArchiveCapRestore(RETIRE_ARCHIVE_MAX_BYTES_FOR_TEST.with(|cell| cell.replace(Some(cap))))
}

/// Restores the previous archive cap when dropped.
#[cfg(test)]
pub(crate) struct RetireArchiveCapRestore(Option<u64>);

#[cfg(test)]
impl Drop for RetireArchiveCapRestore {
    fn drop(&mut self) {
        RETIRE_ARCHIVE_MAX_BYTES_FOR_TEST.with(|cell| cell.set(self.0));
    }
}

#[allow(dead_code)] // Phase 5 of the checkout lifecycle redesign deletes this.
fn retire_archive_max_bytes() -> u64 {
    #[cfg(test)]
    if let Some(cap) = RETIRE_ARCHIVE_MAX_BYTES_FOR_TEST.with(std::cell::Cell::get) {
        return cap;
    }
    RETIRE_ARCHIVE_MAX_BYTES
}

#[cfg(test)]
thread_local! {
    /// Test seam: runs after an operation archive is written, before the
    /// sources are re-checked and the checkout moves.
    pub(super) static BEFORE_OPERATION_MOVE: std::cell::RefCell<Option<Box<dyn FnMut()>>> =
        const { std::cell::RefCell::new(None) };
}

#[cfg(test)]
fn run_before_operation_move() {
    BEFORE_OPERATION_MOVE.with(|hook| {
        if let Some(hook) = hook.borrow_mut().as_mut() {
            hook();
        }
    });
}

#[cfg(not(test))]
#[allow(dead_code)] // Phase 5 of the checkout lifecycle redesign deletes this.
fn run_before_operation_move() {}

#[cfg(test)]
fn run_before_retire_claim() {
    BEFORE_RETIRE_CLAIM.with(|hook| {
        if let Some(hook) = hook.borrow_mut().as_mut() {
            hook();
        }
    });
}

#[cfg(not(test))]
fn run_before_retire_claim() {}

/// How one retirement attempt ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RetireOutcome {
    /// Its content is in Git: moved into the trash without an archive.
    RetiredClean,
    /// Archived, verified, then moved into the trash.
    #[allow(dead_code)]
    // Phase 5 of the checkout lifecycle redesign deletes this.
    RetiredArchived { bytes: u64 },
    /// A closed session's long-abandoned merge, rebase, cherry-pick, revert
    /// or bisect: its operation state, index and changed files archived and
    /// verified, its commits pinned, then moved into the trash.
    #[allow(dead_code)]
    // Phase 5 of the checkout lifecycle redesign deletes this.
    RetiredOperationArchived { bytes: u64 },
    /// Removed past its deadline, with the transient keeps it overrode
    /// recorded (`checkout_retirement.forced`).
    RetiredForced,
    /// Kept for now; the code names the precondition (counter
    /// `checkout_retirement_kept_<code>`).
    Kept(&'static str),
}

impl RetireOutcome {
    fn counter(self) -> &'static str {
        match self {
            Self::RetiredClean => "checkout_retirement_retired_clean",
            Self::RetiredArchived { .. } => "checkout_retirement_retired_archived",
            Self::RetiredOperationArchived { .. } => {
                "checkout_retirement_retired_operation_archived"
            }
            Self::RetiredForced => "checkout_retirement_retired_forced",
            Self::Kept(code) => kept_counter(code),
        }
    }

    fn retired(self) -> bool {
        !matches!(self, Self::Kept(_))
    }
}

/// Paths named in an `archive_too_large` keep, at most.
#[allow(dead_code)] // Phase 5 of the checkout lifecycle redesign deletes this.
const LARGEST_PATHS_NAMED: usize = 5;

/// The keep detail of a checkout whose archive would exceed the cap: the
/// total and its largest untracked or ignored files, by size (paths and
/// sizes only), plus the patches when they are large.
#[allow(dead_code)] // Phase 5 of the checkout lifecycle redesign deletes this.
fn largest_paths_detail(plan: &crate::cleanup_resolve::CleanupResolvePlan, bytes: u64) -> String {
    let mut files = plan
        .untracked_files
        .iter()
        .chain(plan.ignored_files.iter())
        .map(|file| (file.bytes, file.path.as_str()))
        .collect::<Vec<_>>();
    files.sort_by(|left, right| right.cmp(left));
    let mut named = files
        .into_iter()
        .take(LARGEST_PATHS_NAMED)
        .map(|(size, path)| format!("{path} ({} MiB)", size / (1024 * 1024)))
        .collect::<Vec<_>>();
    for (label, size) in [
        ("staged changes", plan.staged_patch_bytes),
        ("unstaged changes", plan.unstaged_patch_bytes),
    ] {
        if size >= 1024 * 1024 {
            named.push(format!("{label} ({} MiB)", size / (1024 * 1024)));
        }
    }
    format!(
        "the archive would hold {} MiB, over the {} MiB cap; largest: {}",
        bytes / (1024 * 1024),
        retire_archive_max_bytes() / (1024 * 1024),
        named.join(", ")
    )
}

/// The phase counter of one keep, by code.
fn kept_counter(code: &'static str) -> &'static str {
    match code {
        "not_closed" => "checkout_retirement_kept_not_closed",
        "adopted" => "checkout_retirement_kept_adopted",
        "checkout_missing" => "checkout_retirement_kept_checkout_missing",
        "not_owned" => "checkout_retirement_kept_not_owned",
        "ownership_unknown" => "checkout_retirement_kept_ownership_unknown",
        "open_session" => "checkout_retirement_kept_open_session",
        "open_session_unknown" => "checkout_retirement_kept_open_session_unknown",
        "lease_held" => "checkout_retirement_kept_lease_held",
        "lease_unknown" => "checkout_retirement_kept_lease_unknown",
        "gate_running" => "checkout_retirement_kept_gate_running",
        "gates_unknown" => "checkout_retirement_kept_gates_unknown",
        "operation_unresolved" => "checkout_retirement_kept_operation_unresolved",
        "operations_unknown" => "checkout_retirement_kept_operations_unknown",
        "operation_in_progress" => "checkout_retirement_kept_operation_in_progress",
        "operation_state_unknown" => "checkout_retirement_kept_operation_state_unknown",
        "orphan_cleanup_refused" => "checkout_retirement_kept_orphan_cleanup_refused",
        "process_using_checkout" => "checkout_retirement_kept_process_using_checkout",
        "process_use_unknown" => "checkout_retirement_kept_process_use_unknown",
        "plan_context_unavailable" => "checkout_retirement_kept_plan_context_unavailable",
        "plan_refused" => "checkout_retirement_kept_plan_refused",
        "inspection_failed" => "checkout_retirement_kept_inspection_failed",
        "lifecycle_busy" => "checkout_retirement_kept_lifecycle_busy",
        "changed_session" => "checkout_retirement_kept_changed_session",
        "changed_head" => "checkout_retirement_kept_changed_head",
        "changed_policy_unavailable" => "checkout_retirement_kept_changed_policy_unavailable",
        "changed_uncommitted" => "checkout_retirement_kept_changed_uncommitted",
        "changed_operation" => "checkout_retirement_kept_changed_operation",
        "changed_stash" => "checkout_retirement_kept_changed_stash",
        "changed_ignored" => "checkout_retirement_kept_changed_ignored",
        "changed_unclean_other" => "checkout_retirement_kept_changed_unclean_other",
        "changed_unclean_unknown" => "checkout_retirement_kept_changed_unclean_unknown",
        "changed_after_archive" => "checkout_retirement_kept_changed_after_archive",
        "trash_refused" => "checkout_retirement_kept_trash_refused",
        "archive_too_large" => "checkout_retirement_kept_archive_too_large",
        "archive_failed" => "checkout_retirement_kept_archive_failed",
        "archive_environment_denied" => "checkout_retirement_kept_archive_environment_denied",
        "archive_cleanup_failed" => "checkout_retirement_kept_archive_cleanup_failed",
        "deadline" => "checkout_retirement_kept_deadline",
        "out_of_time" => "checkout_retirement_kept_out_of_time",
        "cut_short" => "checkout_retirement_kept_cut_short",
        "volume_turn_error" => "checkout_retirement_kept_volume_turn_error",
        "deferred_to_lane" => "checkout_retirement_kept_deferred_to_lane",
        "archive_deferred" => "checkout_retirement_kept_archive_deferred",
        "volume_turn_unavailable" => "checkout_retirement_kept_volume_turn_unavailable",
        "inspection_deferred" => "checkout_retirement_kept_inspection_deferred",
        "operation_archive_failed" => "checkout_retirement_kept_operation_archive_failed",
        "holder_alive" => "checkout_retirement_kept_holder_alive",
        "holder_unknown" => "checkout_retirement_kept_holder_unknown",
        "leftover_superseded" => "checkout_retirement_kept_leftover_superseded",
        "artifact_use_contended" => "checkout_retirement_kept_artifact_use_contended",
        "artifact_use_unknown" => "checkout_retirement_kept_artifact_use_unknown",
        "worktree_locked" => "checkout_retirement_kept_worktree_locked",
        "snapshot_nested_repository" => "checkout_retirement_kept_snapshot_nested_repository",
        "snapshot_index_flags" => "checkout_retirement_kept_snapshot_index_flags",
        "snapshot_submodule_unsaved" => "checkout_retirement_kept_snapshot_submodule_unsaved",
        "snapshot_too_large" => "checkout_retirement_kept_snapshot_too_large",
        "snapshot_deadline" => "checkout_retirement_kept_snapshot_deadline",
        "snapshot_failed" => "checkout_retirement_kept_snapshot_failed",
        "snapshot_environment_denied" => "checkout_retirement_kept_snapshot_environment_denied",
        "sandboxed_context" => "checkout_retirement_kept_sandboxed_context",
        "changed_tree" => "checkout_retirement_kept_changed_tree",
        "environments_unavailable" => "checkout_retirement_kept_environments_unavailable",
        "would_force" => "checkout_retirement_kept_would_force",
        "would_remove_dirty" => "checkout_retirement_kept_would_remove_dirty",
        "force_paced" => "checkout_retirement_kept_force_paced",
        _ => "checkout_retirement_kept_other",
    }
}

/// The keep code of a re-check under the lifecycle claim that found the
/// checkout unclean, by the reason proof 3 gave
/// ([`crate::auto_cleanup::kept_reason_code`]): each cause is counted on its
/// own instead of one `changed`.
#[allow(dead_code)] // Phase 5 of the checkout lifecycle redesign deletes this.
fn recheck_keep_code(reason: &str) -> &'static str {
    // By the reason's own opening words first: a stash entry quotes its
    // commit subject, which may hold any other code's words.
    if reason.starts_with("a stash was made on ") {
        return "changed_stash";
    }
    if reason.starts_with("ignored content requires explicit cleanup") {
        return "changed_ignored";
    }
    // "<count> uncommitted or untracked path(s), first: <path>" or "at least
    // 1 ...": the path may hold any other code's words.
    let counted = reason.strip_prefix("at least ").unwrap_or(reason);
    let digits = counted.len()
        - counted
            .trim_start_matches(|c: char| c.is_ascii_digit())
            .len();
    if digits > 0 && counted[digits..].starts_with(" uncommitted or untracked path(s)") {
        return "changed_uncommitted";
    }
    match crate::auto_cleanup::kept_reason_code(reason) {
        "uncommitted_changes" => "changed_uncommitted",
        "operation_in_progress" => "changed_operation",
        "stash" => "changed_stash",
        "ignored_content" => "changed_ignored",
        _ => "changed_unclean_other",
    }
}

/// Consecutive archive-destination denials in this repository, and until
/// when archives are not attempted (epoch ms). Measured on the busiest
/// repository, all 15 of a day's `archive_failed` keeps were the archive
/// destination refusing `mkdir` (`Operation not permitted`) in two worker
/// runs that had inherited a sandboxed caller's sandbox.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct ArchiveDenialBackoff {
    pub(crate) consecutive: u32,
    pub(crate) until_ms: i64,
}

/// Meta key of [`ArchiveDenialBackoff`].
const CHECKOUT_RETIREMENT_ARCHIVE_DENIED_KEY: &str = "checkout_retirement.archive_denied";
/// The first back-off after repeated destination denials, doubling to
/// [`ARCHIVE_DENIAL_BACKOFF_MAX_MS`].
#[allow(dead_code)] // Phase 5 of the checkout lifecycle redesign deletes this.
const ARCHIVE_DENIAL_BACKOFF_FIRST_MS: i64 = 10 * 60 * 1_000;
#[allow(dead_code)] // Phase 5 of the checkout lifecycle redesign deletes this.
const ARCHIVE_DENIAL_BACKOFF_MAX_MS: i64 = 6 * 3_600_000;
/// Consecutive denials at or above which `broker status` says so.
pub(crate) const ARCHIVE_DENIAL_ADVICE_AT: u32 = 3;

impl ArchiveDenialBackoff {
    /// After one more destination denial at `now_ms`: the first is retried
    /// by the next run; from the second on, archives wait 10 minutes,
    /// doubling to 6 hours.
    #[allow(dead_code)] // Phase 5 of the checkout lifecycle redesign deletes this.
    pub(crate) fn after_denial(self, now_ms: i64) -> Self {
        let consecutive = self.consecutive.saturating_add(1);
        let until_ms = if consecutive < 2 {
            0
        } else {
            let doublings = (consecutive - 2).min(16);
            now_ms.saturating_add(
                ARCHIVE_DENIAL_BACKOFF_FIRST_MS
                    .saturating_mul(1_i64 << doublings)
                    .min(ARCHIVE_DENIAL_BACKOFF_MAX_MS),
            )
        };
        Self {
            consecutive,
            until_ms,
        }
    }

    /// Archives wait at `now_ms`.
    #[allow(dead_code)] // Phase 5 of the checkout lifecycle redesign deletes this.
    pub(crate) fn waiting(self, now_ms: i64) -> bool {
        now_ms < self.until_ms
    }
}

/// Keeps about the checkout's content or ownership, which only a change to
/// its HEAD or index (or time) lifts: remembered, so the next lap does not
/// plan them again. Every other keep (a process, a lease, a gate, an open
/// session, contention, time) is asked again on the next run.
fn remembered_keep(code: &str) -> bool {
    matches!(
        code,
        // Conditions that hold run after run until the checkout or its
        // records change (0.8.146 on the busiest repository re-examined 16
        // to 18 `operation_state_unknown`, 2 to 3 `ownership_unknown`, one
        // `lease_held` and one `operation_unresolved` every run), shown by
        // `broker status` while remembered.
        "operation_state_unknown"
            | "ownership_unknown"
            | "lease_held"
            | "operation_unresolved"
            | "orphan_cleanup_refused"
            | "plan_refused"
            | "inspection_failed"
            | "out_of_time"
            | "archive_too_large"
            | "archive_failed"
            | "archive_cleanup_failed"
            | "operation_archive_failed"
            | "operation_in_progress"
            | "not_owned"
            | "adopted"
            | "trash_refused"
            // A report-only deadline verdict and a snapshot that cannot be
            // taken cost a whole judgement each; they back off like the rest.
            | "would_force"
            | "would_remove_dirty"
            | "worktree_locked"
            | "snapshot_nested_repository"
            | "snapshot_index_flags"
            | "snapshot_submodule_unsaved"
            | "snapshot_too_large"
            | "snapshot_failed"
            // The environment refused the snapshot's write: judged again
            // after the back-off, from whatever context runs next.
            | "snapshot_environment_denied"
            // A stash made on the session's branch: the plan does not
            // look at stashes, so the re-check under the claim refused the
            // same checkout on every run. It stays kept (the stash is
            // somebody's parked work), now with the back-off.
            | "changed_stash"
    )
}

/// Keeps of an archive attempt: they follow one another on one checkout, so
/// its attempts are counted through them.
fn archive_attempt_keep(code: &str) -> bool {
    matches!(
        code,
        "out_of_time" | "archive_failed" | "archive_cleanup_failed"
    )
}

/// One remembered keep.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct RetireKeep {
    /// HEAD and index modification time when it was kept.
    pub key: String,
    pub reason: String,
    pub at_ms: i64,
    pub attempts: u32,
    /// One of those attempts ran out of time.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub out_of_time: bool,
    /// Why, in the words of the step that refused (a plan refusal, an
    /// archive or cleanup error), bounded; shown per session by
    /// `broker gc plan --json`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    /// [`KEEP_DECISION_VERSION`] when it was kept; 0 for a record that
    /// predates the field.
    #[serde(default)]
    pub version: u32,
}

/// Whether a remembered keep still stands under the current decision. One
/// made by an older decision, or for a reason the decision no longer
/// produces ([`CodeClass::Obsolete`](super::retire_deadline::CodeClass)), is
/// not replayed. `orphan_cleanup_refused` has no class of its own (an orphan
/// is still resumed through `finish cleanup`, phase 5 revisits it) and
/// stands.
fn keep_is_current(keep: &RetireKeep) -> bool {
    use super::retire_deadline::{CodeClass, classify};
    keep.version >= KEEP_DECISION_VERSION
        && (keep.reason == "orphan_cleanup_refused"
            || classify(&keep.reason) != CodeClass::Obsolete)
}

/// Evidence one retirement run takes once and shares with every session it
/// judges: no per-session re-reading of the live sessions, and one host-wide
/// open-file observation for the whole run (a judgement past its slice takes
/// another before its move).
pub(crate) struct RetireRun {
    open_paths: Vec<(i64, crate::auto_cleanup::ResolvedWorktreePath)>,
    /// The run's open-file observation: `None` until the first checkout
    /// reaches the process-use precondition, then reused for every later
    /// one however old (the deleter re-checks before deleting anything).
    /// An observation that could not be taken completely is the error.
    process_use: Option<Result<std::rc::Rc<crate::reclaim::OpenFileSnapshot>, String>>,
    /// When [`Self::process_use`] was observed.
    process_use_taken_at: Option<Instant>,
    #[allow(dead_code)]
    // Phase 5 of the checkout lifecycle redesign deletes this.
    plan_context: Option<crate::cleanup_resolve::CleanupResolveRetirementContext>,
    deadline: Instant,
    /// The lane's own deadline, which an archive may use past the sweep's.
    archive_deadline: Instant,
    /// Inline retirement at close: only the clean, no-archive path; anything
    /// needing an archive is left to the lane.
    inline: bool,
    /// An operation state older than this (ms) in a closed session's
    /// checkout is abandoned: archived, then the checkout is retired.
    #[allow(dead_code)]
    // Phase 5 of the checkout lifecycle redesign deletes this.
    abandoned_operation_after_ms: i64,
    /// The refusing step's own words for the last keep, if it had any.
    keep_detail: Option<String>,
    /// The archive the last judgement wrote before it retired the checkout.
    saved_in: Option<super::tombstone::SavedIn>,
    /// The last inspection this run could not complete (session and the
    /// failing step), retried next run rather than remembered.
    last_inspection_failure: Option<String>,
    /// The environment refused an archive write this run (`EPERM` or
    /// `EACCES`: this worker inherited a sandboxed caller's sandbox, or a
    /// volume refused writes): no further archive is attempted this run.
    #[allow(dead_code)]
    // Phase 5 of the checkout lifecycle redesign deletes this.
    archive_environment_denied: bool,
    /// The plan inspections this run started and how they ended.
    inspections: InspectionStats,
    /// The host-wide lock a judgement holds for its whole length so one
    /// Git inspection at a time runs on the checkouts' volume (the
    /// retirement lane process sets it); `None` judges without it.
    volume_turn: Option<PathBuf>,
    /// When the lane process ends; `None` outside the lane process.
    lane_end: Option<Instant>,
    /// The lane run may still give one judgement longer than a slice.
    long_slot: bool,
    /// Checkouts this lane run cut short with less than a full slice: each
    /// is tried once more with a whole one.
    short_cuts: std::collections::BTreeSet<i64>,
    /// The judgement under way got its own deadline at its plan, past the
    /// slice's: the move into the trash takes its own open-file observation
    /// instead of reusing the run's.
    extended: bool,
    /// That deadline is the long one.
    long: bool,
    /// How long the judgement under way was granted.
    granted: std::time::Duration,
    /// Checkouts this run removed past their deadline, capped at
    /// [`super::retire_deadline::FORCED_PER_RUN`].
    pub(super) forced: usize,
}

/// How long one lap inspection's Git listing (the eligibility `git status`
/// and the archive inventory's untracked listing) may take, instead of the
/// 15 s an interactive cleanup gets, still bounded by the lap's deadline.
/// On 0.8.142 on the busiest repository every timed-out inspection stopped
/// at 15 s (13 of them in 4 passes, 79 to 81 s of an 81 to 84 s lap) while
/// a successful plan took about 13 s: a cold first walk of a checkout of
/// ~17,000 tracked files on a contended volume needs a little more than 15
/// s, and the walks after it are warm.
const RETIRE_INSPECTION_ALLOWANCE: std::time::Duration = std::time::Duration::from_secs(60);
/// The least lap time left for a lap to start an inspection: its allowance.
#[cfg(not(test))]
const RETIRE_INSPECTION_MIN_LEFT: std::time::Duration = RETIRE_INSPECTION_ALLOWANCE;
#[cfg(test)]
const RETIRE_INSPECTION_MIN_LEFT: std::time::Duration = std::time::Duration::from_secs(1);

/// The plan inspections of one retirement run (both laps), recorded per
/// pass in the `checkout_retirement` attachment.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct InspectionStats {
    /// Plans started.
    pub started: usize,
    /// Plans that completed (whatever they then decided).
    pub succeeded: usize,
    /// Plans whose inspection failed or timed out on its own
    /// (`inspection_failed`).
    pub failed: usize,
    /// Plans the lap's own deadline cut short (`deadline`).
    pub cut_by_deadline: usize,
    /// Plans that refused the checkout (`plan_refused`, or no context).
    pub refused: usize,
    /// Milliseconds of each plan that completed.
    pub succeeded_ms: Vec<u64>,
}

impl InspectionStats {
    /// The median duration of a plan that completed (ms), `None` without
    /// one; of an even count, the lower middle.
    pub(crate) fn median_succeeded_ms(&self) -> Option<u64> {
        let mut sorted = self.succeeded_ms.clone();
        sorted.sort_unstable();
        sorted.get(sorted.len().saturating_sub(1) / 2).copied()
    }
}

impl RetireRun {
    /// The keep of a checkout whose plan left too little time for its archive.
    #[allow(dead_code)] // Phase 5 of the checkout lifecycle redesign deletes this.
    fn archive_deferred_keep(&mut self, session_id: i64) -> &'static str {
        if self.lane_end.is_some() {
            self.out_of_time_keep(session_id)
        } else {
            "archive_deferred"
        }
    }

    /// The keep of a judgement its deadline cut short. In the lane process,
    /// after a full slice, it is remembered (`out_of_time`), so it is not
    /// redone from nothing every slice. After less, the lap stops there once
    /// per run (`cut_short`), for the next slice to give it a whole one.
    /// Otherwise `deadline`: no verdict, judged again by the next lap.
    #[allow(dead_code)] // Phase 5 of the checkout lifecycle redesign deletes this.
    fn out_of_time_keep(&mut self, session_id: i64) -> &'static str {
        if self.lane_end.is_none() {
            "deadline"
        } else if self.granted >= RETIRE_FULL_SLICE {
            "out_of_time"
        } else if self.short_cuts.insert(session_id) {
            "cut_short"
        } else {
            "deadline"
        }
    }

    /// The run's sweep deadline.
    pub(super) fn deadline(&self) -> Instant {
        self.deadline
    }

    /// How old the run's open-file observation is (`None`: not taken yet).
    pub(super) fn process_use_age(&self) -> Option<std::time::Duration> {
        self.process_use_taken_at.map(|taken| taken.elapsed())
    }

    /// Make the run's open-file observation look `by` older.
    #[cfg(test)]
    pub(super) fn age_process_use_for_test(&mut self, by: std::time::Duration) {
        self.process_use_taken_at = self
            .process_use_taken_at
            .and_then(|taken| taken.checked_sub(by));
    }

    /// The keep code when `worktree` overlaps the checkout of an open
    /// session other than `session_id`, or its overlap is unknown.
    pub(super) fn open_session_keep(
        &self,
        session_id: i64,
        worktree: &Path,
    ) -> Option<&'static str> {
        let candidate = crate::auto_cleanup::ResolvedWorktreePath::resolve(worktree);
        for (open_id, open_path) in &self.open_paths {
            if *open_id == session_id {
                continue;
            }
            match crate::auto_cleanup::live_worktree_overlap(&candidate, open_path) {
                crate::auto_cleanup::LiveOverlapEvidence::Disjoint => {}
                crate::auto_cleanup::LiveOverlapEvidence::Overlap => return Some("open_session"),
                crate::auto_cleanup::LiveOverlapEvidence::Unknown => {
                    return Some("open_session_unknown");
                }
            }
        }
        None
    }

    /// The run's open-file observation, taken on first use within
    /// [`RETIRE_PROCESS_USE_BUDGET`] (never past the run's deadline).
    pub(super) fn process_use(
        &mut self,
    ) -> Result<std::rc::Rc<crate::reclaim::OpenFileSnapshot>, String> {
        if self.process_use.is_none() {
            let budget = self
                .deadline
                .saturating_duration_since(Instant::now())
                .min(RETIRE_PROCESS_USE_BUDGET);
            let started = Instant::now();
            let mut observed = crate::session_holder::retirement_run_process_use_snapshot(budget);
            let elapsed = started.elapsed();
            crate::phase_telemetry::add("checkout_retirement_process_snapshot", elapsed);
            if matches!(
                observed,
                crate::reclaim::OpenFileSnapshot::Incomplete { .. }
            ) {
                match process_use_failure(elapsed, budget) {
                    // `lsof` ran out of time (on the busiest repository, 10.4
                    // to 10.9 s against 10 s under a load of 24 to 74, while
                    // the same run's later observations took 1.7 to 4.7 s):
                    // one retry with a longer limit, when the run has room,
                    // instead of a lap that judges nothing.
                    ProcessUseFailure::TimedOut => {
                        let retry_budget = self
                            .deadline
                            .saturating_duration_since(Instant::now())
                            .min(RETIRE_PROCESS_USE_RETRY_LIMIT);
                        if retry_budget > RETIRE_PROCESS_USE_BUDGET {
                            crate::phase_telemetry::add(
                                "checkout_retirement_process_snapshot_retried",
                                std::time::Duration::ZERO,
                            );
                            let retry_started = Instant::now();
                            observed =
                                crate::session_holder::retirement_run_process_use_snapshot_with_limit(
                                    retry_budget,
                                    RETIRE_PROCESS_USE_RETRY_LIMIT,
                                );
                            crate::phase_telemetry::add(
                                "checkout_retirement_process_snapshot_retry",
                                retry_started.elapsed(),
                            );
                            if matches!(observed, crate::reclaim::OpenFileSnapshot::Complete(_)) {
                                crate::phase_telemetry::add(
                                    "checkout_retirement_process_snapshot_retry_recovered",
                                    std::time::Duration::ZERO,
                                );
                            }
                        }
                    }
                    // Refused at once (a sandboxed caller's worker): no retry
                    // can see more; the run stops at the first checkout that
                    // needs it, and the lane is left to an unsandboxed runner.
                    ProcessUseFailure::Refused => {
                        crate::phase_telemetry::add(
                            "checkout_retirement_process_listing_refused",
                            std::time::Duration::ZERO,
                        );
                    }
                }
            }
            self.process_use_taken_at = Some(Instant::now());
            self.process_use = Some(match observed {
                crate::reclaim::OpenFileSnapshot::Incomplete { reason, .. } => {
                    crate::phase_telemetry::add(
                        "checkout_retirement_process_snapshot_unavailable",
                        std::time::Duration::ZERO,
                    );
                    Err(reason)
                }
                complete => Ok(std::rc::Rc::new(complete)),
            });
        }
        self.process_use
            .clone()
            .unwrap_or_else(|| Err("process use was not observed".into()))
    }
}

impl Broker {
    /// After a restore: mark the session's preparation stale for the
    /// outputs its preparation declares (none of them is archived) and leave
    /// the same notice as an idle strip. Returns the prepare command, or
    /// `None` when the repository declares no preparation.
    pub(super) fn flag_restored_dependencies(
        &self,
        path: &Path,
        session_id: i64,
    ) -> Option<String> {
        let declared: Vec<String> = crate::preparation::load_config(path)
            .ok()
            .flatten()?
            .steps
            .iter()
            .flat_map(|step| step.outputs.iter())
            .map(|output| output.trim_end_matches(['/', '\\']).to_string())
            .filter(|output| !output.is_empty())
            .collect();
        if declared.is_empty() {
            return None;
        }
        crate::warn_unrecorded(
            "mark a restored session's preparation stale",
            crate::preparation::mark_stripped(self.main_root(), session_id, &declared)
                .map_err(|error| error.to_string()),
        );
        let notice = super::strip_idle::write_restore_notice(path, session_id, &declared);
        crate::phase_telemetry::add(
            if notice == super::strip_idle::NoticeOutcome::Written {
                "checkout_restore_notice_written"
            } else {
                "checkout_restore_notice_not_written"
            },
            std::time::Duration::ZERO,
        );
        Some(crate::preparation::prepare_command(session_id))
    }
}

/// Whether `archive` is an operation archive (`<id>-operation-…`, schema
/// `aethyme-operation-archive-v1`), which restore does not read.
pub(crate) fn is_operation_archive(archive: &Path) -> bool {
    archive
        .file_name()
        .and_then(|name| name.to_str())
        .and_then(|name| name.split_once('-'))
        .is_some_and(|(_, rest)| rest.starts_with("operation-"))
}

/// Why nothing is adopted at `path`: a restore there did not complete.
pub(crate) fn restore_incomplete_reason(path: &Path) -> String {
    format!(
        "a restore into {} did not complete and its partial checkout could not be removed; \
         inspect {}, remove it with `git worktree remove --force`, delete {}, then retry",
        path.display(),
        crate::cleanup_resolve::restore_staging_path(path).display(),
        crate::cleanup_resolve::restore_incomplete_marker(path).display()
    )
}

/// What a restore for reuse put back, for the command's output.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub(crate) struct CheckoutRestored {
    pub path: PathBuf,
    pub archive: PathBuf,
    pub branch: String,
    /// The archived HEAD the checkout is at.
    pub head: String,
    pub branch_recreated: bool,
    pub bundle_used: bool,
    /// Set when the branch was not at the archived HEAD: the checkout is
    /// detached there.
    pub detached: Option<DetachedRestore>,
    /// The one command that rebuilds the dependencies a restore never
    /// brings back, when the repository declares its preparation.
    pub next_action: Option<String>,
    /// Set when the checkout came back from its snapshot, not an archive.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub snapshot: Option<SnapshotRestore>,
}

/// How restoring a checkout from its snapshot ended.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub(crate) struct SnapshotRestore {
    /// `restored`, `base_moved`, `snapshot_restore_conflicted`,
    /// `snapshot_restore_verify_failed` or `snapshot_restore_failed`.
    pub status: &'static str,
    /// The checkout was not at the snapshot's HEAD: the state was applied on
    /// the branch's new tip.
    pub base_moved: bool,
    /// The snapshot's HEAD is not on the session branch: the checkout is at
    /// H, on a `<branch>-restored` branch or detached, not on the branch tip.
    pub off_branch: bool,
    /// Paths the apply could not merge.
    pub conflicted: Vec<String>,
    /// What to do when the edits did not come back whole.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub next_action: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub(crate) struct DetachedRestore {
    pub branch_tip: String,
    pub archived_head: String,
    /// Keeps the restored state on a new branch; compare it with the branch
    /// before choosing.
    pub reconcile_command: String,
    pub compare_command: String,
}

impl CheckoutRestored {
    fn new(
        path: &Path,
        archive: &Path,
        branch: &str,
        restored: &crate::cleanup_resolve::ArchiveRestore,
    ) -> Self {
        let quoted = format!("'{}'", path.display().to_string().replace('\'', "'\\''"));
        Self {
            path: path.to_path_buf(),
            archive: archive.to_path_buf(),
            branch: branch.to_string(),
            head: restored.head.clone(),
            branch_recreated: restored.branch_recreated,
            bundle_used: restored.bundle_used,
            detached: restored
                .detached_branch_tip
                .as_ref()
                .map(|tip| DetachedRestore {
                    branch_tip: tip.clone(),
                    archived_head: restored.head.clone(),
                    reconcile_command: format!("git -C {quoted} switch -c '{branch}-restored'"),
                    compare_command: format!(
                        "git -C {quoted} log --oneline --left-right {}...{tip}",
                        restored.head
                    ),
                }),
            next_action: None,
            snapshot: None,
        }
    }

    fn new_from_snapshot(
        path: &Path,
        snapshot_ref: &str,
        branch: &str,
        branch_recreated: bool,
        snapshot: SnapshotRestore,
    ) -> Self {
        Self {
            path: path.to_path_buf(),
            archive: PathBuf::from(snapshot_ref),
            branch: branch.to_string(),
            head: String::new(),
            branch_recreated,
            bundle_used: false,
            detached: None,
            next_action: None,
            snapshot: Some(snapshot),
        }
    }

    /// The lines printed after a restore; the detached case first and loud.
    pub(crate) fn lines(&self) -> Vec<String> {
        let mut lines = Vec::new();
        if let Some(detached) = &self.detached {
            lines.push(format!(
                "WARNING: branch {} moved since the checkout was archived (tip {}); the restored \
                 checkout is DETACHED at the archived HEAD {}.",
                self.branch, detached.branch_tip, detached.archived_head
            ));
            lines.push(format!("  compare:   {}", detached.compare_command));
            lines.push(format!("  reconcile: {}", detached.reconcile_command));
        }
        if let Some(snapshot) = &self.snapshot {
            if snapshot.off_branch {
                lines.push(format!(
                    "WARNING: the saved commits are not on branch {}; the checkout is at the saved HEAD, not the branch tip.",
                    self.branch
                ));
            }
            match snapshot.status {
                "restored" => {}
                "base_moved" => lines.push(format!(
                    "WARNING: branch {} moved since the checkout was removed; its saved edits were applied on the new tip and could not be verified.",
                    self.branch
                )),
                status => lines.push(format!(
                    "WARNING: {status}: the saved edits did not apply cleanly{}; the snapshot ref {} is kept.",
                    if snapshot.conflicted.is_empty() {
                        String::new()
                    } else {
                        format!(" ({})", snapshot.conflicted.join(", "))
                    },
                    self.archive.display()
                )),
            }
            if let Some(next) = &snapshot.next_action {
                lines.push(format!("  next: {next}"));
            }
        }
        lines.push(format!(
            "Restored the checkout at {} from {}{}.",
            self.path.display(),
            self.archive.display(),
            if self.branch_recreated {
                format!(" (branch {} recreated)", self.branch)
            } else {
                String::new()
            }
        ));
        if let Some(next) = &self.next_action {
            lines.push(format!(
                "Dependencies are not restored; prepare the session again before building or testing: {next}"
            ));
        }
        lines
    }
}

thread_local! {
    static LAST_CHECKOUT_RESTORE: std::cell::RefCell<Option<CheckoutRestored>> =
        const { std::cell::RefCell::new(None) };
}

/// The restore the last [`Broker::recreate_retired_checkout`] on this
/// thread performed, if any (taken once).
pub(crate) fn take_last_checkout_restore() -> Option<CheckoutRestored> {
    LAST_CHECKOUT_RESTORE.with(|cell| cell.borrow_mut().take())
}

/// The restore the last one on this thread performed, left in place for
/// [`take_last_checkout_restore`] (the reuse command reads it after the
/// parked-checkout restore that made it reported it too).
pub(super) fn peek_last_checkout_restore() -> Option<CheckoutRestored> {
    LAST_CHECKOUT_RESTORE.with(|cell| cell.borrow().clone())
}

/// The next step after restoring a checkout from its snapshot, `None` when
/// nothing needs doing.
#[allow(clippy::too_many_arguments)]
fn snapshot_next_action(
    status: &str,
    path: &Path,
    snapshot_ref: &str,
    branch: &str,
    head: Option<&str>,
    base_moved: bool,
    off_branch: bool,
    restored_branch: Option<&str>,
) -> Option<String> {
    let mut steps = Vec::new();
    if !matches!(status, "restored" | "base_moved") {
        steps.push(format!(
            "resolve the conflicts in {}, or inspect the saved state with `git log -p {snapshot_ref}`",
            path.display()
        ));
    }
    if off_branch {
        let place = restored_branch.map_or_else(
            || "detached at the saved HEAD".to_string(),
            |name| format!("on branch {name}"),
        );
        steps.push(format!(
            "the saved commits are not on {branch}; the checkout is {place}: compare with `git log --oneline {branch}..{}` before choosing",
            head.unwrap_or("HEAD")
        ));
    } else if base_moved && let Some(head) = head {
        steps.push(format!(
            "branch {branch} moved past the saved HEAD {head}; to keep the saved state on its own branch run `git switch -c {branch}-restored {head}`"
        ));
    }
    (!steps.is_empty()).then(|| steps.join("; "))
}

/// What one retirement run did.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct CheckoutRetirementReport {
    pub examined: usize,
    pub retired_clean: usize,
    /// Checkouts removed past their deadline.
    pub retired_forced: usize,
    pub retired_archived: usize,
    /// Checkouts retired through the abandoned-operation archive.
    pub retired_operation_archived: usize,
    pub archive_bytes: u64,
    /// The run's open-file observation could not be taken completely: the
    /// lap stopped at the checkout that needed it, and the run is retried
    /// soon instead of keeping every later checkout as unknown.
    pub process_use_unavailable: bool,
    pub kept: std::collections::BTreeMap<String, usize>,
    /// Kept checkouts not judged again this run (remembered keep, same key).
    pub keep_memo_skips: usize,
    /// Checkouts the closed lap judged this run.
    pub closed_examined: usize,
    /// Why the closed lap stopped: `deadline`, `lap_complete` (the cursor
    /// wrapped), `process_use_unknown`, `archive_deferred`,
    /// `volume_turn_unavailable`, `volume_turn_error`, `cut_short` or
    /// `inspection_deferred` (all judged again first by the next run); `not_reached_open_paths` when the open
    /// sessions' paths could not be resolved in time and the lap never ran.
    pub closed_stop: &'static str,
    /// The closed lap ran before the strip passes (a large closed backlog).
    pub closed_lap_first: bool,
    /// Open sessions whose paths the run resolved, and how long it took.
    pub open_sessions: usize,
    pub open_paths_ms: u64,
    /// The plan inspections of both laps and how they ended.
    pub inspections: InspectionStats,
    /// Milliseconds the closed lap spent on judgements that ended
    /// `inspection_failed`.
    pub failed_inspection_ms: u64,
    /// Sessions whose checkout is in the trash, recorded as cleaned.
    pub reconciled_trashed: usize,
    pub lap_complete: bool,
    /// The lap over cleaned sessions' leftover folders reached its end.
    pub cleaned_lap_complete: bool,
    /// Of the retired checkouts, leftover folders of sessions already
    /// recorded as cleaned.
    pub retired_cleaned_leftovers: usize,
    pub trash: crate::checkout_trash::TrashDrainReport,
    /// How many times the open sessions' paths were resolved (once per run).
    pub open_path_resolutions: usize,
    /// The strip pass that ran before the judgement lap.
    pub strip: super::strip::CheckoutStripReport,
    /// The idle strip of open sessions that ran after it.
    pub idle_strip: super::strip_idle::IdleStripReport,
    /// What the park step did (see [`super::park`]).
    pub park: super::park::ParkReport,
    /// Session scratch directories retired (moved into the trash) or kept.
    pub scratch: super::scratch::ScratchRetireReport,
}

/// Progress kept across runs for `broker status`.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct CheckoutRetirementProgress {
    pub trash_pending: usize,
    pub kept: usize,
    pub stalled_runs: u32,
    pub reported_trash_entries: Vec<String>,
    #[serde(default)]
    pub unrecognized_trash_entries: Vec<String>,
    /// Refs under `refs/aethyme/retired/` still pinning reflog-only commits.
    #[serde(default)]
    pub retired_pins: usize,
    /// Pending trash entries over a day old nothing but `gc apply` confirms.
    #[serde(default)]
    pub stale_pending_trash_entries: Vec<String>,
    /// Closed checkouts retired through the abandoned-operation archive,
    /// across runs.
    #[serde(default)]
    pub abandoned_operations_archived: usize,
    /// The last run could not take its open-file observation.
    #[serde(default)]
    pub process_use_unavailable: bool,
    /// Trash entries the last deleter run left alone because a process
    /// still used them.
    #[serde(default)]
    pub trash_entries_in_use: usize,
    /// When the oldest trash entry still recorded after the last run was
    /// moved in (epoch ms).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trash_oldest_entry_ms: Option<i64>,
    /// Runs in a row after which more trash entries were recorded than after
    /// the run before.
    #[serde(default)]
    pub trash_growing_runs: u32,
    /// Consecutive archive-destination denials (`archive_environment_denied`)
    /// in this repository; reset by an archive that is written.
    #[serde(default)]
    pub archive_denials_consecutive: u32,
    /// Names of the trash entries the last deleter run passed over because
    /// a process still used them (at most 256). The next run leaves them out
    /// of its backlog decision.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub trash_in_use_entries: Vec<String>,
    /// The last run's inspection that failed or timed out (session and the
    /// failing Git step), retried on the next run.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_inspection_failure: Option<String>,
    /// The last run's strip pass (regenerable directories renamed out of
    /// closed checkouts).
    #[serde(default)]
    pub strip: super::strip::CheckoutStripProgress,
}

/// Whether a plan refusal is an inspection that could not complete (a Git
/// listing that failed or timed out), not a verdict about the checkout.
#[allow(dead_code)] // Phase 5 of the checkout lifecycle redesign deletes this.
fn inspection_failed(error: &BrokerOpError) -> bool {
    match error {
        BrokerOpError::CleanupResolveRefused { reason, .. } => {
            reason.contains("is inspection_failed")
                || reason.contains("did not finish within")
                || (reason.contains("git ")
                    && (reason.contains(" timed out after ")
                        || reason.contains(" was not started: the command's deadline")))
        }
        BrokerOpError::Git(crate::git::GitError::TimedOut { .. }) => true,
        _ => false,
    }
}

/// Run Git in `dir`, bounded by the general Git limit, and return stdout.
pub(super) fn run_git_text(dir: &Path, args: &[&str]) -> Result<String, String> {
    let mut command = crate::git::git_command();
    command.args(args).current_dir(dir);
    match crate::bounded_output::output_limited(
        &mut command,
        crate::git::git_timeout(),
        64 * 1024 * 1024,
    ) {
        Ok(crate::bounded_output::LimitedOutput::Completed(output)) if output.status.success() => {
            Ok(String::from_utf8_lossy(&output.stdout).into_owned())
        }
        Ok(crate::bounded_output::LimitedOutput::Completed(output)) => Err(format!(
            "git {}: {}",
            args.join(" "),
            String::from_utf8_lossy(&output.stderr).trim()
        )),
        Ok(_) => Err(format!("git {}: stopped at its limit", args.join(" "))),
        Err(error) => Err(format!("git {}: {error}", args.join(" "))),
    }
}

/// The key a remembered keep is bound to: the checkout's HEAD and index
/// modification time, read from its files.
fn checkout_keep_key(worktree: &Path) -> Option<String> {
    let Some(git_dir) = crate::git::checked_worktree_git_dir(worktree)
        .ok()
        .flatten()
    else {
        // A folder with no usable Git registration (its `.git` file is gone
        // or names a missing directory): its own modification time, which
        // changes when an entry is added or removed at its top.
        let modified = std::fs::symlink_metadata(worktree)
            .and_then(|metadata| metadata.modified())
            .ok()?
            .duration_since(std::time::UNIX_EPOCH)
            .ok()?
            .as_nanos();
        return Some(format!("unregistered:{modified}"));
    };
    let head = std::fs::read_to_string(git_dir.join("HEAD")).ok()?;
    let index_mtime = std::fs::metadata(git_dir.join("index"))
        .and_then(|metadata| metadata.modified())
        .ok()
        .and_then(|modified| modified.duration_since(std::time::UNIX_EPOCH).ok())
        .map_or(0, |since| since.as_nanos());
    Some(format!("{}:{index_mtime}", head.trim()))
}

impl Broker {
    /// Ask for a retirement run as soon as the worker can take it: a
    /// checkout went into the trash, or a session closed.
    pub(crate) fn request_checkout_retirement_run(&self) {
        request_checkout_retirement_run_in(self.store_ref());
    }

    /// Whether the retirement lane is due at `now_ms`.
    pub(crate) fn checkout_retirement_due(&self, now_ms: i64) -> bool {
        match self.store_ref().meta_get(CHECKOUT_RETIREMENT_DUE_KEY) {
            Ok(Some(value)) => value.parse::<i64>().ok().is_none_or(|due| due <= now_ms),
            Ok(None) => true,
            Err(_) => false,
        }
    }

    pub(super) fn meta_json<T: serde::de::DeserializeOwned + Default>(&self, key: &str) -> T {
        self.store_ref()
            .meta_get(key)
            .ok()
            .flatten()
            .and_then(|value| serde_json::from_str(&value).ok())
            .unwrap_or_default()
    }

    /// Change the JSON value at `key` atomically: read, change, then
    /// compare-and-set, retried when another writer got in between.
    pub(super) fn update_meta_json<T>(
        &self,
        key: &str,
        change: impl FnMut(&mut T),
    ) -> Result<(), String>
    where
        T: serde::de::DeserializeOwned + serde::Serialize + Default,
    {
        update_store_meta_json(self.store_ref(), key, change)
    }

    /// The trash entries this repository recorded.
    pub(crate) fn checkout_trash_rows(&self) -> crate::checkout_trash::TrashRows {
        self.meta_json(CHECKOUT_RETIREMENT_TRASH_ROWS_KEY)
    }

    /// [`Self::record_checkout_trash_row`], answering a failure as its
    /// counter-safe cause (`cas_exhausted` or `store_error`).
    pub(crate) fn record_checkout_trash_row_cause(
        &self,
        trash_dir: &Path,
        entry: &str,
        row: crate::checkout_trash::TrashRow,
    ) -> Result<(), &'static str> {
        record_checkout_trash_row_classified_in(self.store_ref(), trash_dir, entry, row)
            .map_err(|error| error.cause())
    }

    /// Record a trash entry before the rename (pending).
    pub(crate) fn record_checkout_trash_row(
        &self,
        trash_dir: &Path,
        entry: &str,
        row: crate::checkout_trash::TrashRow,
    ) -> Result<(), String> {
        record_checkout_trash_row_in(self.store_ref(), trash_dir, entry, row)
    }

    /// Move a submit verification slot's worktree into the trash of the
    /// directory holding the slots, with one same-volume rename, and drop its
    /// Git registration; the paced host deleter unlinks it later. True when
    /// moved; false leaves it for Git's removal, as before.
    ///
    /// The slot is broker-created, holds a merge candidate's tree and the
    /// gates' output, and no agent work: nothing in it needs proving before
    /// it goes. Its row is `stripped` (regenerable), recorded for the
    /// submitting session, so it is never read as that session's checkout
    /// being in the trash. A lock someone else placed, environments that
    /// cannot be destroyed, or a refused rename leave it where it is.
    pub(crate) fn trash_verification_slot(&self, slot: &Path, session_id: i64) -> bool {
        self.trash_verification_slot_with_temporary_root(
            slot,
            session_id,
            &std::env::temp_dir().join("aethyme-run"),
        )
    }

    /// [`Self::trash_verification_slot`] for slots released while the
    /// broker's store is lent to the gates: the gates pass their store in.
    /// The repository handle is opened only when a slot is trashed.
    pub(crate) fn verification_slot_trasher(
        &self,
        session_id: i64,
    ) -> impl Fn(&crate::BrokerStore, &Path) -> bool + use<> {
        self.verification_slot_trasher_with_temporary_root(
            session_id,
            std::env::temp_dir().join("aethyme-run"),
        )
    }

    /// [`Self::verification_slot_trasher`] with the temporary-directory slot
    /// fallback named explicitly (tests place slots there).
    fn verification_slot_trasher_with_temporary_root(
        &self,
        session_id: i64,
        temporary_root: PathBuf,
    ) -> impl Fn(&crate::BrokerStore, &Path) -> bool + use<> {
        let main_root = self.main_root.clone();
        let common_dir = self
            .main_git_common_dir()
            .map_err(|error| error.to_string());
        move |store: &crate::BrokerStore, slot: &Path| match GitRepo::discover(&main_root) {
            Ok(repo) => trash_verification_slot_in(
                &repo,
                common_dir.clone(),
                store,
                slot,
                session_id,
                &temporary_root,
            ),
            Err(_) => {
                crate::phase_telemetry::add(
                    "verification_slot_trash_fell_back_to_git",
                    std::time::Duration::ZERO,
                );
                false
            }
        }
    }

    /// [`Self::trash_verification_slot`] with the temporary-directory slot
    /// fallback named explicitly (tests place slots there).
    fn trash_verification_slot_with_temporary_root(
        &self,
        slot: &Path,
        session_id: i64,
        temporary_root: &Path,
    ) -> bool {
        trash_verification_slot_in(
            &self.repo,
            self.main_git_common_dir()
                .map_err(|error| error.to_string()),
            self.store_ref(),
            slot,
            session_id,
            temporary_root,
        )
    }

    /// Confirm a checkout just moved into the trash and ask for a run.
    pub(crate) fn note_checkout_trashed(&self, trashed: &crate::checkout_trash::TrashedCheckout) {
        crate::warn_unrecorded(
            "confirm a checkout trash entry",
            self.record_checkout_trash_row(&trashed.trash_dir, &trashed.entry, trashed.row),
        );
        self.mark_session_in_set(
            CHECKOUT_RETIREMENT_TRASHED_SESSIONS_KEY,
            trashed.row.session_id,
            true,
        );
        self.request_checkout_retirement_run();
    }

    /// Whether the broker proved it moved `session_id`'s checkout into the
    /// trash: a confirmed row, or the tombstone left after its deletion.
    /// Whether the checkout of `session_id` went into the trash with its
    /// environments still to be reaped (`environments_pending`).
    fn trashed_environments_pending(&self, session_id: i64) -> bool {
        self.checkout_trash_rows()
            .values()
            .flat_map(|entries| entries.values())
            .any(|row| row.session_id == session_id && row.environments_pending)
    }

    /// The artifact-use gate of the retirement decision: a live producer
    /// (`Contended`) is a hard stop; markers of a producer that is gone do
    /// not stop it; an inventory that cannot be read is a transient keep.
    /// The reclaimer, when acquired, holds the producers' lock until it is
    /// dropped.
    fn retirement_artifact_use_gate(
        &self,
        worktree: &Path,
        deadline: &mut super::retire_deadline::Deadline,
    ) -> Result<Option<crate::file_lock::artifact_use::ArtifactUseReclaimer>, RetireOutcome> {
        use crate::file_lock::artifact_use::{ArtifactUseReclaimBlock, ArtifactUseReclaimTry};
        match crate::file_lock::artifact_use::try_artifact_use_reclaimer(self.main_root(), worktree)
        {
            Ok(ArtifactUseReclaimTry::Acquired(reclaimer)) => Ok(Some(reclaimer)),
            Ok(ArtifactUseReclaimTry::Blocked(ArtifactUseReclaimBlock::Contended)) => {
                crate::phase_telemetry::add(
                    super::retire_deadline::hard_stop_counter("artifact_use_contended"),
                    std::time::Duration::ZERO,
                );
                Err(RetireOutcome::Kept("artifact_use_contended"))
            }
            Ok(ArtifactUseReclaimTry::Blocked(ArtifactUseReclaimBlock::UnknownProducer {
                ..
            })) => {
                crate::phase_telemetry::add(
                    "checkout_retirement_artifact_markers_passed",
                    std::time::Duration::ZERO,
                );
                Ok(None)
            }
            Ok(ArtifactUseReclaimTry::Blocked(ArtifactUseReclaimBlock::ProtocolUnavailable))
                if !cfg!(unix) =>
            {
                Ok(None)
            }
            Ok(ArtifactUseReclaimTry::Blocked(ArtifactUseReclaimBlock::ProtocolUnavailable))
            | Err(_) => match deadline.transient("artifact_use_unknown") {
                Some(keep) => Err(keep),
                None => Ok(None),
            },
        }
    }

    fn checkout_proven_trashed(&self, session_id: i64) -> bool {
        self.checkout_trash_rows()
            .values()
            .flat_map(|entries| entries.values())
            .any(|row| row.session_id == session_id && !row.pending && !row.stripped)
            || self
                .meta_json::<std::collections::BTreeSet<i64>>(
                    CHECKOUT_RETIREMENT_TRASHED_SESSIONS_KEY,
                )
                .contains(&session_id)
    }

    /// Record `session_id` as cleaned after its checkout went into the trash;
    /// a failure leaves the tombstone, so the next run reconciles it.
    fn record_trashed_session_cleaned(&mut self, session_id: i64) -> bool {
        match self.mark_removed_checkout_sessions_cleaned(&[session_id], session_id) {
            Ok(()) => {
                self.mark_session_in_set(
                    CHECKOUT_RETIREMENT_TRASHED_SESSIONS_KEY,
                    session_id,
                    false,
                );
                true
            }
            Err(error) => {
                crate::warn_unrecorded::<(), _>(
                    "record a retired checkout's session as cleaned",
                    Err(error),
                );
                false
            }
        }
    }

    /// Confirm pending trash rows nothing else can confirm (their creator's
    /// start time was unreadable) once they are a day old, when the entry
    /// still has its recorded identity and no open session uses the
    /// session's path: the explicit `gc apply` and `gc sweep` paths (the
    /// latter is also the scheduled GC service's tick). Returns how many
    /// rows this call actually flipped.
    pub(crate) fn confirm_stale_pending_trash_rows(&self) -> usize {
        self.reconcile_stale_pending_trash_rows().confirmed
    }

    /// [`Self::confirm_stale_pending_trash_rows`], also dropping the stale
    /// rows whose entry does not exist in a trash that is present, and
    /// counting why the others stay. Confirmed rows are looked at too: one
    /// whose entry is missing is dropped under the same rule, and one whose
    /// entry exists with another identity is marked
    /// ([`crate::checkout_trash::TrashRow::identity_mismatch`]) so it leaves
    /// the deletable backlog; it is never deleted.
    ///
    /// Dropping a row forgets nothing that exists: the row is written before
    /// the rename, so a pending row with no entry is a rename that never
    /// happened (the mover failed or crashed first; its checkout is still in
    /// the pool and retirement handles it as before) or an entry already
    /// gone, and a confirmed row with no entry is an entry already gone. It
    /// is dropped only when the trash itself is there, private, carrying the
    /// broker's marker and on the device the row recorded, and never created
    /// by the look: an unmounted volume or a cleared temporary directory
    /// keeps its rows. A mover more than a day late that still completes its
    /// rename records its row again when it confirms the move, so that entry
    /// is deleted as usual; only a mover that crashes between the rename and
    /// that record leaves an entry no row names, which the drain reports as
    /// unrecognized and leaves alone.
    ///
    /// First, rows whose trash was mounted again under a new device number
    /// are rebound to it ([`crate::checkout_trash::rebind_rows`]):
    /// confirmed and pending rows alike, only the device changes (a pending
    /// row stays pending), written by the same compare-and-set onto a
    /// stored row unchanged since the look. Nothing is deleted here.
    pub(crate) fn reconcile_stale_pending_trash_rows(&self) -> StaleTrashReconcile {
        use crate::checkout_trash::TrashEntryState;
        let now = crate::clock::epoch_ms();
        let mut outcome = StaleTrashReconcile::default();
        let mut eligible = Vec::new();
        let mut missing = Vec::new();
        let mut marks = Vec::new();
        let all_rows = self.checkout_trash_rows();
        // A remount renumbers a trash's device: rows found again on the new
        // device by name, session and inode are rebound, confirmed and
        // pending alike, each on its own proof.
        let mut rebinds = Vec::new();
        let mut tally = crate::checkout_trash::RebindTally::default();
        for (dir, entries) in &all_rows {
            for (name, device) in crate::checkout_trash::rebind_rows(dir, entries, &mut tally) {
                if let Some(row) = entries.get(&name) {
                    rebinds.push((dir.clone(), name, *row, device));
                }
            }
        }
        outcome.rebind_refused = tally.refused_total();
        outcome.rebind_proven_old_devices_mixed = tally.proven_old_devices_mixed;
        let rebinding = rebinds
            .iter()
            .map(|(dir, name, _, _)| (dir.clone(), name.clone()))
            .collect::<std::collections::BTreeSet<_>>();
        for (dir, entries) in all_rows {
            for (name, row) in entries {
                // Rebound below; looked at as usual by the next pass.
                if rebinding.contains(&(dir.clone(), name.clone())) {
                    continue;
                }
                if !row.pending {
                    if !crate::checkout_trash::is_broker_entry_name(&name) {
                        continue;
                    }
                    match crate::checkout_trash::trash_entry_state(&dir, &name, &row) {
                        TrashEntryState::Matches => {
                            if row.identity_mismatch.is_some() {
                                marks.push((dir.clone(), name, row, None));
                            }
                        }
                        TrashEntryState::Missing => {
                            missing.push((dir.clone(), name, row));
                        }
                        TrashEntryState::Mismatch(cause) => {
                            // Counted from the stored marks by the backlog
                            // summary (`identity_changed`).
                            if row.identity_mismatch != Some(cause) {
                                marks.push((dir.clone(), name, row, Some(cause)));
                            }
                        }
                        TrashEntryState::TrashUnavailable => {}
                    }
                    continue;
                }
                if row.creator_started_ms > 0 {
                    continue;
                }
                if !crate::checkout_trash::stale_unconfirmable(&name, &row, now) {
                    outcome.too_young += 1;
                    continue;
                }
                match crate::checkout_trash::trash_entry_state(&dir, &name, &row) {
                    TrashEntryState::Matches => {}
                    TrashEntryState::Missing => {
                        missing.push((dir.clone(), name, row));
                        continue;
                    }
                    TrashEntryState::Mismatch(_) => {
                        outcome.identity_changed += 1;
                        continue;
                    }
                    TrashEntryState::TrashUnavailable => {
                        outcome.trash_unavailable += 1;
                        continue;
                    }
                }
                let in_use = match self.store_ref().session(row.session_id) {
                    Ok(session) => {
                        session.cleanup_state == crate::SessionCleanupState::Open
                            || self
                                .store_ref()
                                .other_open_session_at_path(row.session_id, &session.worktree_path)
                                .unwrap_or(true)
                    }
                    Err(_) => true,
                };
                if in_use {
                    outcome.session_in_use += 1;
                    continue;
                }
                eligible.push((dir.clone(), name, row));
            }
        }
        if eligible.is_empty() && missing.is_empty() && marks.is_empty() && rebinds.is_empty() {
            return outcome;
        }
        let mut flipped = Vec::new();
        let mut dropped = 0usize;
        let mut confirmed_dropped = 0usize;
        let mut marked = 0usize;
        let mut rebound = 0usize;
        let applied = self.update_meta_json(
            CHECKOUT_RETIREMENT_TRASH_ROWS_KEY,
            |rows: &mut crate::checkout_trash::TrashRows| {
                // A retried compare-and-set starts its count again.
                flipped.clear();
                dropped = 0;
                confirmed_dropped = 0;
                marked = 0;
                rebound = 0;
                // Only onto a stored row unchanged since the proof, with
                // the device that proof was taken against.
                for (dir, name, row, device) in &rebinds {
                    if let Some(entries) = rows.get_mut(dir)
                        && crate::checkout_trash::apply_rebind(entries, name, row, *device)
                    {
                        rebound += 1;
                    }
                }
                for (dir, name, row) in &eligible {
                    if let Some(stored) =
                        rows.get_mut(dir).and_then(|entries| entries.get_mut(name))
                        && stored.pending
                        && (stored.device, stored.inode) == (row.device, row.inode)
                    {
                        stored.pending = false;
                        flipped.push(*row);
                    }
                }
                for (dir, name, row) in &missing {
                    if let Some(entries) = rows.get_mut(dir)
                        && entries.get(name).is_some_and(|stored| stored == row)
                    {
                        entries.remove(name);
                        if row.pending {
                            dropped += 1;
                        } else {
                            confirmed_dropped += 1;
                        }
                    }
                }
                for (dir, name, row, cause) in &marks {
                    if let Some(stored) =
                        rows.get_mut(dir).and_then(|entries| entries.get_mut(name))
                        && !stored.pending
                        && (stored.device, stored.inode) == (row.device, row.inode)
                    {
                        stored.identity_mismatch = *cause;
                        marked += 1;
                    }
                }
                rows.retain(|_, entries| !entries.is_empty());
            },
        );
        match applied {
            Ok(()) => {
                for row in flipped.iter().filter(|row| !row.stripped) {
                    self.mark_session_in_set(
                        CHECKOUT_RETIREMENT_TRASHED_SESSIONS_KEY,
                        row.session_id,
                        true,
                    );
                }
                outcome.confirmed = flipped.len();
                outcome.dropped_missing = dropped;
                outcome.confirmed_dropped_missing = confirmed_dropped;
                outcome.rebound = rebound;
                for _ in 0..rebound {
                    crate::phase_telemetry::add(
                        "checkout_trash_rebound",
                        std::time::Duration::ZERO,
                    );
                }
                for _ in 0..dropped {
                    crate::phase_telemetry::add(
                        "checkout_trash_stale_missing_rows_dropped",
                        std::time::Duration::ZERO,
                    );
                }
                for _ in 0..confirmed_dropped {
                    crate::phase_telemetry::add(
                        "checkout_trash_confirmed_missing_rows_dropped",
                        std::time::Duration::ZERO,
                    );
                }
                for _ in 0..marked {
                    crate::phase_telemetry::add(
                        "checkout_trash_identity_marks_changed",
                        std::time::Duration::ZERO,
                    );
                }
            }
            Err(error) => {
                crate::warn_unrecorded::<(), _>("confirm stale trash entries", Err(error));
            }
        }
        outcome
    }

    /// The recorded checkout trash in counts: what the paced deleter can
    /// delete now, and what still waits for a confirmation. Metadata reads
    /// only; the reconcile counts are left to the caller.
    pub(crate) fn checkout_trash_backlog_summary(&self) -> crate::CheckoutTrashBacklog {
        let rows = self.checkout_trash_rows();
        let now = crate::clock::epoch_ms();
        let in_use = self
            .checkout_retirement_progress()
            .trash_in_use_entries
            .into_iter()
            .collect::<std::collections::BTreeSet<_>>();
        let deletable = crate::checkout_trash::TrashBacklog::deletable(&rows, &in_use);
        let mut summary = crate::CheckoutTrashBacklog {
            deletable: deletable.entries,
            oldest_deletable_created_ms: deletable.oldest_created_ms,
            ..crate::CheckoutTrashBacklog::default()
        };
        for (name, row) in rows.values().flat_map(|entries| entries.iter()) {
            summary.recorded += 1;
            // A pending row held with a changed identity counts as identity
            // changed, as `broker status` and the drain report count it.
            if row.pending && row.identity_mismatch.is_none() {
                summary.pending += 1;
                if crate::checkout_trash::stale_unconfirmable(name, row, now) {
                    summary.stale_pending += 1;
                }
                continue;
            }
            if !crate::checkout_trash::is_broker_entry_name(name) {
                continue;
            }
            // Entries out of the deletable backlog, each counted once:
            // identity changed, then failing, then in use (the last two
            // only for confirmed entries).
            if let Some(cause) = row.identity_mismatch {
                summary.identity_changed += 1;
                match cause {
                    crate::checkout_trash::IdentityMismatch::DeviceChanged => {
                        summary.identity_changed_device += 1;
                    }
                    crate::checkout_trash::IdentityMismatch::InodeChanged => {
                        summary.identity_changed_inode += 1;
                    }
                    crate::checkout_trash::IdentityMismatch::NotADirectory => {
                        summary.identity_changed_not_a_directory += 1;
                    }
                }
            } else if row.failures >= crate::checkout_trash::TRASH_FAILURE_REPORT_AFTER {
                summary.failing += 1;
            } else if in_use.contains(name) {
                summary.in_use += 1;
            }
        }
        summary
    }

    /// Trash entries marked as present with another identity than
    /// recorded (confirmed ones, and pending ones held with the recorded
    /// inode on another device): trash directory, entry name and why,
    /// oldest first. Metadata reads only.
    pub(crate) fn checkout_trash_identity_changed(
        &self,
    ) -> Vec<(PathBuf, String, crate::checkout_trash::IdentityMismatch)> {
        let mut found = self
            .checkout_trash_rows()
            .into_iter()
            .flat_map(|(dir, entries)| {
                entries.into_iter().filter_map(move |(name, row)| {
                    row.identity_mismatch
                        .map(|cause| (dir.clone(), name, cause))
                })
            })
            .collect::<Vec<_>>();
        found.sort_by(|a, b| a.1.cmp(&b.1));
        found
    }

    /// Whether a trash row names `session_id`'s checkout itself (a stripped
    /// regenerable directory is not the checkout).
    fn checkout_in_trash(&self, session_id: i64) -> bool {
        self.checkout_trash_rows()
            .values()
            .flat_map(|entries| entries.values())
            .any(|row| row.session_id == session_id && !row.stripped)
    }

    /// Progress of the last retirement runs.
    pub(crate) fn checkout_retirement_progress(&self) -> CheckoutRetirementProgress {
        self.meta_json(CHECKOUT_RETIREMENT_PROGRESS_KEY)
    }

    /// Sessions whose recovery archive would exceed the cap.
    pub(crate) fn checkout_retirement_too_large(&self) -> std::collections::BTreeSet<i64> {
        self.meta_json(CHECKOUT_RETIREMENT_TOO_LARGE_KEY)
    }

    /// Sessions kept for an operation in progress in their checkout.
    pub(crate) fn checkout_retirement_in_progress(&self) -> std::collections::BTreeSet<i64> {
        self.meta_json(CHECKOUT_RETIREMENT_IN_PROGRESS_KEY)
    }

    pub(super) fn mark_session_in_set(&self, key: &str, session_id: i64, member: bool) {
        let current: std::collections::BTreeSet<i64> = self.meta_json(key);
        if current.contains(&session_id) == member {
            return;
        }
        crate::warn_unrecorded(
            "remember a retirement keep by session",
            self.update_meta_json(key, |sessions: &mut std::collections::BTreeSet<i64>| {
                if member {
                    sessions.insert(session_id);
                } else {
                    sessions.remove(&session_id);
                }
                while sessions.len() > RETIRE_KEEPS_MAX {
                    sessions.pop_first();
                }
            }),
        );
    }

    /// The remembered keeps.
    pub(crate) fn checkout_retirement_keeps(&self) -> std::collections::BTreeMap<i64, RetireKeep> {
        let mut keeps: std::collections::BTreeMap<i64, RetireKeep> =
            self.meta_json(CHECKOUT_RETIREMENT_KEEPS_KEY);
        // Judged afresh, not replayed: a keep of an older decision neither
        // holds a checkout, nor shows in `gc plan`, nor makes the lane its
        // owner ([`Self::checkout_retirement_owns`]).
        keeps.retain(|_, keep| keep_is_current(keep));
        keeps
    }

    /// Remove the keeps [`keep_is_current`] refuses from the stored record
    /// and count each (`checkout_retirement_keep_discarded_obsolete`). The
    /// read already ignores them; this ends the record. Once per lap.
    fn discard_stale_keeps(&self) {
        let stored: std::collections::BTreeMap<i64, RetireKeep> =
            self.meta_json(CHECKOUT_RETIREMENT_KEEPS_KEY);
        let stale = stored
            .values()
            .filter(|keep| !keep_is_current(keep))
            .count();
        if stale == 0 {
            return;
        }
        crate::warn_unrecorded(
            "discard obsolete checkout retirement keeps",
            self.update_meta_json(
                CHECKOUT_RETIREMENT_KEEPS_KEY,
                |keeps: &mut std::collections::BTreeMap<i64, RetireKeep>| {
                    keeps.retain(|_, keep| keep_is_current(keep));
                },
            ),
        );
        for _ in 0..stale {
            crate::phase_telemetry::add(
                "checkout_retirement_keep_discarded_obsolete",
                std::time::Duration::ZERO,
            );
        }
    }

    /// This process is sandboxed and so stands down from work that needs the
    /// repository's Git directory: counted and noted for `broker status`.
    pub(super) fn note_sandboxed_stand_down(&self) {
        crate::phase_telemetry::add(
            "checkout_retirement_sandboxed_skip",
            std::time::Duration::ZERO,
        );
        crate::warn_unrecorded(
            "record the sandboxed retirement stand-down",
            self.store_ref().meta_set(
                CHECKOUT_RETIREMENT_SANDBOXED_KEY,
                &crate::clock::epoch_ms().to_string(),
            ),
        );
    }

    /// When a lap that was not sandboxed last ran, to ten minutes.
    pub(crate) fn checkout_retirement_unsandboxed_lap_ms(&self) -> Option<i64> {
        self.store_ref()
            .meta_get(CHECKOUT_RETIREMENT_UNSANDBOXED_LAP_KEY)
            .ok()
            .flatten()
            .and_then(|value| value.parse().ok())
            .filter(|at_ms: &i64| *at_ms > 0)
    }

    /// When a pass last stood down as sandboxed and no unsandboxed pass has
    /// run since.
    pub(crate) fn checkout_retirement_sandboxed_at_ms(&self) -> Option<i64> {
        self.store_ref()
            .meta_get(CHECKOUT_RETIREMENT_SANDBOXED_KEY)
            .ok()
            .flatten()
            .and_then(|value| value.parse().ok())
            .filter(|at_ms: &i64| *at_ms > 0)
    }

    /// The remembered keeps as `broker gc plan --json` shows them.
    pub(crate) fn checkout_retirement_keep_report(
        &self,
    ) -> Vec<crate::retention::GcRetirementKeep> {
        self.checkout_retirement_keeps()
            .into_iter()
            .map(|(session_id, keep)| crate::retention::GcRetirementKeep {
                session_id,
                reason: keep.reason,
                detail: keep.detail,
                kept_at_ms: keep.at_ms,
                attempts: keep.attempts,
            })
            .collect()
    }

    /// Whether the checkout retirement lane owns `session_id`: it kept it on
    /// purpose (running out of time is not) or moved its checkout into the trash. The old removal lanes
    /// skip such sessions, so old and new never act on one checkout.
    pub(crate) fn checkout_retirement_owns(&self, session_id: i64) -> bool {
        self.checkout_retirement_keeps()
            .get(&session_id)
            .is_some_and(|keep| keep.reason != "out_of_time")
            || self.checkout_in_trash(session_id)
    }

    /// Whether a remembered keep still holds for `session` (same HEAD and
    /// index, backoff not elapsed).
    fn remembered_keep_holds(&self, session: &Session, now_ms: i64) -> bool {
        let Some(keep) = self.checkout_retirement_keeps().remove(&session.id) else {
            return false;
        };
        let backoff = RETIRE_KEEP_BACKOFF_MS[usize::try_from(keep.attempts.saturating_sub(1))
            .unwrap_or(2)
            .min(2)];
        let holds = checkout_keep_key(Path::new(&session.worktree_path)).as_deref()
            == Some(keep.key.as_str())
            && now_ms.saturating_sub(keep.at_ms) < backoff;
        if holds && !self.remembered_keep_condition_holds(session.id, &keep.reason) {
            // Its lease was released or its operation reconciled: judged
            // again now, not after the back-off.
            crate::phase_telemetry::add(
                "checkout_retirement_keep_condition_cleared",
                std::time::Duration::ZERO,
            );
            self.forget_keep(session.id);
            return false;
        }
        holds
    }

    /// Whether the condition a remembered `lease_held` or
    /// `operation_unresolved` keep stands for still holds (one database
    /// read); other reasons are left to the key and the back-off.
    fn remembered_keep_condition_holds(&self, session_id: i64, reason: &str) -> bool {
        match reason {
            "lease_held" => !matches!(
                self.store_ref().unreleased_unexpired_leases_for_sessions_at(
                    &[session_id],
                    crate::clock::epoch_ms(),
                ),
                Ok(leases) if leases.is_empty()
            ),
            "operation_unresolved" => self
                .session_operations_unresolved_ignoring_dead_receipts(session_id)
                .unwrap_or(true),
            // A dropped stash lifts the keep at once; the key (HEAD and
            // index) does not see it. An unreadable answer keeps it.
            "changed_stash" => self
                .store_ref()
                .session(session_id)
                .map_or(true, |session| {
                    crate::auto_cleanup::stash_made_on_branch(self.main_root(), &session.branch)
                        .map_or(true, |stash| stash.is_some())
                }),
            _ => true,
        }
    }

    fn remember_keep(&self, session: &Session, reason: &'static str, detail: Option<String>) {
        let key = checkout_keep_key(Path::new(&session.worktree_path));
        let detail = detail.as_deref().map(bounded_detail);
        crate::warn_unrecorded(
            "remember a checkout retirement keep",
            self.update_meta_json(
                CHECKOUT_RETIREMENT_KEEPS_KEY,
                |keeps: &mut std::collections::BTreeMap<i64, RetireKeep>| match key.as_ref() {
                    Some(key) => {
                        let previous = keeps.get(&session.id).filter(|keep| {
                            keep_is_current(keep)
                                && &keep.key == key
                                && (keep.reason == reason
                                    || (archive_attempt_keep(&keep.reason)
                                        && archive_attempt_keep(reason)))
                        });
                        let attempts = previous.map_or(1, |keep| keep.attempts.saturating_add(1));
                        let out_of_time = reason == "out_of_time"
                            || previous.is_some_and(|keep| keep.out_of_time);
                        keeps.insert(
                            session.id,
                            RetireKeep {
                                key: key.clone(),
                                reason: reason.to_string(),
                                at_ms: crate::clock::epoch_ms(),
                                attempts,
                                out_of_time,
                                detail: detail.clone(),
                                version: KEEP_DECISION_VERSION,
                            },
                        );
                        while keeps.len() > RETIRE_KEEPS_MAX {
                            let Some((&oldest, _)) =
                                keeps.iter().min_by_key(|(_, keep)| keep.at_ms)
                            else {
                                break;
                            };
                            keeps.remove(&oldest);
                        }
                    }
                    None => {
                        keeps.remove(&session.id);
                    }
                },
            ),
        );
    }

    /// Whether a remembered attempt ran out of time on `session`'s checkout
    /// as it is now (same HEAD and index).
    #[allow(dead_code)] // Phase 5 of the checkout lifecycle redesign deletes this.
    fn ran_out_of_time(&self, session: &Session) -> bool {
        self.checkout_retirement_keeps()
            .get(&session.id)
            .is_some_and(|keep| {
                keep.out_of_time
                    && checkout_keep_key(Path::new(&session.worktree_path)).as_deref()
                        == Some(keep.key.as_str())
            })
    }

    /// Whether a lane process of this repository ran a slice recently.
    #[allow(dead_code)] // Phase 5 of the checkout lifecycle redesign deletes this.
    fn retirement_lane_ran_recently(&self) -> bool {
        let last_at_ms = self.checkout_retirement_lane_record().last_at_ms;
        crate::clock::epoch_ms().saturating_sub(last_at_ms) < RETIRE_LANE_RECENT_MS
    }

    pub(super) fn forget_keep(&self, session_id: i64) {
        if self.checkout_retirement_keeps().contains_key(&session_id) {
            crate::warn_unrecorded(
                "forget a checkout retirement keep",
                self.update_meta_json(
                    CHECKOUT_RETIREMENT_KEEPS_KEY,
                    |keeps: &mut std::collections::BTreeMap<i64, RetireKeep>| {
                        keeps.remove(&session_id);
                    },
                ),
            );
        }
    }

    /// What must hold immediately before a checkout is moved into the trash,
    /// checked under the caller's claims: no merge, rebase, cherry-pick,
    /// revert or bisect in progress and no unmerged index entry (that state
    /// lives in the registration the move removes), unless the retirement
    /// lane just archived exactly that state; no process in the checkout,
    /// by the retirement run's observation when one runs on this thread
    /// (a process arriving after it keeps a now-trashed directory, which the
    /// deleter never deletes while it is in use), otherwise by a fresh one;
    /// and commits only the checkout's reflog reaches are pinned under
    /// `refs/aethyme/retired/<session>/`.
    pub(super) fn prepare_checkout_for_trash(
        &self,
        session: &Session,
        worktree: &Path,
    ) -> Result<(), BrokerOpError> {
        let refuse = |reason: String| BrokerOpError::DirtyWorktree {
            id: session.id,
            reason,
        };
        let operation_archived =
            OPERATION_STATE_ARCHIVED.with(std::cell::Cell::get) == Some(session.id);
        let snapshot_covers = SNAPSHOT_COVERS
            .with(std::cell::Cell::get)
            .filter(|(id, _)| *id == session.id);
        // Inside the retirement lane the checkout was judged before this
        // claim: a `start --reuse` or a new session may have reopened or
        // recreated the path since. Ask again here, under the claim (the
        // holder too where the lane asked it: leftovers of cleaned sessions
        // and abandoned operations).
        if in_retirement_lane() {
            let check_holder = (operation_archived
                || session.cleanup_state == crate::SessionCleanupState::Cleaned)
                && !snapshot_covers.is_some_and(|(_, holder_overridden)| holder_overridden);
            let identity_proven =
                IDENTITY_PROVEN_BY_CALLER.with(std::cell::Cell::get) == Some(session.id);
            if let Some(code) =
                self.reused_path_keep_proven(session, worktree, check_holder, identity_proven)
            {
                crate::phase_telemetry::add(
                    "checkout_retirement_reused_path_kept",
                    std::time::Duration::ZERO,
                );
                return Err(refuse(format!(
                    "the checkout's path may have been reused since it was judged ({code})"
                )));
            }
        }
        match GitRepo::discover(worktree).and_then(|checkout| checkout.operation_in_progress()) {
            Ok(None) => {}
            Ok(Some(_)) if operation_archived || snapshot_covers.is_some() => {}
            Ok(Some(_)) => {
                self.mark_session_in_set(CHECKOUT_RETIREMENT_IN_PROGRESS_KEY, session.id, true);
                return Err(refuse(
                    "a merge, rebase, cherry-pick, revert or bisect is in progress or the index holds unmerged entries".into(),
                ));
            }
            Err(error) => return Err(refuse(format!("cannot read the operation state: {error}"))),
        }
        // `finish` removing its own proven checkout: the finishing caller's
        // shell is usually still in it, and `git worktree remove` deleted
        // the files from under any such process. The move keeps them whole
        // in the trash, and the deleter removes an entry only once no
        // process uses it, so no open-file observation (1 to 14 s) is taken
        // here and a holder does not refuse the move.
        if in_finish_retirement(session.id) {
            crate::phase_telemetry::add(
                "finish_retire_holder_check_deferred_to_deleter",
                std::time::Duration::ZERO,
            );
            return self
                .pin_reflog_only_commits(session.id, worktree)
                .map_err(|reason| refuse(format!("reflog commits could not be pinned: {reason}")));
        }
        if let Some(snapshot) = RUN_PROCESS_USE.with(|cell| cell.borrow().clone()) {
            if let Some(reason) =
                crate::reclaim::open_file_snapshot_blocker_for_worktree(&snapshot, worktree)
            {
                return Err(refuse(format!("a process uses the checkout: {reason}")));
            }
            crate::phase_telemetry::add(
                "checkout_trash_run_process_use_reused",
                std::time::Duration::ZERO,
            );
            return self
                .pin_reflog_only_commits(session.id, worktree)
                .map_err(|reason| refuse(format!("reflog commits could not be pinned: {reason}")));
        }
        // A lane judgement past its slice: refused only after the longer
        // limit, not to waste the archive just written.
        if in_retirement_lane() {
            let snapshot = crate::session_holder::retirement_run_process_use_snapshot_with_limit(
                RETIRE_PROCESS_USE_RETRY_LIMIT,
                RETIRE_PROCESS_USE_RETRY_LIMIT,
            );
            if let Some(reason) =
                crate::reclaim::open_file_snapshot_blocker_for_worktree(&snapshot, worktree)
            {
                return Err(refuse(format!("a process uses the checkout: {reason}")));
            }
            return self
                .pin_reflog_only_commits(session.id, worktree)
                .map_err(|reason| refuse(format!("reflog commits could not be pinned: {reason}")));
        }
        let mut fresh = crate::session_holder::RecordedHolderProcessTable::default();
        match fresh.process_use_snapshot_for_retirement(
            Path::new("/"),
            Some(Instant::now() + RETIRE_PROCESS_USE_BUDGET),
        ) {
            Some(snapshot) => {
                if let Some(reason) =
                    crate::reclaim::open_file_snapshot_blocker_for_worktree(snapshot, worktree)
                {
                    return Err(refuse(format!("a process uses the checkout: {reason}")));
                }
            }
            None => return Err(refuse("process use of the checkout is unknown".into())),
        }
        self.pin_reflog_only_commits(session.id, worktree)
            .map_err(|reason| refuse(format!("reflog commits could not be pinned: {reason}")))
    }

    /// Pin, as `refs/aethyme/retired/<session_id>/<commit>`, every commit
    /// only `worktree` itself refers to, so dropping its registration (its
    /// HEAD reflog, its per-worktree refs, its bisect state) loses none: its
    /// current `HEAD` and `ORIG_HEAD`, the commits its HEAD reflog names
    /// (old and new ids; a missing reflog is recorded), the commits its
    /// per-worktree refs (`refs/bisect/*`, `refs/worktree/*`,
    /// `refs/rewritten/*`) point at, and those `BISECT_LOG`/`BISECT_START`
    /// name, each unless already reachable from the default branch, a
    /// remote-tracking ref, an existing pin, or (on the archive path) a
    /// commit the verified archive's bundle carries. Reachability is decided in one
    /// `rev-list` for at most [`RETIRE_PIN_CANDIDATES_MAX`] candidates; more
    /// refuses (the caller keeps the checkout). Pins expire by the rule of
    /// [`Self::prune_retired_pins`].
    fn pin_reflog_only_commits(&self, session_id: i64, worktree: &Path) -> Result<(), String> {
        // The snapshot's envelope pins the same commits, and a pin failure
        // (too many candidates, an unreadable reflog) must not block.
        if SNAPSHOT_COVERS
            .with(std::cell::Cell::get)
            .is_some_and(|(id, _)| id == session_id)
        {
            crate::phase_telemetry::add(
                "checkout_trash_pins_left_to_snapshot",
                std::time::Duration::ZERO,
            );
            return Ok(());
        }
        let _span = crate::phase_telemetry::span("checkout_trash_worktree_commit_pins");
        let git_dir = crate::git::checked_worktree_git_dir(worktree)
            .map_err(|error| format!("cannot find the checkout's Git directory: {error}"))?
            .ok_or("the checkout has no linked Git directory")?;
        let mut candidates = std::collections::BTreeSet::new();
        match std::fs::read_to_string(git_dir.join("logs/HEAD")) {
            Ok(reflog) => {
                for line in reflog.lines() {
                    candidates.extend(line.split_whitespace().take(2).map(str::to_string));
                }
            }
            Err(error) => {
                // No reflog (logAllRefUpdates off, expired, removed): HEAD
                // and ORIG_HEAD below still count; say so instead of
                // silently finding nothing.
                crate::phase_telemetry::add(
                    "checkout_trash_worktree_reflog_missing",
                    std::time::Duration::ZERO,
                );
                crate::phase_telemetry::attach(
                    "checkout_trash_worktree_reflog",
                    serde_json::json!({
                        "missing_session_id": session_id,
                        "error": error.kind().to_string(),
                    }),
                );
            }
        }
        // The worktree's current HEAD and ORIG_HEAD, whatever its reflog
        // says: a detached HEAD's commit is otherwise named nowhere else.
        for name in ["HEAD", "ORIG_HEAD"] {
            if let Ok(commit) = run_git_text(
                worktree,
                &[
                    "rev-parse",
                    "--verify",
                    "--quiet",
                    &format!("{name}^{{commit}}"),
                ],
            ) {
                candidates.insert(commit.trim().to_string());
            }
        }
        let per_worktree_refs = run_git_text(
            worktree,
            &[
                "for-each-ref",
                "--format=%(objectname)",
                "refs/bisect/",
                "refs/worktree/",
                "refs/rewritten/",
            ],
        )?;
        candidates.extend(
            per_worktree_refs
                .lines()
                .map(|line| line.trim().to_string()),
        );
        for name in ["BISECT_LOG", "BISECT_START"] {
            if let Ok(text) = std::fs::read_to_string(git_dir.join(name)) {
                candidates.extend(text.split_whitespace().map(str::to_string));
            }
        }
        let candidates = candidates
            .into_iter()
            .filter(|id| {
                matches!(id.len(), 40 | 64)
                    && id.bytes().all(|byte| byte.is_ascii_hexdigit())
                    && id.bytes().any(|byte| byte != b'0')
            })
            .collect::<Vec<_>>();
        if candidates.is_empty() {
            return Ok(());
        }
        if candidates.len() > RETIRE_PIN_CANDIDATES_MAX {
            return Err(format!(
                "the checkout's reflog, per-worktree refs and bisect state name {} commits, more than the {RETIRE_PIN_CANDIDATES_MAX} checked per checkout; it is kept",
                candidates.len()
            ));
        }
        crate::phase_telemetry::add(
            "checkout_trash_worktree_commit_candidates",
            std::time::Duration::ZERO,
        );
        let scratch = tempfile::NamedTempFile::new()
            .map_err(|error| format!("cannot create a scratch file: {error}"))?;
        std::fs::write(scratch.path(), format!("{}\n", candidates.join("\n")))
            .map_err(|error| format!("cannot write a scratch file: {error}"))?;
        // Only commits that still exist: an old reflog id may be gone.
        let typed = String::from_utf8_lossy(&super::retire_operation::git_bytes_with_input(
            self.main_root(),
            &["cat-file", "--batch-check=%(objectname) %(objecttype)"],
            scratch.path(),
        )?)
        .into_owned();
        let commits = typed
            .lines()
            .filter_map(|line| line.strip_suffix(" commit"))
            .map(str::to_string)
            .collect::<std::collections::BTreeSet<_>>();
        if commits.is_empty() {
            return Ok(());
        }
        // What already keeps a commit: the default branch, remote-tracking
        // refs and existing pins (the rule pins expire by).
        let mut kept_by = vec![
            "refs/remotes/".to_string(),
            "refs/aethyme/retired/".to_string(),
        ];
        if let Some((upstream_ref, _)) = self.repo_handle().upstream_default()
            && let Some((_, branch)) = upstream_ref
                .trim_start_matches("refs/remotes/")
                .split_once('/')
        {
            kept_by.push(format!("refs/heads/{branch}"));
        }
        let mut args = vec!["for-each-ref", "--format=%(objectname)"];
        args.extend(kept_by.iter().map(String::as_str));
        let excluded = run_git_text(self.main_root(), &args)?;
        let mut input = commits
            .iter()
            .map(|commit| format!("{commit}\n"))
            .collect::<String>();
        // A verified archive's bundle also keeps what it carries.
        let archived = ARCHIVED_COMMITS.with(|cell| cell.borrow().clone());
        for id in excluded
            .lines()
            .map(str::trim)
            .chain(archived.iter().map(String::as_str))
            .filter(|id| {
                matches!(id.len(), 40 | 64) && id.bytes().all(|byte| byte.is_ascii_hexdigit())
            })
        {
            input.push_str(&format!("^{id}\n"));
        }
        std::fs::write(scratch.path(), input)
            .map_err(|error| format!("cannot write a scratch file: {error}"))?;
        let unreachable = String::from_utf8_lossy(&super::retire_operation::git_bytes_with_input(
            self.main_root(),
            &["rev-list", "--stdin"],
            scratch.path(),
        )?)
        .lines()
        .map(str::to_string)
        .filter(|commit| commits.contains(commit))
        .collect::<Vec<_>>();
        if unreachable.is_empty() {
            return Ok(());
        }
        let updates = unreachable
            .iter()
            .map(|commit| format!("update refs/aethyme/retired/{session_id}/{commit} {commit}\n"))
            .collect::<String>();
        std::fs::write(scratch.path(), updates)
            .map_err(|error| format!("cannot write a scratch file: {error}"))?;
        super::retire_operation::git_bytes_with_input(
            self.main_root(),
            &["update-ref", "--stdin"],
            scratch.path(),
        )?;
        for _ in &unreachable {
            crate::phase_telemetry::add(
                "checkout_trash_reflog_commits_pinned",
                std::time::Duration::ZERO,
            );
        }
        Ok(())
    }

    /// Expire `refs/aethyme/retired/<session>/<commit>` pins: a pin goes once
    /// its commit is contained in a delivery target (the default branch or
    /// its remote-tracking ref) or another remote-tracking ref, which a
    /// session branch or scratch ref deleted later cannot undo; or once its
    /// session has been cleaned for 30 days. Never otherwise. At most `RETIRED_PIN_CHECKS_PER_RUN` pins
    /// are checked per run, from a cursor. Returns the pins left.
    #[cfg(test)]
    pub(crate) fn prune_retired_pins(&self) -> Result<usize, String> {
        self.prune_retired_pins_until(None)
    }

    /// [`Self::prune_retired_pins`], stopping at `deadline` (the cursor
    /// keeps the place). Cheapest evidence first: the session's age (a
    /// database read), then ancestry of the default branch's tip (one
    /// `merge-base`), and only then the scan of every remote-tracking ref,
    /// which on the busiest repository (4,466 remote refs) made this step
    /// 140 to 457 s of each retirement run.
    pub(crate) fn prune_retired_pins_until(
        &self,
        deadline: Option<Instant>,
    ) -> Result<usize, String> {
        let root = self.main_root().to_path_buf();
        let listing = run_git_text(
            &root,
            &[
                "for-each-ref",
                "--format=%(refname) %(objectname)",
                "refs/aethyme/retired/",
            ],
        )?;
        let pins = listing
            .lines()
            .filter_map(|line| line.split_once(' '))
            .map(|(refname, commit)| (refname.to_string(), commit.to_string()))
            .collect::<Vec<_>>();
        if pins.is_empty() {
            return Ok(0);
        }
        let mut targets = vec!["refs/remotes/".to_string()];
        let upstream = self.repo_handle().upstream_default();
        if let Some((upstream_ref, _)) = upstream.as_ref()
            && let Some((_, branch)) = upstream_ref
                .trim_start_matches("refs/remotes/")
                .split_once('/')
        {
            targets.push(format!("refs/heads/{branch}"));
        }
        // Thirty days, the same rule as the ref-backlog lane's `aethyme_refs`
        // (not `recovery_archive_days`, which keeps archives for 90).
        let days = super::aethyme_refs::EXPIRY_DAYS;
        let now = crate::clock::epoch_ms();
        let cursor = self
            .store_ref()
            .meta_get(CHECKOUT_RETIREMENT_PIN_CURSOR_KEY)
            .ok()
            .flatten()
            .unwrap_or_default();
        let start = pins
            .iter()
            .position(|(refname, _)| refname.as_str() > cursor.as_str())
            .unwrap_or(0);
        let mut removed = 0;
        let mut last = cursor.clone();
        for (refname, commit) in pins
            .iter()
            .cycle()
            .skip(start)
            .take(RETIRED_PIN_CHECKS_PER_RUN.min(pins.len()))
        {
            if deadline.is_some_and(|deadline| Instant::now() >= deadline) {
                crate::phase_telemetry::add(
                    "checkout_retirement_pins_stopped_deadline",
                    std::time::Duration::ZERO,
                );
                break;
            }
            last.clone_from(refname);
            let session_cleaned_long_ago = days > 0
                && refname
                    .strip_prefix("refs/aethyme/retired/")
                    .and_then(|rest| rest.split('/').next())
                    .and_then(|id| id.parse::<i64>().ok())
                    .and_then(|id| self.store_ref().session(id).ok())
                    .is_some_and(|session| {
                        session.cleanup_state == crate::SessionCleanupState::Cleaned
                            && session.cleanup_completed_at.is_some_and(|cleaned| {
                                now.saturating_sub(cleaned) > i64::from(days) * 86_400_000
                            })
                    });
            let contained = session_cleaned_long_ago
                || upstream.as_ref().is_some_and(|(_, upstream_tip)| {
                    matches!(
                        self.repo_handle()
                            .is_ancestor_checked(commit.as_str(), upstream_tip.as_str()),
                        Ok(true)
                    )
                })
                || {
                    crate::phase_telemetry::add(
                        "checkout_retirement_pins_remote_scan",
                        std::time::Duration::ZERO,
                    );
                    let mut args = vec![
                        "for-each-ref",
                        "--count=1",
                        "--contains",
                        commit.as_str(),
                        "--format=%(refname)",
                    ];
                    args.extend(targets.iter().map(String::as_str));
                    !run_git_text(&root, &args)?.trim().is_empty()
                };
            if contained || session_cleaned_long_ago {
                run_git_text(&root, &["update-ref", "-d", refname, commit])?;
                removed += 1;
                crate::phase_telemetry::add(
                    "checkout_retirement_pins_expired",
                    std::time::Duration::ZERO,
                );
            }
        }
        crate::warn_unrecorded(
            "advance the retired-pin cursor",
            self.store_ref()
                .meta_set(CHECKOUT_RETIREMENT_PIN_CURSOR_KEY, &last),
        );
        Ok(pins.len() - removed)
    }

    /// Take the evidence one retirement run shares: the open sessions'
    /// checkout paths, resolved once. `None` when they could not be resolved
    /// before `deadline`.
    pub(crate) fn begin_checkout_retirement_run(
        &self,
        deadline: Instant,
    ) -> Result<Option<RetireRun>, BrokerOpError> {
        let open = self
            .store_ref()
            .live_sessions()?
            .into_iter()
            .filter(|session| session.cleanup_state == crate::SessionCleanupState::Open)
            .collect::<Vec<_>>();
        let _span = crate::phase_telemetry::span("checkout_retirement_open_paths");
        let Some(paths) = resolve_live_paths_for_lane(&open, Some(deadline)) else {
            return Ok(None);
        };
        Ok(Some(RetireRun {
            open_paths: open.iter().map(|session| session.id).zip(paths).collect(),
            process_use: None,
            process_use_taken_at: None,
            plan_context: None,
            deadline,
            archive_deadline: deadline,
            inline: false,
            abandoned_operation_after_ms: crate::auto_cleanup::abandoned_operation_after_ms(
                self.main_root(),
            ),
            keep_detail: None,
            saved_in: None,
            last_inspection_failure: None,
            archive_environment_denied: false,
            inspections: InspectionStats::default(),
            volume_turn: None,
            lane_end: None,
            long_slot: false,
            short_cuts: std::collections::BTreeSet::new(),
            extended: false,
            long: false,
            granted: std::time::Duration::ZERO,
            forced: 0,
        }))
    }

    /// Retire the checkout of the closed session `session_id`, judged with
    /// the evidence of `run`. See the module documentation for the rules.
    pub(crate) fn retire_closed_checkout(
        &mut self,
        session_id: i64,
        run: &mut RetireRun,
    ) -> Result<RetireOutcome, BrokerOpError> {
        let _span = crate::phase_telemetry::span("checkout_retirement_judge");
        let _lane = RetirementLaneScope::enter();
        run.keep_detail = None;
        run.saved_in = None;
        let keep = |code: &'static str| {
            let kept = RetireOutcome::Kept(code);
            crate::phase_telemetry::add(kept.counter(), std::time::Duration::ZERO);
            Ok(kept)
        };
        // One judgement at a time on this volume, host-wide, when the run
        // asks for it: waited for until the run's deadline.
        let volume_turn = match run.volume_turn.clone() {
            Some(path) => {
                let wait = crate::phase_telemetry::span("checkout_retirement_volume_turn_wait");
                let turn = lane::take_volume_turn(&path, run.deadline);
                drop(wait);
                match turn {
                    Ok(Some(turn)) => Some(turn),
                    Ok(None) => {
                        crate::phase_telemetry::add(
                            "checkout_retirement_volume_turn_unavailable",
                            std::time::Duration::ZERO,
                        );
                        return keep("volume_turn_unavailable");
                    }
                    Err(_) => return keep("volume_turn_error"),
                }
            }
            None => None,
        };
        let _turn_held = volume_turn
            .as_ref()
            .map(|_| crate::phase_telemetry::span("checkout_retirement_volume_turn_held"));
        let judged = Instant::now();
        let slice_deadlines = (run.deadline, run.archive_deadline);
        run.granted = run.deadline.saturating_duration_since(judged);
        (run.extended, run.long) = (false, false);
        let outcome = self.retire_closed_checkout_inner(session_id, run);
        (run.deadline, run.archive_deadline) = slice_deadlines;
        let outcome = outcome?;
        // The long slot is spent only by a judgement that needed it: a cheap
        // keep leaves it to the next checkout.
        if run.long
            && (judged.elapsed() >= lane::RETIRE_LANE_SLICE
                || match outcome {
                    RetireOutcome::Kept(code) => remembered_keep(code),
                    _ => true,
                })
        {
            run.long_slot = false;
            crate::phase_telemetry::add(
                "checkout_retirement_long_judgement",
                std::time::Duration::ZERO,
            );
        }
        crate::phase_telemetry::add(outcome.counter(), std::time::Duration::ZERO);
        // Why `finish` left this checkout, when it said: carried into the
        // remembered keep's detail, so a keep is never judged blind of it.
        let finish_keep = self.finish_keep(session_id);
        if finish_keep.is_some() {
            crate::phase_telemetry::add(
                "checkout_retirement_judged_after_finish_keep",
                std::time::Duration::ZERO,
            );
        }
        match outcome {
            RetireOutcome::Kept(code) if remembered_keep(code) => {
                if let Ok(session) = self.store_ref().session(session_id) {
                    let detail = match (run.keep_detail.take(), finish_keep) {
                        (detail, None) => detail,
                        (Some(detail), Some(keep)) => {
                            Some(format!("{detail} (finish kept it: {})", keep.reason))
                        }
                        (None, Some(keep)) => Some(format!("finish kept it: {}", keep.reason)),
                    };
                    self.remember_keep(&session, code, detail);
                }
            }
            RetireOutcome::Kept(_) => {}
            RetireOutcome::RetiredClean
            | RetireOutcome::RetiredForced
            | RetireOutcome::RetiredArchived { .. }
            | RetireOutcome::RetiredOperationArchived { .. } => {
                self.leave_checkout_tombstone(session_id, run.saved_in.take());
                self.forget_keep(session_id);
                if finish_keep.is_some() {
                    crate::warn_unrecorded(
                        "forget why finish kept a retired checkout",
                        self.update_meta_json(
                            FINISH_KEEPS_KEY,
                            |stored: &mut std::collections::BTreeMap<i64, FinishKeep>| {
                                stored.remove(&session_id);
                            },
                        ),
                    );
                }
                self.mark_session_in_set(CHECKOUT_RETIREMENT_TOO_LARGE_KEY, session_id, false);
                self.mark_session_in_set(CHECKOUT_RETIREMENT_IN_PROGRESS_KEY, session_id, false);
            }
        }
        Ok(outcome)
    }

    /// Whether the tombstone at `path` has done its job: the archive it
    /// names is proven gone, or it names none and is older than
    /// `recovery_archive_days` (`0` keeps it). One that cannot be read, or
    /// whose archive cannot be looked at (its volume is not mounted, say),
    /// stays.
    fn tombstone_expired(&self, path: &Path) -> bool {
        let Ok(Some(note)) = super::tombstone::read_checkout_tombstone(path) else {
            return false;
        };
        if let Some(archive) = super::tombstone::note_archive(&note) {
            let gone = archive_lookup::archive_proven_gone(&archive);
            if !gone && std::fs::symlink_metadata(&archive).is_err() {
                crate::phase_telemetry::add(
                    "checkout_retirement_tombstone_kept_archive_unknown",
                    std::time::Duration::ZERO,
                );
            }
            return gone;
        }
        let days = crate::load_retention_policy(self.main_root())
            .map(|policy| policy.recovery_archive_days)
            .unwrap_or(90);
        days > 0
            && std::fs::metadata(path.join(super::tombstone::TOMBSTONE_FILE))
                .and_then(|metadata| metadata.modified())
                .ok()
                .and_then(|modified| modified.elapsed().ok())
                .is_some_and(|age| age.as_secs() >= u64::from(days) * 86_400)
    }

    /// Whether the tombstone at `path` is older than the host's artifact max
    /// age and nothing needs it any more (see
    /// [`Self::tombstone_older_than_without_need`]). `false` when the max age
    /// is off.
    fn tombstone_past_max_age(&self, session_id: i64, path: &Path) -> bool {
        super::strip_idle::artifact_max_age_ms(self.storage_context().host_state_dir.as_deref())
            .is_some_and(|age| self.tombstone_older_than_without_need(session_id, path, age))
    }

    /// Whether the tombstone at `path` is at least `age_ms` old and
    /// `start --reuse` does not need it: it names no archive (the work is in
    /// Git; the restore recreates the checkout from the branch), or the
    /// archive it names is the one this repository's own record names, which
    /// the restore finds without the note. A tombstone naming an archive the
    /// record does not (or cannot be read) stays: it may be the only thing
    /// that does.
    fn tombstone_older_than_without_need(&self, session_id: i64, path: &Path, age_ms: i64) -> bool {
        let Ok(Some(note)) = super::tombstone::read_checkout_tombstone(path) else {
            return false;
        };
        let old_enough = std::fs::metadata(path.join(super::tombstone::TOMBSTONE_FILE))
            .and_then(|metadata| metadata.modified())
            .ok()
            .and_then(|modified| modified.elapsed().ok())
            .is_some_and(|age| {
                i64::try_from(age.as_millis()).is_ok_and(|elapsed| elapsed >= age_ms)
            });
        if !old_enough {
            return false;
        }
        match super::tombstone::note_archive(&note) {
            None => true,
            Some(named) => {
                matches!(self.recorded_archive(session_id), Ok(Some(recorded)) if recorded == named)
            }
        }
    }

    /// Whether `session_id`'s checkout was retired through an archive that is
    /// still there, for a decision that deletes when there is none: `None`
    /// when the record cannot be read, or when the recorded archive cannot be
    /// looked at (an unreadable path, or the directory that held it is gone
    /// with its volume).
    pub(crate) fn session_archive_recorded(&self, session_id: i64) -> Option<bool> {
        let Some(archive) = self.recorded_archive(session_id).ok()? else {
            return Some(false);
        };
        match std::fs::metadata(archive.join(crate::cleanup_resolve::MANIFEST_FILE)) {
            Ok(metadata) => Some(metadata.is_file()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                archive.parent().is_some_and(Path::is_dir).then_some(false)
            }
            Err(_) => None,
        }
    }

    /// Leave a tombstone where `session_id`'s checkout was, now that it is
    /// retired (see `super::tombstone`): `saved` is the archive the
    /// retirement wrote. A checkout whose work was all in Git has none; it is
    /// recreated from its branch and leaves nothing behind.
    fn leave_checkout_tombstone(&self, session_id: i64, saved: Option<super::tombstone::SavedIn>) {
        let Some(saved) = saved else {
            return;
        };
        let Ok(session) = self.store_ref().session(session_id) else {
            return;
        };
        let worktree = Path::new(&session.worktree_path);
        if std::fs::symlink_metadata(worktree).is_ok() {
            return;
        }
        // Recorded with the session, so any lane can tell this session has
        // something to restore without reading directory names. Restore does
        // not read an operation archive: its tombstone gives the manual steps
        // and nothing is recorded.
        if let super::tombstone::SavedIn::Recovery(archive) = &saved {
            crate::warn_unrecorded(
                "record a session's recovery archive",
                self.record_session_archive(session_id, archive),
            );
        }
        match super::tombstone::write_checkout_tombstone(worktree, &session, &saved) {
            Ok(()) => crate::phase_telemetry::add(
                "checkout_retirement_tombstone_written",
                std::time::Duration::ZERO,
            ),
            Err(error) => {
                crate::phase_telemetry::add(
                    "checkout_retirement_tombstone_failed",
                    std::time::Duration::ZERO,
                );
                crate::warn_unrecorded::<(), _>("leave a retired checkout's tombstone", Err(error));
            }
        }
    }

    /// Retire `session_id`'s checkout right after an automatic close, when
    /// the caller has time left (a budgeted maintenance pass). Anything the
    /// inline attempt keeps is retried by the lane, which a close requests
    /// anyway.
    pub(crate) fn retire_inline_after_close(
        &mut self,
        session_id: i64,
        deadline: Option<Instant>,
    ) -> bool {
        let Some(deadline) = deadline else {
            return false;
        };
        if deadline.saturating_duration_since(Instant::now()) < RETIRE_INLINE_MIN_BUDGET {
            return false;
        }
        let inline_deadline = deadline.min(Instant::now() + RETIRE_INLINE_BUDGET);
        let outcome = self
            .begin_checkout_retirement_run(inline_deadline)
            .and_then(|run| match run {
                Some(mut run) => {
                    run.inline = true;
                    self.retire_closed_checkout(session_id, &mut run).map(Some)
                }
                None => Ok(None),
            });
        match outcome {
            Ok(Some(outcome)) if outcome.retired() => {
                crate::phase_telemetry::add(
                    "checkout_retirement_inline_retired",
                    std::time::Duration::ZERO,
                );
                true
            }
            Ok(_) => false,
            Err(error) => {
                crate::warn_unrecorded::<(), _>("retire a checkout at close", Err(error));
                false
            }
        }
    }

    /// [`Self::retire_inline_after_close`] for a session that closed with no
    /// work (checkout phase 6): the checkout is retired at close under the
    /// phase-2 proofs, with no lane pass, and counted as
    /// `session_close_no_work_inline_retired`.
    pub(crate) fn retire_no_work_inline_after_close(
        &mut self,
        session_id: i64,
        deadline: Option<Instant>,
    ) -> bool {
        let retired = self.retire_inline_after_close(session_id, deadline);
        if retired {
            crate::session_churn::record(
                self.store_ref(),
                crate::session_churn::ChurnEvent::CloseNoWorkInlineRetired,
            );
        }
        retired
    }

    /// Whether `session`'s checkout holds nothing: on its branch, at the
    /// commit it started from, with no staged, unstaged or untracked file.
    /// Anything unreadable is work.
    pub(crate) fn checkout_holds_no_work(&self, session: &Session) -> bool {
        let Some(base) = session.diff_base.as_deref() else {
            return false;
        };
        if session.origin != crate::SessionOrigin::Spawned {
            return false;
        }
        let Ok(checkout) = GitRepo::discover(Path::new(&session.worktree_path)) else {
            return false;
        };
        checkout.root() == Path::new(&session.worktree_path)
            && checkout
                .current_branch()
                .is_ok_and(|branch| branch == session.branch)
            && checkout.head_commit().is_ok_and(|head| head == base)
            && checkout
                .uncommitted_summary()
                .is_ok_and(|summary| summary.is_empty())
    }

    /// Retire an orphaned checkout of this repository (its Git registration
    /// is gone) by resuming its interrupted finish cleanup: only with the
    /// recorded proof (`Finish` lane), through `Broker::cleanup` without
    /// force and only its content-verified orphan removal; any refusal keeps
    /// it (`orphan_cleanup_refused`, remembered with its reason).
    fn resume_orphan_cleanup(
        &mut self,
        session_id: i64,
        worktree: &Path,
        run: &mut RetireRun,
    ) -> Result<RetireOutcome, BrokerOpError> {
        let _phase = crate::phase_telemetry::span("checkout_retirement_phase_orphan_cleanup");
        // Only an orphan with the recorded interrupted finish-cleanup proof,
        // as the cleanup that acts on it judges it, is resumed; and only
        // through the content-verified removal (the recursive orphan removal
        // refuses inside `OrphanResumeOnlyScope`), which keeps every path
        // that changed or appeared after the proof.
        let session = self.store_ref().session(session_id)?;
        if self
            .interrupted_finish_orphan_cleanup_proof_for_retirement(&session)
            .is_none()
        {
            run.keep_detail = Some(
                "orphaned checkout without a recorded interrupted finish-cleanup proof; nothing proves its content is held elsewhere".into(),
            );
            return Ok(RetireOutcome::Kept("orphan_cleanup_refused"));
        }
        crate::phase_telemetry::add(
            "checkout_retirement_orphan_cleanup_attempted",
            std::time::Duration::ZERO,
        );
        let _resume_only = super::cleanup::OrphanResumeOnlyScope::enter();
        match self.cleanup(session_id, false) {
            Ok(()) if std::fs::symlink_metadata(worktree).is_err() => {
                crate::phase_telemetry::add(
                    "checkout_retirement_orphan_cleanup_completed",
                    std::time::Duration::ZERO,
                );
                Ok(RetireOutcome::RetiredClean)
            }
            Ok(()) => {
                run.keep_detail = Some("the orphan cleanup left the folder in place".into());
                Ok(RetireOutcome::Kept("orphan_cleanup_refused"))
            }
            Err(error) => {
                run.keep_detail = Some(error.to_string());
                Ok(RetireOutcome::Kept("orphan_cleanup_refused"))
            }
        }
    }

    fn retire_closed_checkout_inner(
        &mut self,
        session_id: i64,
        run: &mut RetireRun,
    ) -> Result<RetireOutcome, BrokerOpError> {
        use RetireOutcome::Kept;
        if Instant::now() >= run.deadline {
            return Ok(Kept("deadline"));
        }
        let _git_deadline = crate::git::limit_git_until(run.deadline);
        let session = self.store_ref().session(session_id)?;
        let leftover = session.cleanup_state == crate::SessionCleanupState::Cleaned;
        if !session.status.is_closed()
            || !matches!(
                session.cleanup_state,
                crate::SessionCleanupState::Closed | crate::SessionCleanupState::Cleaned
            )
        {
            return Ok(Kept("not_closed"));
        }
        if session.origin != crate::SessionOrigin::Spawned {
            return Ok(Kept("adopted"));
        }
        let worktree = PathBuf::from(&session.worktree_path);
        match std::fs::symlink_metadata(&worktree) {
            Ok(metadata) if metadata.is_dir() && !metadata.file_type().is_symlink() => {}
            _ => return Ok(Kept("checkout_missing")),
        }
        // Judged only through the row that owns the folder at its path
        // (`path_superseded_by`): a cleaned session's leftover only when
        // every row recorded there is cleaned, a closed session's checkout
        // only when no newer row there is closed. Asked before the plan, so
        // a superseded row never pays for one.
        match self.path_superseded(&session) {
            Ok(false) => {}
            Ok(true) => return Ok(Kept("leftover_superseded")),
            Err(_) => return Ok(Kept("open_session_unknown")),
        }
        // A sandboxed process cannot write a snapshot, and nothing is removed
        // without one: no judgement, no snapshot attempt, no deadline
        // override. Another context judges the checkout.
        if crate::sandbox_context::current_process_sandboxed() {
            self.note_sandboxed_stand_down();
            return Ok(Kept("sandboxed_context"));
        }
        let mut deadline = super::retire_deadline::Deadline::of(&session, crate::clock::epoch_ms());
        let _decision = crate::phase_telemetry::span("checkout_retirement_decision");
        if leftover {
            // A folder left behind by a session already recorded as
            // cleaned: only once that session's recorded holder is gone or
            // was never bound (a transient keep; past the deadline the
            // process-use check below still stops a live user).
            let mut holders = crate::session_holder::RecordedHolderProcessTable::default();
            if let Some(code) = self.closed_checkout_holder_keep(&session, &mut holders)
                && let Some(keep) = deadline.transient(code)
            {
                return Ok(keep);
            }
        }
        {
            let _phase = crate::phase_telemetry::span("checkout_retirement_phase_ownership");
            match self.is_broker_owned_worktree_checked(&session, &worktree) {
                Ok(true) => {}
                Ok(false) => return Ok(Kept("not_owned")),
                Err(_) => return Ok(Kept("ownership_unknown")),
            }
        }
        let sessions_phase = crate::phase_telemetry::span("checkout_retirement_phase_sessions");
        if let Some(code) = run.open_session_keep(session_id, &worktree) {
            if code == "open_session" {
                return Ok(Kept(code));
            }
            if let Some(keep) = deadline.transient(code) {
                return Ok(keep);
            }
        }
        match self
            .store_ref()
            .unreleased_unexpired_leases_for_sessions_at(&[session_id], crate::clock::epoch_ms())
        {
            Ok(leases) if leases.is_empty() => {}
            Ok(_) => {
                // A closed session's implicit (diff-derived) leases describe
                // no intent: `finish` releases them as it closes, and one
                // recorded after the close (15 on the busiest repository,
                // 24 s after a finish) is stale. They are released here;
                // an explicit claim keeps the checkout until the deadline,
                // when the closed session's leases are released too.
                match self.store().release_implicit_leases_of_closed_session(
                    session_id,
                    "closed_session_implicit_lease",
                ) {
                    Ok(released) if released > 0 => crate::phase_telemetry::add(
                        "checkout_retirement_released_closed_session_implicit_leases",
                        std::time::Duration::ZERO,
                    ),
                    Ok(_) => {}
                    Err(_) => {
                        if let Some(keep) = deadline.transient("lease_unknown") {
                            return Ok(keep);
                        }
                    }
                }
                match self
                    .store_ref()
                    .unreleased_unexpired_leases_for_sessions_at(
                        &[session_id],
                        crate::clock::epoch_ms(),
                    ) {
                    Ok(leases) if leases.is_empty() => {}
                    Ok(_) => {
                        if let Some(keep) = deadline.transient("lease_held") {
                            return Ok(keep);
                        }
                        // Released just before the removal, once it is
                        // certain to go ahead.
                        deadline.release_leases = true;
                    }
                    Err(_) => {
                        if let Some(keep) = deadline.transient("lease_unknown") {
                            return Ok(keep);
                        }
                    }
                }
            }
            Err(_) => {
                if let Some(keep) = deadline.transient("lease_unknown") {
                    return Ok(keep);
                }
            }
        }
        let gate_deadline = run.deadline;
        match crate::gates::checked_running_session_gates_until(
            self.main_root(),
            session_id,
            || Instant::now() >= gate_deadline,
            256,
        ) {
            Some(gates) if gates.is_empty() => {}
            Some(_) => {
                if let Some(keep) = deadline.transient("gate_running") {
                    return Ok(keep);
                }
            }
            None => {
                if let Some(keep) = deadline.transient("gates_unknown") {
                    return Ok(keep);
                }
            }
        }
        match self.session_operations_unresolved_ignoring_dead_receipts(session_id) {
            Ok(false) => {}
            Ok(true) => {
                if let Some(keep) = deadline.transient("operation_unresolved") {
                    return Ok(keep);
                }
            }
            Err(_) => {
                if let Some(keep) = deadline.transient("operations_unknown") {
                    return Ok(keep);
                }
            }
        }
        drop(sessions_phase);
        // Hard stops: never overridden, whatever the checkout's age. The
        // run's one open-file observation is asked before any Git call, so a
        // checkout a process holds is kept without one (on a slow volume a
        // Git call took the whole lap: 37 to 45 s for one checkout on the
        // busiest repository). Could not look is not a verdict about this
        // checkout: the caller stops the lap here and retries soon instead
        // of keeping every later checkout as unknown.
        let run_process_use = {
            let _phase = crate::phase_telemetry::span("checkout_retirement_phase_process_use");
            match run.process_use() {
                Ok(snapshot) => snapshot,
                Err(reason) => {
                    run.keep_detail = Some(reason);
                    return retire_hard_stop("process_use_unknown");
                }
            }
        };
        if crate::reclaim::open_file_snapshot_blocker_for_worktree(&run_process_use, &worktree)
            .is_some()
        {
            return retire_hard_stop("process_using_checkout");
        }
        // A live artifact producer holds the checkout's lock. Markers of a
        // producer that is gone are no hard stop.
        match self.retirement_artifact_use_gate(&worktree, &mut deadline) {
            Ok(reclaimer) => drop(reclaimer),
            Err(outcome) => return Ok(outcome),
        }
        // A worktree lock somebody else placed is their protection.
        if self
            .main_git_common_dir()
            .ok()
            .and_then(|common| {
                crate::checkout_trash::foreign_worktree_lock(&self.repo, &common, &worktree)
            })
            .is_some()
        {
            return retire_hard_stop("worktree_locked");
        }
        // A merge, rebase, cherry-pick, revert or bisect in progress, or
        // unmerged index entries, is a transient keep: its state lives in the
        // registration, and the snapshot records it (`git-state/`) and pins
        // the commits it names, so past the deadline it no longer stops the
        // removal.
        {
            let _phase = crate::phase_telemetry::span("checkout_retirement_phase_operation_state");
            match GitRepo::discover(&worktree).and_then(|checkout| checkout.operation_in_progress())
            {
                Ok(None) => {}
                Ok(Some(_)) => {
                    self.mark_session_in_set(CHECKOUT_RETIREMENT_IN_PROGRESS_KEY, session_id, true);
                    if let Some(keep) = deadline.transient("operation_in_progress") {
                        return Ok(keep);
                    }
                }
                // The lap's deadline cut the Git call short: no verdict.
                Err(_) if Instant::now() >= run.deadline => return Ok(Kept("deadline")),
                // A positively identified orphan of this repository (its Git
                // registration is gone): snapshotted first, then what
                // `finish cleanup <id>` does for it with its recorded proof.
                // The trash move needs a registration, so an orphan cannot
                // go through the new removal (phase 5 revisits it).
                Err(_)
                    if !run.inline
                        && self
                            .is_orphaned_worktree_of_this_repository_checked(&worktree)
                            .unwrap_or(false) =>
                {
                    if let Err(error) = self.snapshot_for_retirement_within(
                        &session,
                        &worktree,
                        super::snapshot::lap_budget(run.deadline),
                    ) {
                        run.keep_detail = Some(error.to_string());
                        return super::retire_deadline::snapshot_failure_outcome(&error);
                    }
                    return self.resume_orphan_cleanup(session_id, &worktree, run);
                }
                Err(_) => {
                    if let Some(keep) = deadline.transient("operation_state_unknown") {
                        return Ok(keep);
                    }
                }
            }
        }
        let _run_process_use = RunProcessUseScope::enter(run_process_use);
        // The snapshot, under its own budget and before any claim, so the
        // claimed move keeps all of its time. Any failure is a hard stop:
        // nothing is removed that is not held in `refs/aethyme/snapshots`.
        let snapshot = {
            let _phase = crate::phase_telemetry::span("checkout_retirement_phase_snapshot");
            match self.snapshot_for_retirement_within(
                &session,
                &worktree,
                super::snapshot::lap_budget(run.deadline),
            ) {
                Ok(snapshot) => snapshot,
                Err(error) => {
                    run.keep_detail = Some(error.to_string());
                    return super::retire_deadline::snapshot_failure_outcome(&error);
                }
            }
        };
        let forced = !deadline.overridden.is_empty();
        if forced {
            if !self.retirement_force_enabled() {
                // Report-only: everything was computed, nothing is removed.
                self.record_would_force_retirement(session_id, &deadline);
                return Ok(Kept("would_force"));
            }
            // Paced like the other unattended removals.
            if run.forced >= super::retire_deadline::FORCED_PER_RUN
                || matches!(
                    crate::gc::unattended_pacing::unattended_pressure_check(Some(run.deadline)),
                    crate::gc::unattended_pacing::PressureVerdict::MemoryBackoff
                )
            {
                return Ok(Kept("force_paced"));
            }
        } else {
            self.forget_force_record(super::retire_deadline::WOULD_FORCE_KEY, session_id);
            // A checkout whose snapshot holds more than HEAD (edits,
            // staged or untracked files) is removed only once enforcement is
            // on: until then reuse is not proven to bring them back for
            // every reader, so report-only means no dirty checkout leaves.
            if !self.retirement_force_enabled() {
                let dirty = super::snapshot::holds_more_than_head(&worktree, &snapshot)
                    .unwrap_or(true)
                    || self.snapshot_head_off_branch(&session, &snapshot);
                if dirty {
                    crate::phase_telemetry::add(
                        "checkout_retirement_would_remove_dirty",
                        std::time::Duration::ZERO,
                    );
                    return Ok(Kept("would_remove_dirty"));
                }
            }
        }
        run_before_retire_claim();
        let Some(_claim) = self.try_claim_worktree_lifecycle("retire")? else {
            return Ok(Kept("lifecycle_busy"));
        };
        let recheck = crate::phase_telemetry::span("checkout_retirement_recheck_under_claim");
        let current = self.store_ref().session(session_id)?;
        if !current.status.is_closed()
            || current.cleanup_state != session.cleanup_state
            || current.worktree_path != session.worktree_path
        {
            return Ok(Kept("changed_session"));
        }
        // Normative: the checkout must still be what the snapshot holds. A
        // change since (a process wrote, a commit landed) keeps it for now;
        // the next pass snapshots the new state outside the claim.
        let head = GitRepo::discover(&worktree)
            .ok()
            .and_then(|checkout| checkout.head_commit().ok());
        if !snapshot.unborn && head.as_deref() != Some(snapshot.head.as_str()) {
            crate::phase_telemetry::add(
                "checkout_retirement_recheck_mismatch",
                std::time::Duration::ZERO,
            );
            return Ok(Kept("changed_head"));
        }
        match super::snapshot::working_tree_hash_of(&worktree) {
            Ok(hash) if hash == snapshot.working_tree_hash => {}
            Ok(_) => {
                crate::phase_telemetry::add(
                    "checkout_retirement_recheck_mismatch",
                    std::time::Duration::ZERO,
                );
                run.keep_detail =
                    Some("the checkout changed after its snapshot was taken".to_owned());
                return Ok(Kept("changed_tree"));
            }
            Err(error) => {
                run.keep_detail = Some(error.to_string());
                return Ok(Kept("changed_tree"));
            }
        }
        // The live producer check again, now holding its lock through the
        // move.
        let _artifact_use = match self.retirement_artifact_use_gate(&worktree, &mut deadline) {
            Ok(reclaimer) => reclaimer,
            Err(outcome) => return Ok(outcome),
        };
        drop(recheck);
        // The run's observation may be minutes old, and the snapshot above
        // alone can take two: look again right before the move unless it is
        // fresh. The move then judges by this one.
        let fresh_use = if run
            .process_use_age()
            .is_none_or(|age| age > super::strip_idle::PROCESS_USE_FRESH_FOR)
        {
            let started = Instant::now();
            let fresh = crate::session_holder::retirement_run_process_use_snapshot(
                RETIRE_PROCESS_USE_BUDGET,
            );
            crate::phase_telemetry::add("checkout_retirement_fresh_process_use", started.elapsed());
            match &fresh {
                crate::reclaim::OpenFileSnapshot::Complete(_) => {
                    if crate::reclaim::open_file_snapshot_blocker_for_worktree(&fresh, &worktree)
                        .is_some()
                    {
                        return retire_hard_stop("process_using_checkout");
                    }
                }
                crate::reclaim::OpenFileSnapshot::Incomplete { reason, .. } => {
                    run.keep_detail = Some(reason.clone());
                    return retire_hard_stop("process_use_unknown");
                }
            }
            Some(std::rc::Rc::new(fresh))
        } else {
            None
        };
        let _fresh_use_scope = fresh_use.map(RunProcessUseScope::enter);
        let moved = {
            let _phase = crate::phase_telemetry::span("checkout_retirement_phase_move");
            // The snapshot holds the work, the operation state and the
            // commits only this checkout reaches.
            let _covered = SnapshotCoversScope::enter(
                session_id,
                deadline.overridden.contains(&"holder_alive")
                    || deadline.overridden.contains(&"holder_unknown"),
            );
            let _environments = deadline
                .past
                .then(crate::checkout_trash::BestEffortEnvironmentsScope::enter);
            self.remove_checkout_through_trash(&current, &worktree, true)
        };
        match moved {
            Ok(()) if !worktree.exists() => {}
            Ok(()) => return Ok(Kept("trash_refused")),
            Err(error) => {
                let reason = error.to_string();
                let code = super::retire_deadline::trash_refusal_code(&reason);
                run.keep_detail = Some(reason);
                if super::retire_deadline::classify(code)
                    == super::retire_deadline::CodeClass::HardStop
                {
                    return retire_hard_stop(code);
                }
                return Ok(Kept(code));
            }
        }
        // The checkout is in the trash either way; a failed record is
        // reconciled by the next run from the tombstone.
        self.record_trashed_session_cleaned(session_id);
        // The closed session's leases go only now that the checkout is gone,
        // so a keep after the claim leaves them as they were.
        if deadline.release_leases {
            match self
                .store()
                .release_all_leases_of_closed_session(session_id, "closed_session_deadline")
            {
                Ok(released) => {
                    for _ in 0..released {
                        crate::phase_telemetry::add(
                            "checkout_retirement_released_leases_at_deadline",
                            std::time::Duration::ZERO,
                        );
                    }
                }
                Err(error) => crate::warn_unrecorded::<(), _>(
                    "release a closed session's leases at the deadline",
                    Err(error),
                ),
            }
        }
        if self.trashed_environments_pending(session_id) {
            deadline.overridden.push("environments_unavailable");
        }
        if forced || !deadline.overridden.is_empty() {
            run.forced += 1;
            self.record_forced_retirement(session_id, &deadline);
            return Ok(RetireOutcome::RetiredForced);
        }
        Ok(RetireOutcome::RetiredClean)
    }

    /// This repository's archive-destination denial back-off.
    pub(crate) fn archive_denial_backoff(&self) -> ArchiveDenialBackoff {
        self.meta_json(CHECKOUT_RETIREMENT_ARCHIVE_DENIED_KEY)
    }

    #[allow(dead_code)] // Phase 5 of the checkout lifecycle redesign deletes this.
    fn record_archive_denial_backoff(&self, backoff: ArchiveDenialBackoff) {
        if backoff == self.archive_denial_backoff() {
            return;
        }
        crate::warn_unrecorded(
            "record the archive-destination denial back-off",
            self.store_ref().meta_set(
                CHECKOUT_RETIREMENT_ARCHIVE_DENIED_KEY,
                &serde_json::to_string(&backoff).unwrap_or_default(),
            ),
        );
    }

    /// Retire the checkout of a closed session whose merge, rebase,
    /// cherry-pick, revert or bisect was abandoned: archive the operation
    /// state, the raw index, every changed or untracked file and the
    /// protected ignored files, verified by reading them back; pin every
    /// commit the state names; then move the checkout into the trash under
    /// the lifecycle claim. Any failure keeps the checkout.
    #[allow(dead_code)] // Phase 5 of the checkout lifecycle redesign deletes this.
    fn retire_abandoned_operation(
        &mut self,
        session: &Session,
        worktree: &Path,
        run: &mut RetireRun,
    ) -> Result<RetireOutcome, BrokerOpError> {
        use RetireOutcome::Kept;
        // No live holder may be bound to the session: an agent that still
        // holds it may come back to the operation.
        let mut holders = crate::session_holder::RecordedHolderProcessTable::default();
        if let Some(code) = self.closed_checkout_holder_keep(session, &mut holders) {
            return Ok(Kept(code));
        }
        run_before_retire_claim();
        let Some(_claim) = self.try_claim_worktree_lifecycle("retire")? else {
            return Ok(Kept("lifecycle_busy"));
        };
        let current = self.store_ref().session(session.id)?;
        if !current.status.is_closed()
            || current.cleanup_state != session.cleanup_state
            || current.worktree_path != session.worktree_path
        {
            return Ok(Kept("changed_session"));
        }
        let policy = match crate::auto_cleanup::AutoCleanupPolicy::load(self.main_root()) {
            Ok(policy) => policy,
            Err(error) => {
                run.keep_detail = Some(error);
                return Ok(Kept("operation_archive_failed"));
            }
        };
        let archive_root = self.retirement_archive_root()?;
        run_before_timed_step(run, "operation");
        let archived = super::retire_operation::write_operation_archive(
            &super::retire_operation::OperationArchiveRequest {
                session_id: session.id,
                branch: &current.branch,
                task: current.task.as_deref(),
                worktree,
                archive_root: &archive_root,
                policy: &policy,
                max_bytes: retire_archive_max_bytes(),
                deadline: run.archive_deadline,
            },
        );
        let archived = match archived {
            Ok(archived) => archived,
            Err(super::retire_operation::OperationArchiveError::TooLarge(reason)) => {
                run.keep_detail = Some(reason);
                self.mark_session_in_set(CHECKOUT_RETIREMENT_TOO_LARGE_KEY, session.id, true);
                return Ok(Kept("archive_too_large"));
            }
            Err(super::retire_operation::OperationArchiveError::Refused(reason)) => {
                run.keep_detail = Some(reason);
                return Ok(Kept(if Instant::now() >= run.archive_deadline {
                    run.out_of_time_keep(session.id)
                } else {
                    "operation_archive_failed"
                }));
            }
        };
        for commit in &archived.commits {
            if let Err(reason) = run_git_text(
                self.main_root(),
                &[
                    "update-ref",
                    &format!("refs/aethyme/retired/{}/{commit}", session.id),
                    commit,
                ],
            ) {
                run.keep_detail = Some(format!(
                    "the operation's commits could not be pinned (archive {} kept): {reason}",
                    archived.path.display()
                ));
                return Ok(Kept("operation_archive_failed"));
            }
        }
        run_before_operation_move();
        // Someone who worked in the checkout after the copy keeps it: an
        // edit that reached only the trash would be deleted with it.
        if let Err(reason) = super::retire_operation::sources_unchanged(&archived, worktree) {
            run.keep_detail = Some(format!(
                "{reason} (archive {} kept)",
                archived.path.display()
            ));
            self.forget_keep(session.id);
            return Ok(Kept("changed_after_archive"));
        }
        let moved = {
            let _phase = crate::phase_telemetry::span("checkout_retirement_phase_move");
            let _archived_state = OperationStateArchivedScope::enter(session.id);
            self.remove_checkout_through_trash(&current, worktree, true)
        };
        match moved {
            Ok(()) if !worktree.exists() => {}
            Ok(()) => return Ok(Kept("trash_refused")),
            Err(error) => {
                run.keep_detail = Some(format!(
                    "{error} (archive {} kept)",
                    archived.path.display()
                ));
                return Ok(Kept("trash_refused"));
            }
        }
        crate::phase_telemetry::add(
            "checkout_retirement_abandoned_operation_archived",
            std::time::Duration::ZERO,
        );
        self.record_trashed_session_cleaned(session.id);
        run.saved_in = Some(super::tombstone::SavedIn::Operation(archived.path));
        Ok(RetireOutcome::RetiredOperationArchived {
            bytes: archived.bytes,
        })
    }

    /// The worker lane: judge closed sessions that still have a checkout,
    /// by session-id cursor, until `deadline` less the drain's share (two
    /// thirds of the time, half while the trash is behind), then drain the
    /// trash with at least its share ([`trash_drain_deadline`]).
    pub(crate) fn run_checkout_retirement(
        &mut self,
        deadline: Instant,
    ) -> Result<CheckoutRetirementReport, BrokerOpError> {
        let _span = crate::phase_telemetry::span("checkout_retirement_run");
        let _lane = RetirementLaneScope::enter();
        // One `git worktree list` for the whole run, not one per checkout.
        let _inventory = crate::git::WorktreeInventoryRunScope::enter();
        let started = Instant::now();
        let window = deadline.saturating_duration_since(started);
        let setup_span = crate::phase_telemetry::span("checkout_retirement_setup");
        let trash_behind = self
            .checkout_trash_deletable_backlog(&self.checkout_trash_rows())
            .behind(crate::clock::epoch_ms());
        let sweep_deadline = retirement_sweep_deadline(started, window, trash_behind);
        let mut report = CheckoutRetirementReport::default();
        // Closed checkouts still on disk, as the last strip pass counted
        // them: a large backlog gets the closed lap a larger floor, and the
        // lap before the strip passes.
        let closed_backlog = self
            .checkout_retirement_progress()
            .strip
            .backlog
            .closed_folders;
        drop(setup_span);
        let closed_floor = closed_lap_floor(closed_backlog);
        report.closed_lap_first = closed_lap_first(closed_backlog);
        let mut last_inspection_failure = None;
        // Resolving the open sessions' paths may use the window less the
        // closed lap's floor (never less than a third of it).
        let open_paths_started = Instant::now();
        let begun = self
            .begin_checkout_retirement_run(started + open_paths_allowance(window, closed_floor))?;
        report.open_paths_ms =
            u64::try_from(open_paths_started.elapsed().as_millis()).unwrap_or(u64::MAX);
        if let Some(mut run) = begun {
            run.archive_deadline = deadline;
            report.open_path_resolutions = 1;
            report.open_sessions = run.open_paths.len();
            #[cfg(test)]
            AFTER_OPEN_PATHS.with(|hook| {
                if let Some(hook) = hook.borrow_mut().as_mut() {
                    hook();
                }
            });
            // Each phase gets a share of what is left of the sweep window,
            // never less than its floor (within the lane's own deadline), so
            // a slow phase before it cannot leave it nothing: on the busiest
            // repository 0.8.122's laps got 14 ms and 4 ms after the open
            // paths and the strip pass used the window.
            let share = |part: u32, of: u32, floor: std::time::Duration| {
                let left = sweep_deadline.saturating_duration_since(Instant::now());
                (Instant::now() + (left * part / of).max(floor)).min(deadline)
            };
            // Strip regenerable directories out of closed checkouts: O(1)
            // renames, no walk, capped per run, so the judgement laps that
            // follow see small trees; then the idle open sessions' ones,
            // each pass with its own share.
            let strip_passes =
                |this: &mut Self, run: &mut RetireRun, report: &mut CheckoutRetirementReport| {
                    let strip_deadline = share(2, 5, RETIRE_STRIP_MIN_SHARE);
                    run.deadline = strip_deadline;
                    report.strip = this.strip_closed_checkouts(
                        run,
                        strip_deadline,
                        super::strip::STRIP_CHECKOUTS_PER_RUN,
                    );
                    let idle_backlog: usize =
                        this.meta_json(super::strip_idle::IDLE_STRIP_BACKLOG_KEY);
                    let idle_floor = if idle_backlog >= RETIRE_IDLE_STRIP_BACKLOG_AT {
                        crate::phase_telemetry::add(
                            "checkout_idle_strip_backlog_floor",
                            std::time::Duration::ZERO,
                        );
                        RETIRE_IDLE_STRIP_BACKLOG_MIN_SHARE
                    } else {
                        RETIRE_IDLE_STRIP_MIN_SHARE
                    };
                    let idle_deadline = share(1, 4, idle_floor);
                    run.deadline = idle_deadline;
                    report.idle_strip = this.strip_idle_open_checkouts(
                        run,
                        idle_deadline,
                        super::strip_idle::IDLE_STRIP_CHECKOUTS_PER_RUN,
                    );
                    // Then park the checkouts of stale sessions whose work is
                    // on the remote: the idle strip already took what it may,
                    // the rest of a checkout is rebuilt from its pushed branch.
                    let park_deadline = share(1, 6, RETIRE_PARK_MIN_SHARE);
                    run.deadline = park_deadline;
                    report.park =
                        this.park_stale_checkouts(run, park_deadline, super::park::PARKS_PER_PASS);
                };
            if !report.closed_lap_first {
                strip_passes(self, &mut run, &mut report);
            }
            // Session scratch directories of closed (or replaced) sessions,
            // and the finished command runs of open ones: O(1) renames into
            // the trash with a small fixed budget, before the laps, so build
            // output left there never waits behind them. The run's
            // open-file observation, when this pass is the first to need it,
            // keeps its full budget outside that one: the later laps reuse
            // it. Neither is cut short by what the phases before used of the
            // lane's window (a floor, as for the other phases), but neither
            // starts new work later than `SCRATCH_OVERRUN_MAX` past the
            // lane's deadline: with one item in flight (a replaced
            // directory's fresh observation, 10 s, and a rename) the run
            // ends at most that plus 10 s plus one move past it.
            let scratch_latest = deadline + super::scratch::SCRATCH_OVERRUN_MAX;
            run.deadline = (Instant::now()
                + RETIRE_PROCESS_USE_BUDGET
                + super::scratch::SCRATCH_RETIRE_BUDGET)
                .min(scratch_latest);
            report.scratch = self.retire_session_scratch(
                &mut run,
                super::scratch::SCRATCH_RETIRE_BUDGET,
                scratch_latest,
            );
            // Closed sessions first, then the leftover folders of sessions
            // already recorded as cleaned, each lap with its own cursor and
            // its own share so neither starves the other. Before the strip
            // passes, the closed lap has the rest of the sweep window (at
            // least its floor); after them, half of what they left.
            if closed_floor > RETIRE_LAP_MIN_SHARE {
                crate::phase_telemetry::add(
                    "checkout_retirement_closed_lap_backlog_floor",
                    std::time::Duration::ZERO,
                );
            }
            let closed_deadline = if report.closed_lap_first {
                crate::phase_telemetry::add(
                    "checkout_retirement_closed_lap_first",
                    std::time::Duration::ZERO,
                );
                share(1, 1, closed_floor)
            } else {
                share(1, 2, closed_floor)
            };
            // The closed and cleaned laps run under this repository's
            // retirement lane lock, the one the lane process holds for its
            // whole life: the kernel lock makes the worker's laps and the
            // lane process exclusive, so a checkout is never judged by both
            // and the lap cursors have one writer. When the lane holds it,
            // both laps are the lane's this run.
            let lap_lock = crate::host_state::resolve_host_state_dir().map(|(host_dir, _)| {
                crate::checkout_trash::try_catchup_lane_lock(
                    &self.checkout_retirement_lane_lock_path(&host_dir),
                    self.main_root(),
                )
            });
            let lane_process_live = matches!(lap_lock, Some(Ok(None)));
            if lane_process_live {
                crate::phase_telemetry::add(
                    "checkout_retirement_laps_left_to_lane_process",
                    std::time::Duration::ZERO,
                );
                report.closed_stop = "not_reached_lane_process";
            } else {
                run.deadline = closed_deadline;
                report.lap_complete =
                    self.retirement_lap(&mut run, &mut report, false, closed_deadline)?;
            }
            if report.closed_lap_first {
                strip_passes(self, &mut run, &mut report);
            }
            if !report.process_use_unavailable && !lane_process_live {
                let cleaned_deadline = share(1, 1, RETIRE_CLEANED_LAP_MIN_SHARE);
                run.deadline = cleaned_deadline;
                report.cleaned_lap_complete =
                    self.retirement_lap(&mut run, &mut report, true, cleaned_deadline)?;
            }
            drop(lap_lock);
            last_inspection_failure = run.last_inspection_failure.take();
            report.inspections = std::mem::take(&mut run.inspections);
        } else {
            crate::phase_telemetry::add(
                "checkout_retirement_open_paths_unresolved",
                std::time::Duration::ZERO,
            );
            report.closed_stop = "not_reached_open_paths";
        }
        // The per-repository bound on archive bytes (both locations),
        // recorded in the storage ledger by location. It runs before the
        // drain, which may use the rest of the lane, with at least its own
        // small reserve; it bounds itself further inside. While the last
        // pass knew the size of every archive (measured then or earlier) and
        // found them within the bound, and this run's laps (which ran above)
        // wrote no archive, it runs at most every
        // `RETIRE_ARCHIVE_BOUND_INTERVAL_MS`.
        let archived_this_run = report.retired_archived + report.retired_operation_archived > 0;
        let last_archive_bound = self.last_recovery_archive_bound();
        if archive_bound_due(
            last_archive_bound,
            archived_this_run,
            crate::clock::epoch_ms(),
        ) {
            let _span = crate::phase_telemetry::span("checkout_retirement_archive_bound");
            self.record_recovery_archive_bound(
                deadline.max(Instant::now() + RETIRE_ARCHIVE_BOUND_RESERVE),
            );
        } else {
            crate::phase_telemetry::add(
                "checkout_retirement_archive_bound_not_due",
                std::time::Duration::ZERO,
            );
            if last_archive_bound.is_some_and(|last| last.partial) {
                crate::phase_telemetry::add(
                    "checkout_retirement_archive_bound_not_due_partial",
                    std::time::Duration::ZERO,
                );
            }
        }
        let drain_deadline = trash_drain_deadline(deadline, Instant::now(), window, trash_behind);
        if drain_deadline > deadline && !self.checkout_trash_rows().is_empty() {
            crate::phase_telemetry::value(
                "checkout_trash_drain_budget_extended",
                drain_deadline.saturating_duration_since(deadline),
            );
        }
        let host_dir = self.storage_context().host_state_dir.as_deref();
        report.trash = self.retirement_trash_drain(host_dir, drain_deadline);
        self.record_session_scratch_usage(report.trash.scratch_bytes);
        // Reclaim-plan review snapshots pile up at the pool root unless a
        // plan runs to sweep them (1,215 on the busiest repository): the
        // worker sweeps the stale ones too, with the writer's bounds.
        if let Ok(root) =
            self.require_bound_repository_worktree_root("reclaim plan snapshot pruning")
        {
            let _span = crate::phase_telemetry::span("checkout_retirement_prune_reclaim_snapshots");
            let removed = crate::reclaim::prune_review_snapshots(
                &root,
                std::time::SystemTime::now(),
                Instant::now() + crate::reclaim::SNAPSHOT_PRUNE_BUDGET,
                crate::reclaim::SNAPSHOT_PRUNE_MAX,
                None,
            );
            if removed > 0 {
                crate::phase_telemetry::add(
                    "reclaim_snapshots_pruned_by_worker",
                    std::time::Duration::ZERO,
                );
                crate::phase_telemetry::attach(
                    "reclaim_snapshots_pruned_by_worker",
                    serde_json::json!(removed),
                );
            }
        }
        {
            let _span = crate::phase_telemetry::span("checkout_retirement_sweep_partials");
            for root in self.recovery_archive_roots() {
                super::retire_operation::sweep_stale_partials(&root);
            }
        }
        self.reap_idle_lane_locks_if_due(host_dir);
        // The command metrics log otherwise grows until a reviewed GC runs
        // (about 500 MB on the busiest repository): trim it to retention, at
        // most daily, within this run's deadline.
        self.trim_command_metrics_log_if_due(deadline);
        // The standing rule: no build cache older than a day. The host-wide
        // environment cache has no other unattended eviction.
        if let Some(host_state) = self.storage_context().host_state_dir.as_deref() {
            crate::environments::cache::prune_idle_builds_if_due(
                host_state,
                crate::clock::epoch_ms(),
                deadline,
            );
        }
        // Expiring pins is not urgent (a pin only keeps a commit longer)
        // and used its whole budget on every run: it runs at most every
        // `RETIRE_PIN_PRUNE_INTERVAL_MS`, so the runs in between end sooner
        // and the next run, with its laps, starts sooner.
        let retired_pins = if retire_pin_prune_due(
            self.store_ref()
                .meta_get(CHECKOUT_RETIREMENT_PINS_PRUNED_AT_KEY)
                .ok()
                .flatten()
                .and_then(|value| value.parse().ok()),
            crate::clock::epoch_ms(),
        ) {
            let _prune_span = crate::phase_telemetry::span("checkout_retirement_prune_pins");
            crate::warn_unrecorded(
                "record when retired-commit pins were expired",
                self.store_ref().meta_set(
                    CHECKOUT_RETIREMENT_PINS_PRUNED_AT_KEY,
                    &crate::clock::epoch_ms().to_string(),
                ),
            );
            match self.prune_retired_pins_until(Some(Instant::now() + RETIRE_PIN_PRUNE_BUDGET)) {
                Ok(remaining) => remaining,
                Err(error) => {
                    crate::warn_unrecorded::<(), _>("expire retired-commit pins", Err(error));
                    self.checkout_retirement_progress().retired_pins
                }
            }
        } else {
            crate::phase_telemetry::add(
                "checkout_retirement_prune_pins_not_due",
                std::time::Duration::ZERO,
            );
            self.checkout_retirement_progress().retired_pins
        };
        let _record_span = crate::phase_telemetry::span("checkout_retirement_record_progress");
        let kept = report.kept.values().sum::<usize>();
        crate::phase_telemetry::attach(
            "checkout_retirement",
            serde_json::json!({
                "examined": report.examined,
                "closed_examined": report.closed_examined,
                "closed_stop": report.closed_stop,
                "closed_lap_first": report.closed_lap_first,
                "open_sessions": report.open_sessions,
                "open_paths_ms": report.open_paths_ms,
                "inspections": {
                    "started": report.inspections.started,
                    "succeeded": report.inspections.succeeded,
                    "failed": report.inspections.failed,
                    "cut_by_deadline": report.inspections.cut_by_deadline,
                    "refused": report.inspections.refused,
                    "median_succeeded_ms": report.inspections.median_succeeded_ms(),
                },
                "failed_inspection_ms": report.failed_inspection_ms,
                "retired_clean": report.retired_clean,
                "retired_forced": report.retired_forced,
                "retired_archived": report.retired_archived,
                "retired_operation_archived": report.retired_operation_archived,
                "retired_cleaned_leftovers": report.retired_cleaned_leftovers,
                "archive_bytes": report.archive_bytes,
                "kept": report.kept,
                "trash_entries_removed": report.trash.entries_removed,
                "closed_backlog": closed_backlog,
                "closed_lap_floor_ms": u64::try_from(closed_lap_floor(closed_backlog).as_millis())
                    .unwrap_or(u64::MAX),
                "elapsed_ms": u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX),
            }),
        );
        let previous = self.checkout_retirement_progress();
        let shrinking = report.retired_clean + report.retired_forced + report.retired_archived + report.retired_operation_archived > 0
                || report.strip.directories_stripped > 0
                || report.idle_strip.strip.directories_stripped > 0
                || report.park.parked > 0
                || report.scratch.retired > 0
                || report.trash.entries_removed > 0
                // A live catch-up lane drains the trash meanwhile.
                || report.trash.skipped_for_catchup_lane
                || (report.trash.entries_pending == 0 && kept == 0);
        let progress = CheckoutRetirementProgress {
            trash_pending: report.trash.entries_pending,
            kept,
            stalled_runs: if shrinking {
                0
            } else {
                previous.stalled_runs.saturating_add(1)
            },
            reported_trash_entries: report.trash.reported.clone(),
            unrecognized_trash_entries: report.trash.unrecognized_names.clone(),
            retired_pins,
            stale_pending_trash_entries: report.trash.stale_pending.clone(),
            abandoned_operations_archived: previous
                .abandoned_operations_archived
                .saturating_add(report.retired_operation_archived),
            process_use_unavailable: report.process_use_unavailable
                || report.trash.process_use_unknown,
            trash_entries_in_use: report.trash.entries_in_use,
            trash_in_use_entries: report.trash.in_use_names.clone(),
            trash_oldest_entry_ms: report.trash.oldest_pending_created_ms,
            archive_denials_consecutive: self.archive_denial_backoff().consecutive,
            trash_growing_runs: next_trash_growing_runs(
                previous.trash_growing_runs,
                previous.trash_pending,
                report.trash.entries_pending,
            ),
            last_inspection_failure,
            strip: self.next_checkout_strip_progress(&previous.strip, &report),
        };
        if progress.strip.backlog.observed_at_ms > 0
            && let Some((host_state, _)) = crate::host_state::resolve_host_state_dir()
        {
            let backlog = &progress.strip.backlog;
            let today = progress.strip.days.last_key_value().map(|(_, day)| day);
            let byte_estimate: super::strip_idle::CheckoutByteEstimate =
                self.meta_json(super::strip_idle::IDLE_STRIP_ESTIMATE_KEY);
            crate::warn_unrecorded(
                "record checkout counts in the storage ledger",
                crate::storage_ledger::record_checkout_counts(
                    &host_state,
                    &self.main_root().to_string_lossy(),
                    crate::storage_ledger::CheckoutCounts {
                        folders: backlog.folders,
                        closed_folders: backlog.closed_folders,
                        closed_with_regenerable: backlog.closed_with_regenerable,
                        bytes_freed_by_strip: progress.strip.bytes_freed_total,
                        last_checkouts_stripped: progress.strip.last_checkouts_stripped,
                        last_directories_stripped: progress.strip.last_directories_stripped,
                        observed_at_ms: backlog.observed_at_ms,
                        worktree_root: byte_estimate.worktree_root,
                        open_checkouts: byte_estimate.open_checkouts,
                        sampled_checkouts: byte_estimate.sampled,
                        measured_checkout_bytes: byte_estimate.measured_bytes,
                        estimated_checkout_bytes: byte_estimate.estimated_bytes,
                        sessions_created_today: today.map_or(0, |day| day.sessions_created),
                        checkouts_retired_today: today.map_or(0, |day| day.checkouts_retired),
                    },
                ),
            );
        }
        crate::warn_unrecorded(
            "record checkout retirement progress",
            self.store_ref().meta_set(
                CHECKOUT_RETIREMENT_PROGRESS_KEY,
                &serde_json::to_string(&progress).unwrap_or_default(),
            ),
        );
        let busy = !report.lap_complete
            || !report.cleaned_lap_complete
            || report.trash.entries_pending > 0
            || report.strip.more_remaining
            || report.idle_strip.strip.more_remaining
            || report.park.more_remaining
            || report.scratch.more_remaining;
        let next = crate::clock::epoch_ms().saturating_add(if busy {
            RETIRE_BUSY_RECHECK_MS
        } else {
            RETIRE_IDLE_RECHECK_MS
        });
        crate::warn_unrecorded(
            "schedule the next checkout retirement run",
            self.store_ref()
                .meta_set(CHECKOUT_RETIREMENT_DUE_KEY, &next.to_string()),
        );
        Ok(report)
    }

    /// One retirement lap from its cursor until `deadline`: over closed
    /// sessions, or (`cleaned`) over sessions already recorded as cleaned
    /// whose checkout folder is still on disk. `Ok(true)` when the lap
    /// reached its end (the cursor wraps).
    fn retirement_lap(
        &mut self,
        run: &mut RetireRun,
        report: &mut CheckoutRetirementReport,
        cleaned: bool,
        deadline: Instant,
    ) -> Result<bool, BrokerOpError> {
        let _span = crate::phase_telemetry::span(if cleaned {
            "checkout_retirement_cleaned_lap"
        } else {
            "checkout_retirement_closed_lap"
        });
        let cursor_key = if cleaned {
            CHECKOUT_RETIREMENT_CLEANED_CURSOR_KEY
        } else {
            CHECKOUT_RETIREMENT_CURSOR_KEY
        };
        let mut complete = false;
        let mut stop = "deadline";
        self.discard_stale_keeps();
        if !crate::sandbox_context::current_process_sandboxed() {
            // A lap that can write has run: the stand-down is over, and
            // `broker status` knows when the last one ran.
            let now = crate::clock::epoch_ms();
            if self.checkout_retirement_sandboxed_at_ms().is_some() {
                crate::warn_unrecorded(
                    "clear the sandboxed retirement stand-down",
                    self.store_ref()
                        .meta_set(CHECKOUT_RETIREMENT_SANDBOXED_KEY, "0"),
                );
            }
            if now.saturating_sub(self.checkout_retirement_unsandboxed_lap_ms().unwrap_or(0))
                >= UNSANDBOXED_LAP_RECORD_GAP_MS
            {
                crate::warn_unrecorded(
                    "record the unsandboxed retirement lap",
                    self.store_ref()
                        .meta_set(CHECKOUT_RETIREMENT_UNSANDBOXED_LAP_KEY, &now.to_string()),
                );
            }
        }
        let superseded: std::collections::BTreeMap<i64, i64> =
            self.meta_json(CHECKOUT_RETIREMENT_SUPERSEDED_KEY);
        let mut newly_superseded = std::collections::BTreeMap::new();
        let mut listing = super::strip::PoolListing::default();
        let mut cursor = self
            .store_ref()
            .meta_get(cursor_key)
            .ok()
            .flatten()
            .and_then(|value| value.parse::<i64>().ok())
            .unwrap_or(0);
        'lap: loop {
            if Instant::now() >= deadline {
                break;
            }
            let page = if cleaned {
                self.store_ref()
                    .cleaned_spawned_sessions_after(cursor, RETIRE_PAGE)?
            } else {
                self.store_ref()
                    .closed_spawned_sessions_after(cursor, RETIRE_PAGE)?
            };
            if page.is_empty() {
                cursor = 0;
                complete = true;
                stop = "lap_complete";
                break;
            }
            for session in page {
                if Instant::now() >= deadline {
                    break 'lap;
                }
                let previous_cursor = cursor;
                cursor = session.id;
                // A row superseded at its path by the same row as last time:
                // no filesystem call, no judgement (0.8.123 re-judged 105 of
                // 112 every run). A new superseder, or none, judges again.
                let superseder = self
                    .store_ref()
                    .sessions_at_worktree_path(&session.worktree_path)
                    .ok()
                    .and_then(|rows| super::strip::superseder_of(&session, &rows));
                if superseder.is_some() && superseded.get(&session.id) == superseder.as_ref() {
                    crate::phase_telemetry::add(
                        "checkout_retirement_superseded_remembered",
                        std::time::Duration::ZERO,
                    );
                    continue;
                }
                // Existence from one listing per pool directory (entry
                // types, no call per row); a pool that cannot be listed is
                // asked per folder.
                let exists = match listing.exists(&session.worktree_path, deadline) {
                    Some(exists) => exists,
                    None => Path::new(&session.worktree_path).exists(),
                };
                if cleaned && !exists {
                    // The usual cleaned session: nothing left on disk.
                    continue;
                }
                // A retired checkout's tombstone is no checkout: for a
                // session still recorded as closed (its cleaned record was
                // lost) it reads as gone, so the reconciliation below runs.
                let tombstone = exists
                    && super::tombstone::is_checkout_tombstone(Path::new(&session.worktree_path));
                let exists = exists && (cleaned || !tombstone);
                // For a cleaned session it is neither a checkout nor
                // garbage: skipped, and removed once it has expired (its
                // archive is gone, or it never had one and is older than
                // `recovery_archive_days`).
                if tombstone && cleaned {
                    crate::phase_telemetry::add(
                        "checkout_retirement_tombstone_skipped",
                        std::time::Duration::ZERO,
                    );
                    let tombstone_path = Path::new(&session.worktree_path);
                    if (self.tombstone_expired(tombstone_path)
                        || self.tombstone_past_max_age(session.id, tombstone_path))
                        && super::tombstone::remove_checkout_tombstone(Path::new(
                            &session.worktree_path,
                        ))
                    {
                        crate::phase_telemetry::add(
                            "checkout_retirement_tombstone_expired",
                            std::time::Duration::ZERO,
                        );
                    }
                    continue;
                }
                if !exists {
                    // Moved into the trash but the cleaned record was
                    // lost: record it now. Any other missing checkout
                    // is the missing-checkout lane's, which proves the
                    // absence first.
                    if self.checkout_proven_trashed(session.id)
                        && self.record_trashed_session_cleaned(session.id)
                    {
                        report.reconciled_trashed += 1;
                        crate::phase_telemetry::add(
                            "checkout_retirement_reconciled_trashed",
                            std::time::Duration::ZERO,
                        );
                    }
                    continue;
                }
                if self.remembered_keep_holds(&session, crate::clock::epoch_ms()) {
                    report.keep_memo_skips += 1;
                    crate::phase_telemetry::add(
                        "checkout_retirement_keep_memo_skips",
                        std::time::Duration::ZERO,
                    );
                    continue;
                }
                report.examined += 1;
                if !cleaned {
                    report.closed_examined += 1;
                }
                let judged = Instant::now();
                let outcome = self.retire_closed_checkout(session.id, run)?;
                if !cleaned && outcome == RetireOutcome::Kept("inspection_failed") {
                    report.failed_inspection_ms = report.failed_inspection_ms.saturating_add(
                        u64::try_from(judged.elapsed().as_millis()).unwrap_or(u64::MAX),
                    );
                }
                if cleaned && outcome.retired() {
                    report.retired_cleaned_leftovers += 1;
                    crate::phase_telemetry::add(
                        "checkout_retirement_cleaned_leftover_retired",
                        std::time::Duration::ZERO,
                    );
                }
                match outcome {
                    RetireOutcome::RetiredClean => report.retired_clean += 1,
                    RetireOutcome::RetiredForced => report.retired_forced += 1,
                    RetireOutcome::RetiredArchived { bytes } => {
                        report.retired_archived += 1;
                        report.archive_bytes = report.archive_bytes.saturating_add(bytes);
                    }
                    RetireOutcome::RetiredOperationArchived { bytes } => {
                        report.retired_operation_archived += 1;
                        report.archive_bytes = report.archive_bytes.saturating_add(bytes);
                    }
                    RetireOutcome::Kept(code)
                        if code == "process_use_unknown"
                            || code == "volume_turn_unavailable"
                            || code == "volume_turn_error"
                            || code == "cut_short"
                            || code == "inspection_deferred"
                            || code == "sandboxed_context"
                            || (code == "archive_deferred" && report.examined > 1) =>
                    {
                        // Not a verdict about this checkout: the run
                        // could not look, has too little time left for
                        // its archive, cut it short with less than a full
                        // slice, or never had its volume's turn.
                        // The next run, due soon, starts with it. (An
                        // archive deferred as the run's first judgement
                        // is passed over instead, so a slow start can
                        // never wedge the lap. A missing volume turn is
                        // never passed over: passing over it would pass
                        // over every checkout after it too.)
                        *report.kept.entry(code.to_string()).or_default() += 1;
                        report.process_use_unavailable |= code == "process_use_unknown";
                        cursor = previous_cursor;
                        stop = code;
                        break 'lap;
                    }
                    RetireOutcome::Kept(code) => {
                        *report.kept.entry(code.to_string()).or_default() += 1;
                        if code == "leftover_superseded"
                            && let Some(superseder) = superseder
                        {
                            newly_superseded.insert(session.id, superseder);
                        }
                    }
                }
            }
        }
        if !newly_superseded.is_empty() {
            crate::warn_unrecorded(
                "remember superseded checkouts",
                self.update_meta_json(
                    CHECKOUT_RETIREMENT_SUPERSEDED_KEY,
                    |stored: &mut std::collections::BTreeMap<i64, i64>| {
                        stored.extend(newly_superseded.iter().map(|(id, by)| (*id, *by)));
                        while stored.len() > RETIRE_SUPERSEDED_MAX {
                            stored.pop_first();
                        }
                    },
                ),
            );
        }
        if !cleaned {
            report.closed_stop = stop;
            crate::phase_telemetry::add(
                match stop {
                    "lap_complete" => "checkout_retirement_closed_lap_stop_lap_complete",
                    "process_use_unknown" => {
                        "checkout_retirement_closed_lap_stop_process_use_unknown"
                    }
                    "archive_deferred" => "checkout_retirement_closed_lap_stop_archive_deferred",
                    "volume_turn_unavailable" => {
                        "checkout_retirement_closed_lap_stop_volume_turn_unavailable"
                    }
                    "volume_turn_error" => "checkout_retirement_closed_lap_stop_volume_turn_error",
                    "cut_short" => "checkout_retirement_closed_lap_stop_cut_short",
                    "inspection_deferred" => {
                        "checkout_retirement_closed_lap_stop_inspection_deferred"
                    }
                    _ => "checkout_retirement_closed_lap_stop_deadline",
                },
                std::time::Duration::ZERO,
            );
        }
        crate::warn_unrecorded(
            "advance the checkout retirement cursor",
            self.store_ref().meta_set(cursor_key, &cursor.to_string()),
        );
        Ok(complete)
    }

    /// Drain this repository's recorded trash entries until `deadline`, as
    /// the one host-wide deleter (the lock lives in the host state
    /// directory). The lock is waited for at most [`DELETER_LOCK_WAIT`]
    /// (a continuing catch-up lane releases it between slices); when it
    /// stays held or cannot be taken, this run deletes nothing: there is
    /// never a second deleter.
    pub(crate) fn drain_checkout_trash(
        &self,
        deadline: Instant,
    ) -> crate::checkout_trash::TrashDrainReport {
        let lock_path = self
            .storage_context()
            .host_state_dir
            .as_deref()
            .map(|dir| dir.join(crate::checkout_trash::DELETER_LOCK_FILE));
        self.drain_checkout_trash_with(
            lock_path.as_deref(),
            deadline,
            DrainOptions {
                lock_wait: DELETER_LOCK_WAIT,
                ..DrainOptions::default()
            },
        )
    }

    #[cfg(test)]
    pub(crate) fn drain_checkout_trash_with_lock(
        &self,
        lock_path: Option<&Path>,
        deadline: Instant,
    ) -> crate::checkout_trash::TrashDrainReport {
        self.drain_checkout_trash_with(lock_path, deadline, DrainOptions::default())
    }

    fn drain_checkout_trash_with(
        &self,
        lock_path: Option<&Path>,
        deadline: Instant,
        options: DrainOptions,
    ) -> crate::checkout_trash::TrashDrainReport {
        let mut rows = self.checkout_trash_rows();
        let pending = crate::checkout_trash::rows_awaiting_deletion(&rows);
        let Some(first) = rows.keys().next().cloned() else {
            return crate::checkout_trash::TrashDrainReport::default();
        };
        let wait_until = deadline.min(Instant::now() + options.lock_wait);
        let lock = lock_path.and_then(|path| {
            loop {
                match crate::checkout_trash::try_deleter_lock(path) {
                    Ok(Some(lock)) => break Some(lock),
                    Ok(None) if Instant::now() < wait_until => {
                        std::thread::sleep(DELETER_LOCK_POLL);
                    }
                    Ok(None) | Err(_) => break None,
                }
            }
        });
        let Some(_lock) = lock else {
            crate::phase_telemetry::add("checkout_trash_deleter_busy", std::time::Duration::ZERO);
            return crate::checkout_trash::TrashDrainReport {
                entries_pending: pending,
                oldest_pending_created_ms: crate::checkout_trash::TrashBacklog::of(&rows)
                    .oldest_created_ms,
                deleter_busy: true,
                ..crate::checkout_trash::TrashDrainReport::default()
            };
        };
        let before = rows.clone();
        let now_ms = crate::clock::epoch_ms();
        let backlog = self.checkout_trash_deletable_backlog(&rows);
        let need = crate::checkout_trash::DrainNeed::of(
            self.checkout_trash_below_headroom(&first),
            backlog.behind(now_ms),
        );
        let ceiling = crate::gc::unattended_pacing::explicit_unlink_limit(self.main_root());
        let threads = options.threads.max(1);
        let make_pacer = || {
            let pacer = crate::checkout_trash::DrainPacer::for_need(need, options.sample)
                .with_ceiling(ceiling)
                .with_share(threads);
            if options.yield_on_memory_critical {
                pacer.yielding_on_memory_critical()
            } else {
                pacer
            }
        };
        let drain_started = Instant::now();
        let mut report = if threads > 1 {
            let trash_dirs = rows.keys().cloned().collect::<Vec<_>>();
            crate::checkout_trash::drain_trash_parallel(
                &mut rows,
                deadline,
                make_pacer,
                threads,
                None,
                || crate::checkout_trash::trash_volumes_available(&trash_dirs),
            )
        } else {
            crate::checkout_trash::drain_trash_paced(&mut rows, deadline, &mut make_pacer())
        };
        // Entries recorded by another process during the drain are kept:
        // only what this run removed, forgot, confirmed or counted is
        // applied, atomically.
        let applied = self.update_meta_json(
            CHECKOUT_RETIREMENT_TRASH_ROWS_KEY,
            |current: &mut crate::checkout_trash::TrashRows| {
                crate::checkout_trash::apply_drain_rows(current, &before, &rows);
            },
        );
        crate::warn_unrecorded("record the checkout trash drain", applied);
        let after = self.checkout_trash_rows();
        report.entries_pending = crate::checkout_trash::rows_awaiting_deletion(&after);
        report.oldest_pending_created_ms =
            crate::checkout_trash::TrashBacklog::of(&after).oldest_created_ms;
        let elapsed_ms = u64::try_from(drain_started.elapsed().as_millis()).unwrap_or(u64::MAX);
        let pace = report
            .pace
            .unwrap_or(crate::checkout_trash::DeleterPace::Steady);
        let observed_rate = u64::try_from(report.unlinks)
            .unwrap_or(u64::MAX)
            .saturating_mul(1_000)
            .checked_div(elapsed_ms)
            .unwrap_or(0);
        let backlog_oldest_age_s = backlog.oldest_age_ms(now_ms).map(|age| age / 1_000);
        let final_pace = report
            .final_pace
            .map(crate::checkout_trash::DeleterPace::as_str);
        let oldest_pending_age_s = report
            .oldest_pending_created_ms
            .map(|created| now_ms.saturating_sub(created).max(0) / 1_000);
        let ceiling_applied = report.configured_ceiling.is_some_and(|ceiling| {
            pace.unlinks_per_second()
                .is_some_and(|uncapped| ceiling < uncapped)
        });
        if ceiling_applied {
            crate::phase_telemetry::add(
                "checkout_trash_configured_ceiling_applied",
                std::time::Duration::ZERO,
            );
        }
        crate::phase_telemetry::attach(
            "checkout_trash_drain",
            serde_json::json!({
                "backlog_entries": backlog.entries,
                "backlog_oldest_age_s": backlog_oldest_age_s,
                "need": need.as_str(),
                "initial_pace": pace.as_str(),
                "initial_unlinks_per_second": report.initial_unlinks_per_second,
                "configured_ceiling": report.configured_ceiling,
                "ceiling_applied": ceiling_applied,
                "final_pace": final_pace,
                "pace_changes": report.pace_changes,
                "entries_removed": report.entries_removed,
                "unlinks": report.unlinks,
                "bytes": report.bytes,
                "rebound": report.rebind.rebound,
                "rebind_refused": &report.rebind.refused,
                "elapsed_ms": elapsed_ms,
                "unlinks_per_second_observed": observed_rate,
                "passed_over": {
                    "in_use": report.entries_in_use,
                    "failed": report.failed.len(),
                    "unrecognized": report.unrecognized,
                },
                "budget_stopped": report.budget_stopped,
                "process_use_unknown": report.process_use_unknown,
                "end_reason": report.end_reason(),
                "threads": threads,
                "io_policy": crate::gc::current_io_policy(),
                "entries_pending": report.entries_pending,
                "oldest_pending_age_s": oldest_pending_age_s,
            }),
        );
        report
    }

    /// The backlog the deleter can work on: `rows` less the entries the last
    /// run passed over because a process still used them (they stay in the
    /// advice evidence, not in the pace or share decision).
    pub(crate) fn checkout_trash_deletable_backlog(
        &self,
        rows: &crate::checkout_trash::TrashRows,
    ) -> crate::checkout_trash::TrashBacklog {
        let in_use = self
            .checkout_retirement_progress()
            .trash_in_use_entries
            .into_iter()
            .collect::<std::collections::BTreeSet<_>>();
        crate::checkout_trash::TrashBacklog::deletable(rows, &in_use)
    }

    /// The continuing catch-up lane: while the trash is behind, drain it in
    /// slices of [`TRASH_CATCHUP_SLICE`] (the deleter lock held for one
    /// slice at most, then released for [`TRASH_CATCHUP_GAP`]) until it is
    /// no longer behind, `cap` is reached, a reading shows critical memory
    /// pressure (each slice also stops at once on one), or a slice makes no
    /// progress. Each slice is an ordinary paced drain: the single
    /// host-wide deleter, re-reading pressure every 2 s. One lane per host
    /// (`host_dir`'s [`TRASH_CATCHUP_LOCK_FILE`]). It holds no repository
    /// lock: the detached worker runs it after releasing its worker lock,
    /// so the next worker run (and its strip and retirement) starts as
    /// usual, and that run's drain takes the deleter lock between slices.
    #[cfg(test)]
    pub(crate) fn run_checkout_trash_catchup(
        &self,
        host_dir: Option<&Path>,
        cap: std::time::Duration,
        sample: fn() -> crate::checkout_trash::HostPressure,
    ) -> TrashCatchupReport {
        self.run_checkout_trash_catchup_lap(host_dir, cap, sample, false)
    }

    /// One catch-up lap, as described above; `until_empty` (the operator's
    /// `gc trash drain`) keeps draining while any entry is deletable, not
    /// only while the trash is behind.
    pub(crate) fn run_checkout_trash_catchup_lap(
        &self,
        host_dir: Option<&Path>,
        cap: std::time::Duration,
        sample: fn() -> crate::checkout_trash::HostPressure,
        until_empty: bool,
    ) -> TrashCatchupReport {
        let _span = crate::phase_telemetry::span("checkout_trash_catchup");
        let started = Instant::now();
        let end_at = started + cap;
        let mut report = TrashCatchupReport::new();
        // A retirement run probes the lane lock to see whether a lane is
        // live; a lane starting at that instant waits the probe out.
        let lane_lock = host_dir.and_then(|dir| {
            let path = dir.join(TRASH_CATCHUP_LOCK_FILE);
            let wait_until = Instant::now() + TRASH_CATCHUP_LANE_LOCK_WAIT;
            loop {
                match crate::checkout_trash::try_catchup_lane_lock(&path, self.main_root()) {
                    Ok(Some(lock)) => break Some(lock),
                    Ok(None) if Instant::now() < wait_until => {
                        std::thread::sleep(DELETER_LOCK_POLL);
                    }
                    Ok(None) | Err(_) => break None,
                }
            }
        });
        let (Some(dir), Some(_lane_lock)) = (host_dir, lane_lock) else {
            report.end = TrashCatchupEnd::LaneBusy;
            report.lane_held_by_own_repository =
                host_dir.is_some_and(|dir| self.checkout_trash_catchup_own_lane_live(dir));
            report.elapsed = started.elapsed();
            crate::phase_telemetry::add(
                "checkout_trash_catchup_end_lane_busy",
                std::time::Duration::ZERO,
            );
            return report;
        };
        self.clear_own_catchup_lane_waiter(dir);
        let deleter_lock = dir.join(crate::checkout_trash::DELETER_LOCK_FILE);
        let mut busy_since: Option<Instant> = None;
        // Foreground-first I/O: the disk policy this process had when the
        // lap began, and whether it has dropped to the throttle for
        // foreground work on a trash volume.
        let base_io_policy = crate::gc::current_io_policy();
        let mut io_yielding = false;
        report.end = loop {
            let now = Instant::now();
            if now >= end_at {
                break TrashCatchupEnd::Cap;
            }
            let rows = self.checkout_trash_rows();
            let foreground_active = crate::foreground_io::active_on(&trash_row_devices(&rows));
            if foreground_active {
                crate::phase_telemetry::add(
                    "checkout_trash_catchup_yielded_to_foreground",
                    std::time::Duration::ZERO,
                );
            }
            if let Some(target) =
                crate::gc::trash_deleter_io_switch(base_io_policy, io_yielding, foreground_active)
                && crate::gc::set_trash_deleter_io_yield(target)
            {
                io_yielding = target;
            }
            let deletable = self.checkout_trash_deletable_backlog(&rows);
            let done = if until_empty {
                deletable.entries == 0
            } else {
                !deletable.behind(crate::clock::epoch_ms())
            };
            if done {
                break TrashCatchupEnd::CaughtUp;
            }
            if sample().memory_critical {
                break TrashCatchupEnd::Pressure;
            }
            let slice_started = Instant::now();
            report.first_slice_at.get_or_insert(slice_started);
            let drained = self.drain_checkout_trash_with(
                Some(&deleter_lock),
                (slice_started + TRASH_CATCHUP_SLICE).min(end_at),
                DrainOptions {
                    lock_wait: std::time::Duration::ZERO,
                    yield_on_memory_critical: true,
                    sample,
                    threads: crate::checkout_trash::TRASH_CATCHUP_THREADS,
                },
            );
            if drained.deleter_busy {
                report.busy_retries = report.busy_retries.saturating_add(1);
                let since = *busy_since.get_or_insert(slice_started);
                if since.elapsed() >= TRASH_CATCHUP_BUSY_MAX {
                    break TrashCatchupEnd::DeleterBusy;
                }
                std::thread::sleep(
                    TRASH_CATCHUP_GAP.min(end_at.saturating_duration_since(Instant::now())),
                );
                continue;
            }
            busy_since = None;
            report.slices = report.slices.saturating_add(1);
            report.drain_time += slice_started.elapsed();
            report.entries_removed = report
                .entries_removed
                .saturating_add(drained.entries_removed);
            report.unlinks = report.unlinks.saturating_add(drained.unlinks);
            report.bytes = report.bytes.saturating_add(drained.bytes);
            report.rebind.merge(&drained.rebind);
            if drained.yielded_to_pressure {
                break TrashCatchupEnd::Pressure;
            }
            // A slice that only rebound rows made progress: the next slice
            // deletes them from the stored rows.
            if drained.entries_removed == 0
                && drained.rebind.rebound == 0
                && !drained.budget_stopped
            {
                break TrashCatchupEnd::NoProgress;
            }
            // Let a retirement drain (this repository's next run, or
            // another repository's) take the deleter lock; leave the disk to
            // foreground work for longer.
            let gap = if foreground_active {
                TRASH_CATCHUP_FOREGROUND_GAP
            } else {
                TRASH_CATCHUP_GAP
            };
            std::thread::sleep(gap.min(end_at.saturating_duration_since(Instant::now())));
        };
        if io_yielding && crate::gc::set_trash_deleter_io_yield(false) {
            crate::phase_telemetry::add(
                "checkout_trash_catchup_io_restored",
                std::time::Duration::ZERO,
            );
        }
        report.elapsed = started.elapsed();
        crate::phase_telemetry::add(
            match report.end {
                TrashCatchupEnd::CaughtUp => "checkout_trash_catchup_end_caught_up",
                TrashCatchupEnd::Cap => "checkout_trash_catchup_end_cap",
                TrashCatchupEnd::Pressure => "checkout_trash_catchup_end_pressure",
                TrashCatchupEnd::NoProgress => "checkout_trash_catchup_end_no_progress",
                TrashCatchupEnd::DeleterBusy => "checkout_trash_catchup_end_deleter_busy",
                TrashCatchupEnd::LaneBusy => "checkout_trash_catchup_end_lane_busy",
            },
            std::time::Duration::ZERO,
        );
        report
    }

    /// Catch-up laps back to back: a lap that ends at its cap (`lap_max`)
    /// is followed at once by the next, at most `max_laps` laps and `total`
    /// wall time in all, so no gap opens until the next worker. Any other
    /// end (caught up, pressure, no progress, busy) stops.
    pub(crate) fn run_checkout_trash_catchup_laps(
        &self,
        host_dir: Option<&Path>,
        bounds: TrashCatchupBounds,
        sample: fn() -> crate::checkout_trash::HostPressure,
    ) -> Vec<TrashCatchupReport> {
        let started = Instant::now();
        let mut laps: Vec<TrashCatchupReport> = Vec::new();
        loop {
            let remaining = bounds.total.saturating_sub(started.elapsed());
            let lap = self.run_checkout_trash_catchup_lap(
                host_dir,
                remaining.min(bounds.lap_max),
                sample,
                bounds.until_empty,
            );
            let time_left = !bounds.total.saturating_sub(started.elapsed()).is_zero();
            let drained_laps = laps
                .iter()
                .filter(|lap| lap.end != TrashCatchupEnd::LaneBusy)
                .count();
            let mut wait = None;
            let mut again = false;
            if lap.end == TrashCatchupEnd::Cap && drained_laps + 1 < bounds.max_laps && time_left {
                // Another repository waiting for the lane gets it now
                // rather than after a further lap.
                if host_dir.is_some_and(|dir| self.another_repository_waits_for_catchup_lane(dir)) {
                    crate::phase_telemetry::add(
                        "checkout_trash_catchup_yielded_to_waiter",
                        std::time::Duration::ZERO,
                    );
                } else {
                    again = true;
                    crate::phase_telemetry::add(
                        "checkout_trash_catchup_next_lap",
                        std::time::Duration::ZERO,
                    );
                }
            } else if lap.end == TrashCatchupEnd::LaneBusy
                && !lap.lane_held_by_own_repository
                && time_left
                && let (Some(retry), Some(dir)) = (bounds.lane_retry, host_dir)
            {
                // Held by anything but this repository's own lane (another
                // repository's lane, or a holder line naming no repository):
                // wait for a turn within the bound, and say so, so a lane
                // holder hands over between laps.
                self.note_catchup_lane_waiter(dir);
                crate::phase_telemetry::add(
                    "checkout_trash_catchup_lane_retry",
                    std::time::Duration::ZERO,
                );
                wait = Some(retry.min(bounds.total.saturating_sub(started.elapsed())));
                again = true;
            }
            laps.push(lap);
            if !again {
                break;
            }
            if let Some(wait) = wait {
                std::thread::sleep(wait);
            }
        }
        laps
    }

    /// The body of the worker's catch-up lane process: its laps, then
    /// `checkout_trash_catchup` on this process's metric row, with the
    /// delay from `worker_started_ms` (the starting worker's start, epoch
    /// ms) to the first slice and the disk I/O policy the process set.
    pub(crate) fn run_checkout_trash_catchup_process(
        &self,
        host_dir: Option<&Path>,
        worker_started_ms: Option<i64>,
        io_policy: &'static str,
        sample: fn() -> crate::checkout_trash::HostPressure,
    ) -> Vec<TrashCatchupReport> {
        let process_started = Instant::now();
        // One lane process per repository, holding or waiting: a second one
        // (another worker run while the first still waits for another
        // repository's lane) ends at once.
        let repository_lock = host_dir.map(|dir| {
            crate::checkout_trash::try_catchup_lane_lock(
                &self.checkout_trash_repository_lane_lock_path(dir),
                self.main_root(),
            )
        });
        let _repository_lock = match repository_lock {
            Some(Ok(Some(lock))) => Some(lock),
            Some(Ok(None)) => {
                crate::phase_telemetry::add(
                    "checkout_trash_catchup_repository_lane_present",
                    std::time::Duration::ZERO,
                );
                return Vec::new();
            }
            Some(Err(_)) | None => None,
        };
        let laps =
            self.run_checkout_trash_catchup_laps(host_dir, TrashCatchupBounds::worker(), sample);
        let sum = |pick: fn(&TrashCatchupReport) -> u64| {
            laps.iter().map(pick).fold(0_u64, u64::saturating_add)
        };
        let drain_time = laps
            .iter()
            .map(|lap| lap.drain_time)
            .fold(std::time::Duration::ZERO, |total, time| {
                total.saturating_add(time)
            });
        let unlinks = sum(|lap| lap.unlinks as u64);
        let files_per_second = if drain_time.as_secs_f64() > 0.0 {
            (unlinks as f64 / drain_time.as_secs_f64()).round() as u64
        } else {
            0
        };
        let wall = process_started.elapsed().as_secs_f64();
        let drain_share_pct = if wall > 0.0 {
            (crate::checkout_trash::drain_time_this_process().as_secs_f64() * 100.0 / wall).round()
                as u64
        } else {
            0
        };
        let now = crate::clock::epoch_ms();
        let start_delay_ms = laps
            .iter()
            .find_map(|lap| lap.first_slice_at)
            .zip(worker_started_ms)
            .map(|(first, started)| {
                let first_ms = now
                    .saturating_sub(i64::try_from(first.elapsed().as_millis()).unwrap_or(i64::MAX));
                first_ms.saturating_sub(started).max(0)
            });
        // When this process started, relative to the worker that started it:
        // set whenever the worker's start reached the lane, even when no
        // slice ran (then `catchup_start_delay_ms` is null).
        let started_after_worker_ms = worker_started_ms.map(|started| {
            now.saturating_sub(
                i64::try_from(process_started.elapsed().as_millis()).unwrap_or(i64::MAX),
            )
            .saturating_sub(started)
            .max(0)
        });
        if laps
            .iter()
            .filter(|lap| lap.end != TrashCatchupEnd::LaneBusy)
            .count()
            > 1
        {
            crate::phase_telemetry::add(
                "checkout_trash_catchup_back_to_back",
                std::time::Duration::ZERO,
            );
        }
        // The lane is its own process: its unlinks are not in the worker's
        // pacer summary. Tell the paced pass that trash work is going on.
        if crate::gc::pass_pacing::trash_lane_left_activity(
            unlinks as usize,
            sum(|lap| lap.entries_removed as u64) as usize,
            laps.last()
                .is_some_and(|lap| lap.end == TrashCatchupEnd::Cap),
        ) {
            record_unattended_work_signal_in(self.store_ref());
        }
        crate::phase_telemetry::attach(
            "checkout_trash_catchup",
            serde_json::json!({
                "end_reason": laps.last().map_or("none", |lap| lap.end.as_str()),
                "io_policy": io_policy,
                "catchup_start_delay_ms": start_delay_ms,
                "lane_started_after_worker_ms": started_after_worker_ms,
                "laps": laps.len(),
                "slices": sum(|lap| u64::from(lap.slices)),
                "entries_removed": sum(|lap| lap.entries_removed as u64),
                "unlinks": unlinks,
                "bytes": sum(|lap| lap.bytes),
                "drain_ms": u64::try_from(drain_time.as_millis()).unwrap_or(u64::MAX),
                "elapsed_ms": u64::try_from(process_started.elapsed().as_millis())
                    .unwrap_or(u64::MAX),
                "files_per_second_observed": files_per_second,
                "busy_retries": sum(|lap| u64::from(lap.busy_retries)),
                "drain_share_pct": drain_share_pct,
            }),
        );
        laps
    }

    /// Remove idle, old per-repository lane lock files from `host_dir`, at
    /// most hourly (see [`crate::checkout_trash::reap_idle_lane_locks`]).
    /// Span `checkout_lane_lock_reap`; attachment `checkout_lane_lock_reap`
    /// (`removed`, `held`, `young`, `deferred`); counters
    /// `checkout_lane_lock_reap_removed`, `_held`, `_young`, `_deferred` (one
    /// occurrence per pass that saw any) and `_not_due`.
    fn reap_idle_lane_locks_if_due(&self, host_dir: Option<&Path>) {
        let Some(host_dir) = host_dir else {
            return;
        };
        let now_ms = crate::clock::epoch_ms();
        let last_ms: Option<i64> = self
            .store_ref()
            .meta_get(CHECKOUT_LANE_LOCK_REAPED_AT_KEY)
            .ok()
            .flatten()
            .and_then(|value| value.parse().ok());
        if !lane_lock_reap_due(last_ms, now_ms) {
            crate::phase_telemetry::add(
                "checkout_lane_lock_reap_not_due",
                std::time::Duration::ZERO,
            );
            return;
        }
        let _span = crate::phase_telemetry::span("checkout_lane_lock_reap");
        crate::warn_unrecorded(
            "record when idle lane lock files were reaped",
            self.store_ref()
                .meta_set(CHECKOUT_LANE_LOCK_REAPED_AT_KEY, &now_ms.to_string()),
        );
        let reap = crate::checkout_trash::reap_idle_lane_locks(
            host_dir,
            std::time::SystemTime::now(),
            LANE_LOCK_REAP_MIN_AGE,
            LANE_LOCK_REAP_MAX_ATTEMPTS,
        );
        for (name, count) in [
            ("checkout_lane_lock_reap_removed", reap.removed),
            ("checkout_lane_lock_reap_held", reap.held),
            ("checkout_lane_lock_reap_young", reap.young),
            ("checkout_lane_lock_reap_deferred", reap.deferred),
        ] {
            if count > 0 {
                crate::phase_telemetry::add(name, std::time::Duration::ZERO);
            }
        }
        crate::phase_telemetry::attach(
            "checkout_lane_lock_reap",
            serde_json::to_value(reap).unwrap_or_default(),
        );
    }

    /// This repository's lane-process lock in `host_dir`: held for the whole
    /// life of its catch-up lane process, holding the host lane or waiting
    /// for it, so a worker never starts a second one.
    fn checkout_trash_repository_lane_lock_path(&self, host_dir: &Path) -> PathBuf {
        use sha2::{Digest, Sha256};
        let root = std::fs::canonicalize(self.main_root())
            .unwrap_or_else(|_| self.main_root().to_path_buf());
        let digest = Sha256::digest(root.as_os_str().as_encoded_bytes());
        let key = digest[..8]
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect::<String>();
        host_dir.join(format!("checkout-trash-catchup-{key}.lock"))
    }

    /// Whether a catch-up lane process of this repository is alive (holding
    /// the host lane or waiting for it): its lane-process lock is held. The
    /// probe takes the lock for an instant without writing anything; a line
    /// left by a lane that died is ignored while the lock is free.
    pub(crate) fn checkout_trash_lane_process_present(&self, host_dir: &Path) -> bool {
        matches!(
            crate::checkout_trash::probe_catchup_lane_lock(
                &self.checkout_trash_repository_lane_lock_path(host_dir)
            ),
            crate::checkout_trash::CatchupLaneProbe::Held(_)
        )
    }

    /// Whether the worker should start a catch-up lane process for this
    /// repository (the environment gates aside): an entry the deleter can
    /// delete (not only unconfirmed, failing or in-use ones), and no lane
    /// process of this repository alive, holding or waiting.
    pub(crate) fn checkout_trash_catchup_needed(&self, host_dir: Option<&Path>) -> bool {
        let rows = self.checkout_trash_rows();
        if rows.is_empty() || self.checkout_trash_deletable_backlog(&rows).entries == 0 {
            return false;
        }
        !host_dir.is_some_and(|dir| {
            self.checkout_trash_lane_process_present(dir)
                || self.checkout_trash_catchup_lane_state(dir) == CatchupLaneState::ThisRepository
        })
    }

    /// Whose catch-up lane, if any, is live on this host, read from the
    /// lane lock's holder line without taking the lock (a lane empties the
    /// line when it lets go): a line naming a live process is a live lane,
    /// this repository's when it names this repository. A line naming no
    /// repository counts as another's.
    pub(crate) fn checkout_trash_catchup_lane_state(&self, host_dir: &Path) -> CatchupLaneState {
        match crate::checkout_trash::probe_catchup_lane_lock(
            &host_dir.join(TRASH_CATCHUP_LOCK_FILE),
        ) {
            crate::checkout_trash::CatchupLaneProbe::Free => CatchupLaneState::Free,
            crate::checkout_trash::CatchupLaneProbe::Held(holder) => {
                if holder
                    .and_then(|holder| holder.repository)
                    .is_some_and(|repository| self.is_this_repository(&repository))
                {
                    CatchupLaneState::ThisRepository
                } else {
                    CatchupLaneState::OtherRepository
                }
            }
        }
    }

    /// The host lane is held by this repository's own live lane, as a
    /// lane that could not take it judges before giving up: held, naming
    /// this repository and a live process other than this one, on two
    /// probes [`TRASH_CATCHUP_OWN_RECHECK`] apart, so neither a probe's
    /// momentary take nor a line left by a dead lane passes.
    fn checkout_trash_catchup_own_lane_live(&self, host_dir: &Path) -> bool {
        let path = host_dir.join(TRASH_CATCHUP_LOCK_FILE);
        let own_live = || match crate::checkout_trash::probe_catchup_lane_lock(&path) {
            crate::checkout_trash::CatchupLaneProbe::Held(Some(holder)) => {
                holder.alive()
                    && holder.pid != i64::from(std::process::id())
                    && holder
                        .repository
                        .as_deref()
                        .is_some_and(|repository| self.is_this_repository(repository))
            }
            _ => false,
        };
        own_live() && {
            std::thread::sleep(TRASH_CATCHUP_OWN_RECHECK);
            own_live()
        }
    }

    fn is_this_repository(&self, path: &Path) -> bool {
        let root = self.main_root();
        path == root
            || std::fs::canonicalize(path)
                .ok()
                .zip(std::fs::canonicalize(root).ok())
                .is_some_and(|(path, root)| path == root)
    }

    /// Record that this repository's lane waits for the host lane
    /// ([`TRASH_CATCHUP_WAITER_FILE`]); the holder hands over between laps.
    fn note_catchup_lane_waiter(&self, host_dir: &Path) {
        crate::warn_unrecorded(
            "note a waiting checkout trash catch-up lane",
            std::fs::write(
                host_dir.join(TRASH_CATCHUP_WAITER_FILE),
                format!("repository {}\n", self.main_root().display()),
            ),
        );
    }

    /// Whether a lane of another repository noted, within
    /// [`TRASH_CATCHUP_WAITER_FRESH`], that it waits for the host lane.
    fn another_repository_waits_for_catchup_lane(&self, host_dir: &Path) -> bool {
        let path = host_dir.join(TRASH_CATCHUP_WAITER_FILE);
        let fresh = std::fs::metadata(&path)
            .and_then(|metadata| metadata.modified())
            .ok()
            .and_then(|modified| modified.elapsed().ok())
            .is_some_and(|age| age <= TRASH_CATCHUP_WAITER_FRESH);
        fresh
            && std::fs::read_to_string(&path)
                .ok()
                .and_then(|text| {
                    text.lines()
                        .find_map(|line| line.strip_prefix("repository ").map(PathBuf::from))
                })
                .is_some_and(|waiter| !self.is_this_repository(&waiter))
    }

    /// Forget this repository's waiter note once its lane runs.
    fn clear_own_catchup_lane_waiter(&self, host_dir: &Path) {
        let path = host_dir.join(TRASH_CATCHUP_WAITER_FILE);
        let own = std::fs::read_to_string(&path).ok().is_some_and(|text| {
            text.lines()
                .find_map(|line| line.strip_prefix("repository ").map(PathBuf::from))
                .is_some_and(|waiter| self.is_this_repository(&waiter))
        });
        if own {
            crate::warn_unrecorded(
                "forget this repository's checkout trash catch-up waiter note",
                std::fs::remove_file(path),
            );
        }
    }

    /// The retirement run's drain: skipped (and counted) while a catch-up
    /// lane is live on this host, which drains this trash anyway and would
    /// only make the run wait for the deleter lock; otherwise the ordinary
    /// drain, waiting for that lock at most `DELETER_LOCK_WAIT`.
    fn retirement_trash_drain(
        &self,
        host_dir: Option<&Path>,
        deadline: Instant,
    ) -> crate::checkout_trash::TrashDrainReport {
        // Only this repository's own lane stands in for its drain: another
        // repository's lane does not touch this trash, so the drain takes
        // its turns on the deleter lock as before.
        if host_dir.is_some_and(|dir| {
            self.checkout_trash_catchup_lane_state(dir) == CatchupLaneState::ThisRepository
        }) {
            crate::phase_telemetry::add(
                "checkout_trash_retirement_drain_skipped",
                std::time::Duration::ZERO,
            );
            let rows = self.checkout_trash_rows();
            return crate::checkout_trash::TrashDrainReport {
                entries_pending: rows.values().map(std::collections::BTreeMap::len).sum(),
                oldest_pending_created_ms: crate::checkout_trash::TrashBacklog::of(&rows)
                    .oldest_created_ms,
                skipped_for_catchup_lane: true,
                ..crate::checkout_trash::TrashDrainReport::default()
            };
        }
        let lock_path = host_dir.map(|dir| dir.join(crate::checkout_trash::DELETER_LOCK_FILE));
        self.drain_checkout_trash_with(
            lock_path.as_deref(),
            deadline,
            DrainOptions {
                lock_wait: DELETER_LOCK_WAIT,
                ..DrainOptions::default()
            },
        )
    }

    /// Whether the volume holding `trash` is below the artifact-sweep
    /// headroom (bytes or inodes): the deleter then runs unpaced.
    fn checkout_trash_below_headroom(&self, trash: &Path) -> bool {
        let required = crate::load_retention_policy(self.main_root())
            .map(|policy| policy.artifact_sweep_headroom_bytes)
            .unwrap_or(0)
            .max(crate::disk_headroom::DEFAULT_GATE_HEADROOM_BYTES);
        let headroom =
            crate::disk_headroom::available_headroom_at_or_above_for(self.main_root(), trash);
        crate::disk_headroom::sweep_urgency_with_inodes(
            headroom.map(|value| value.bytes),
            required,
            headroom.and_then(|value| value.inodes),
            crate::disk_headroom::MIN_GATE_HEADROOM_INODES,
        ) == crate::disk_headroom::SweepUrgency::Pressured
    }

    /// Recreate the checkout of a session whose checkout was retired, at its
    /// recorded `path`, so `start --reuse` can go on there: from its recovery
    /// archive, or from the session branch when there is proven to be none.
    /// `Ok(false)` when no retired session names `path`. When it cannot be
    /// told whether an archive holds leftovers of that session, nothing
    /// changes and the error says what to do; a restore that fails puts the
    /// tombstone back.
    pub(crate) fn recreate_retired_checkout(&self, path: &Path) -> Result<bool, BrokerOpError> {
        let Some(session) = self
            .store_ref()
            .latest_session_for_worktree_any_state(&path.to_string_lossy())?
        else {
            return Ok(false);
        };
        // A parked session is open: its checkout comes back from its pushed
        // branch (see `park`), not from a retirement archive.
        if session.cleanup_state == crate::SessionCleanupState::Open
            && self.parked_checkout(session.id).is_some()
        {
            return self
                .restore_parked_checkout(session.id)
                .map(|restored| restored.is_some());
        }
        let refuse = |reason: String| BrokerOpError::DirtyWorktree {
            id: session.id,
            reason,
        };
        // A restore that neither completed nor cleaned up after itself:
        // nothing is adopted or recreated at the path until it is resolved.
        if crate::cleanup_resolve::restore_incomplete(path) {
            return Err(refuse(restore_incomplete_reason(path)));
        }
        if session.cleanup_state != crate::SessionCleanupState::Cleaned
            || session.origin != crate::SessionOrigin::Spawned
        {
            return Ok(false);
        }
        let retry = super::tombstone::restore_command(path);
        let tombstone = super::tombstone::read_checkout_tombstone(path).map_err(|error| {
            refuse(format!(
                "cannot read what is at {} ({error}); nothing was changed: once it is readable, run `{retry}` again",
                path.display()
            ))
        })?;
        // What a command killed while it removed or wrote the tombstone left:
        // nothing but an empty directory (or an empty note).
        let leftover = tombstone.is_none() && super::tombstone::is_tombstone_leftover(path);
        if tombstone.is_none() && path.exists() && !leftover {
            return Ok(false);
        }
        let Some(_claim) = self.try_claim_worktree_lifecycle("retire")? else {
            return Err(refuse(
                "another checkout lifecycle operation is running; retry in a moment".into(),
            ));
        };
        let branch_exists = || {
            self.repo_handle()
                .resolve_ref(&format!("refs/heads/{}", session.branch))
                .is_some()
        };
        // Which archive, before anything changes: the tombstone may be the
        // only thing that names it.
        let named = tombstone
            .as_deref()
            .and_then(super::tombstone::note_archive);
        let archive = match self.lookup_recovery_archive(session.id, named.as_deref()) {
            ArchiveLookup::Found(archive) => Some(archive),
            ArchiveLookup::NoneProven => None,
            ArchiveLookup::Unknown(unknown) => {
                crate::phase_telemetry::add(
                    "checkout_restore_refused_archive_unknown",
                    std::time::Duration::ZERO,
                );
                let committed = if branch_exists() {
                    format!(
                        "For the committed work alone, meanwhile: `git worktree add --detach <new path> {}`",
                        session.branch
                    )
                } else {
                    format!(
                        "Its branch {} is not there: its commits may be in that archive too",
                        session.branch
                    )
                };
                return Err(refuse(format!(
                    "cannot tell whether a recovery archive holds uncommitted work of this session: {}; nothing was changed. {}, then run `{retry}` again. {committed}",
                    unknown.reason, unknown.next
                )));
            }
        };
        let snapshot_exists = archive.is_none()
            && self
                .repo_handle()
                .resolve_ref(&super::snapshot::snapshot_ref(session.id))
                .is_some();
        if archive.is_none() && !snapshot_exists && !branch_exists() {
            return Err(refuse(format!(
                "the checkout was retired and its branch {} no longer exists",
                session.branch
            )));
        }
        // A leftover has no note to put back if the restore fails.
        if leftover && !super::tombstone::remove_tombstone_leftover(path) {
            return Err(refuse(format!(
                "cannot remove the empty directory at {} to restore the checkout there",
                path.display()
            )));
        }
        // The tombstone goes now, under the claim, so the checkout comes back
        // at the same path (Git's registration was removed when it was
        // retired).
        if let Some(note) = tombstone.as_deref()
            && !super::tombstone::remove_checkout_tombstone_holding(path, note)
        {
            return Err(refuse(format!(
                "cannot remove the tombstone at {} to restore the checkout there",
                path.display()
            )));
        }
        let restored = match archive.as_deref() {
            Some(archive) => self.restore_retired_checkout(&session, archive, path),
            None if snapshot_exists => self.recreate_checkout_from_snapshot(&session, path),
            None => self.recreate_checkout_from_branch(&session, path),
        };
        // Nothing came back: the tombstone goes back, as it was.
        restored.map(|()| true).map_err(|reason| {
            let Some(note) = tombstone.as_deref() else {
                return refuse(reason);
            };
            match super::tombstone::write_tombstone_note(path, note) {
                Ok(()) => refuse(reason),
                Err(error) => {
                    crate::phase_telemetry::add(
                        "checkout_restore_tombstone_lost",
                        std::time::Duration::ZERO,
                    );
                    refuse(format!(
                        "{reason}; the tombstone at {} could not be put back ({error}); it said:\n{note}",
                        path.display()
                    ))
                }
            }
        })
    }

    /// Bring a checkout retired with a recovery archive back from it: the
    /// same commits, staged and unstaged changes, untracked and protected
    /// ignored files, each checked against the manifest. A failed restore
    /// removes the partial checkout and keeps the archive.
    fn restore_retired_checkout(
        &self,
        session: &Session,
        archive: &Path,
        path: &Path,
    ) -> Result<(), String> {
        let started = std::time::Instant::now();
        let restored = crate::cleanup_resolve::restore_recovery_archive(
            self.main_root(),
            archive,
            path,
            &session.branch,
        )
        .map_err(|reason| {
            format!(
                "the checkout was retired with a recovery archive and restoring it failed ({reason}); the archive is kept: restore it as {} describes",
                archive.join("README.md").display()
            )
        })?;
        crate::phase_telemetry::add("checkout_retirement_restored_for_reuse", started.elapsed());
        // Regenerable directories are never archived: the restored
        // checkout's preparation reads stale, with the same loud notice and
        // next action as an idle strip.
        let next_action = self.flag_restored_dependencies(path, session.id);
        LAST_CHECKOUT_RESTORE.with(|cell| {
            let mut report = CheckoutRestored::new(path, archive, &session.branch, &restored);
            report.next_action = next_action;
            *cell.borrow_mut() = Some(report);
        });
        crate::phase_telemetry::attach(
            "checkout_restore",
            serde_json::json!({
                "session_id": session.id,
                "head": restored.head,
                "bundle_used": restored.bundle_used,
                "branch_recreated": restored.branch_recreated,
                "staged_patch_bytes": restored.staged_patch_bytes,
                "unstaged_patch_bytes": restored.unstaged_patch_bytes,
                "untracked_files": restored.untracked_files,
                "ignored_files": restored.ignored_files,
                "detached_branch_tip": restored.detached_branch_tip,
            }),
        );
        Ok(())
    }

    /// Whether the snapshot's HEAD commit is missing from the session
    /// branch (a detached HEAD with local commits, or a branch force-moved
    /// away from it), or, with the branch gone, from the default branch: the
    /// work is then in H alone, which only the snapshot keeps in view.
    pub(super) fn snapshot_head_off_branch(
        &self,
        session: &Session,
        snapshot: &super::snapshot::Snapshot,
    ) -> bool {
        if snapshot.unborn {
            return false;
        }
        let repo = self.repo_handle();
        let branch_ref = format!("refs/heads/{}", session.branch);
        let contained = |reference: &str| {
            repo.is_ancestor_checked(&snapshot.head, reference)
                .unwrap_or(false)
        };
        if repo.resolve_ref(&branch_ref).is_some() {
            return !contained(&branch_ref);
        }
        match self.default_branch_tip() {
            Ok((_, local_ref, _)) => !contained(&local_ref),
            Err(_) => true,
        }
    }

    /// Bring a checkout retired after a snapshot back: the session branch
    /// (or, when it is gone, the snapshot's HEAD) checked out at `path`,
    /// then `git stash apply --index` of the snapshot's working-tree commit,
    /// verified against the recorded `working_tree_hash` when the base did
    /// not move. A restore that conflicts or does not verify leaves the
    /// checkout as it is, reports why in the reuse output, and keeps the
    /// snapshot ref; the archive restore keeps priority for sessions retired
    /// before snapshots.
    pub(super) fn recreate_checkout_from_snapshot(
        &self,
        session: &Session,
        path: &Path,
    ) -> Result<(), String> {
        let started = std::time::Instant::now();
        let snapshot_ref = super::snapshot::snapshot_ref(session.id);
        let branch_ref = format!("refs/heads/{}", session.branch);
        let branch_exists = self.repo_handle().resolve_ref(&branch_ref).is_some();
        let recorded = super::snapshot::snapshot_head_of(self.main_root(), session.id);
        let off_branch = branch_exists
            && recorded.as_ref().is_some_and(|(head, unborn)| {
                !*unborn
                    && !self
                        .repo_handle()
                        .is_ancestor_checked(head, &branch_ref)
                        .unwrap_or(false)
            });
        let branch_recreated = !branch_exists;
        // The new branch (or detached HEAD) the saved commits sit on when the
        // session branch does not contain them.
        let mut restored_branch = None;
        if branch_recreated || off_branch {
            let (head, _) = recorded
                .clone()
                .ok_or("the snapshot names no HEAD to recreate the checkout at")?;
            let mut args = vec!["worktree".to_string(), "add".to_string()];
            if branch_recreated {
                args.extend(["-b".into(), session.branch.clone()]);
            } else {
                let name = format!("{}-restored", session.branch);
                if self
                    .repo_handle()
                    .resolve_ref(&format!("refs/heads/{name}"))
                    .is_none()
                {
                    args.extend(["-b".into(), name.clone()]);
                    restored_branch = Some(name);
                } else {
                    args.push("--detach".into());
                }
            }
            let mut command = crate::git::git_command();
            command
                .args(&args)
                .arg(path)
                .arg(&head)
                .current_dir(self.main_root());
            match crate::bounded_output::output_limited(
                &mut command,
                crate::git::git_timeout(),
                1024 * 1024,
            ) {
                Ok(crate::bounded_output::LimitedOutput::Completed(output))
                    if output.status.success() => {}
                Ok(crate::bounded_output::LimitedOutput::Completed(output)) => {
                    return Err(format!(
                        "cannot recreate the retired checkout: {}",
                        String::from_utf8_lossy(&output.stderr).trim()
                    ));
                }
                Ok(_) => return Err("cannot recreate the retired checkout in time".into()),
                Err(error) => return Err(format!("cannot recreate the retired checkout: {error}")),
            }
        } else {
            self.recreate_checkout_from_branch(session, path)?;
        }
        let recorded_head = recorded.as_ref().map(|(head, _)| head.clone());
        let restored = super::snapshot::restore_from_snapshot(
            path,
            session.id,
            std::time::Instant::now() + super::snapshot::SNAPSHOT_BUDGET,
        );
        let (status, conflicted, base_moved) = match restored {
            Ok(report) => (
                if report.base_moved {
                    "base_moved"
                } else {
                    "restored"
                },
                Vec::new(),
                report.base_moved,
            ),
            Err(super::snapshot::RestoreError::Conflicted { paths }) => {
                let head_now = GitRepo::discover(path)
                    .ok()
                    .and_then(|checkout| checkout.head_commit().ok());
                (
                    "snapshot_restore_conflicted",
                    paths,
                    head_now != recorded_head,
                )
            }
            Err(super::snapshot::RestoreError::VerifyFailed { .. }) => {
                ("snapshot_restore_verify_failed", Vec::new(), false)
            }
            Err(_) => ("snapshot_restore_failed", Vec::new(), false),
        };
        crate::phase_telemetry::add(
            "checkout_retirement_restored_from_snapshot",
            started.elapsed(),
        );
        let next_action = self.flag_restored_dependencies(path, session.id);
        LAST_CHECKOUT_RESTORE.with(|cell| {
            let mut report = CheckoutRestored::new_from_snapshot(
                path,
                &snapshot_ref,
                &session.branch,
                branch_recreated,
                SnapshotRestore {
                    status,
                    base_moved,
                    off_branch,
                    next_action: snapshot_next_action(
                        status,
                        path,
                        &snapshot_ref,
                        &session.branch,
                        recorded_head.as_deref(),
                        base_moved,
                        off_branch,
                        restored_branch.as_deref(),
                    ),
                    conflicted,
                },
            );
            report.next_action = next_action;
            *cell.borrow_mut() = Some(report);
        });
        Ok(())
    }

    /// Check the session branch out at `path` again.
    fn recreate_checkout_from_branch(&self, session: &Session, path: &Path) -> Result<(), String> {
        let mut command = crate::git::git_command();
        command
            .args(["worktree", "add"])
            .arg(path)
            .arg(&session.branch)
            .current_dir(self.main_root());
        match crate::bounded_output::output_limited(
            &mut command,
            crate::git::git_timeout(),
            1024 * 1024,
        ) {
            Ok(crate::bounded_output::LimitedOutput::Completed(output))
                if output.status.success() =>
            {
                crate::phase_telemetry::add(
                    "checkout_retirement_recreated_for_reuse",
                    std::time::Duration::ZERO,
                );
                Ok(())
            }
            Ok(crate::bounded_output::LimitedOutput::Completed(output)) => Err(format!(
                "cannot recreate the retired checkout: {}",
                String::from_utf8_lossy(&output.stderr).trim()
            )),
            Ok(_) => Err("cannot recreate the retired checkout in time".into()),
            Err(error) => Err(format!("cannot recreate the retired checkout: {error}")),
        }
    }
}

mod archive_lookup;
mod lane;
use archive_lookup::ArchiveLookup;
pub(crate) use lane::{RETIRE_LANE_IDLE_ADVICE_AT, RetirementLaneRecord};

/// Whether `slot` lies under `temporary` (the system temporary directory's
/// slot fallback), comparing resolved paths where they resolve.
/// [`Broker::trash_verification_slot`] over a store handle, so a caller
/// that lends the broker's store elsewhere (the gates, while they hand a slot
/// back) can still trash a slot.
pub(crate) fn trash_verification_slot_in(
    repo: &GitRepo,
    common_dir: Result<PathBuf, String>,
    store: &crate::BrokerStore,
    slot: &Path,
    session_id: i64,
    temporary_root: &Path,
) -> bool {
    let _span = crate::phase_telemetry::span("verification_slot_trash");
    // A slot placed in the system temporary directory's fallback
    // (`<temp>/aethyme-run/`, used when no worktree root can hold it)
    // keeps Git's removal: a reboot or the system cleaner can empty that
    // directory, trash and all.
    if slot_is_under_temporary_root(slot, temporary_root) {
        crate::phase_telemetry::add(
            "verification_slot_trash_skipped_temporary",
            std::time::Duration::ZERO,
        );
        return false;
    }
    let Some(pool) = slot.parent() else {
        crate::phase_telemetry::add(
            "verification_slot_trash_fell_back_to_git",
            std::time::Duration::ZERO,
        );
        return false;
    };
    let moved = common_dir.and_then(|common_dir| {
        crate::checkout_trash::move_verification_worktree_to_trash(
            repo,
            &common_dir,
            pool,
            slot,
            session_id,
            &mut |trash_dir, entry, row| record_checkout_trash_row_in(store, trash_dir, entry, row),
        )
    });
    match moved {
        Ok(trashed) => {
            crate::warn_unrecorded(
                "confirm a verification slot's trash entry",
                record_checkout_trash_row_in(
                    store,
                    &trashed.trash_dir,
                    &trashed.entry,
                    trashed.row,
                ),
            );
            request_checkout_retirement_run_in(store);
            crate::phase_telemetry::add("verification_slot_trashed", std::time::Duration::ZERO);
            true
        }
        Err(_) => {
            crate::phase_telemetry::add(
                "verification_slot_trash_fell_back_to_git",
                std::time::Duration::ZERO,
            );
            false
        }
    }
}

/// New work for the paced background pass (see `gc::pass_pacing`).
fn record_unattended_work_signal_in(store: &crate::BrokerStore) {
    crate::warn_unrecorded(
        "record the unattended pass work signal",
        store.meta_set(
            crate::gc::pass_pacing::WORK_SIGNAL_KEY,
            &crate::clock::epoch_ms().to_string(),
        ),
    );
}

/// [`Broker::request_checkout_retirement_run`] over a store handle.
fn request_checkout_retirement_run_in(store: &crate::BrokerStore) {
    record_unattended_work_signal_in(store);
    crate::warn_unrecorded(
        "request a checkout retirement run",
        store.meta_set(
            CHECKOUT_RETIREMENT_DUE_KEY,
            &crate::clock::epoch_ms().to_string(),
        ),
    );
}

/// [`Broker::record_checkout_trash_row`] over a store handle.
fn record_checkout_trash_row_in(
    store: &crate::BrokerStore,
    trash_dir: &Path,
    entry: &str,
    row: crate::checkout_trash::TrashRow,
) -> Result<(), String> {
    record_checkout_trash_row_classified_in(store, trash_dir, entry, row)
        .map_err(|error| error.to_string())
}

/// [`record_checkout_trash_row_in`], keeping why it failed.
fn record_checkout_trash_row_classified_in(
    store: &crate::BrokerStore,
    trash_dir: &Path,
    entry: &str,
    row: crate::checkout_trash::TrashRow,
) -> Result<(), MetaUpdateFailure> {
    update_store_meta_json_classified(
        store,
        CHECKOUT_RETIREMENT_TRASH_ROWS_KEY,
        |rows: &mut crate::checkout_trash::TrashRows| {
            rows.entry(trash_dir.to_path_buf())
                .or_default()
                .insert(entry.to_string(), row);
        },
    )
}

/// Why a compare-and-set update of a meta value failed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum MetaUpdateFailure {
    /// Every try lost to another writer.
    CasExhausted(String),
    /// The store (or serialisation) refused.
    Store(String),
}

impl MetaUpdateFailure {
    /// The counter-safe cause name.
    pub(super) fn cause(&self) -> &'static str {
        match self {
            Self::CasExhausted(_) => "cas_exhausted",
            Self::Store(_) => "store_error",
        }
    }
}

impl std::fmt::Display for MetaUpdateFailure {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::CasExhausted(message) | Self::Store(message) => formatter.write_str(message),
        }
    }
}

/// Change the JSON value at `key` atomically: read, change, then
/// compare-and-set, retried when another writer got in between.
fn update_store_meta_json<T>(
    store: &crate::BrokerStore,
    key: &str,
    change: impl FnMut(&mut T),
) -> Result<(), String>
where
    T: serde::de::DeserializeOwned + serde::Serialize + Default,
{
    update_store_meta_json_classified(store, key, change).map_err(|error| error.to_string())
}

/// [`update_store_meta_json`], keeping why it failed.
fn update_store_meta_json_classified<T>(
    store: &crate::BrokerStore,
    key: &str,
    mut change: impl FnMut(&mut T),
) -> Result<(), MetaUpdateFailure>
where
    T: serde::de::DeserializeOwned + serde::Serialize + Default,
{
    let store_error = |error: &dyn std::fmt::Display| MetaUpdateFailure::Store(error.to_string());
    for _ in 0..32 {
        let current = store.meta_get(key).map_err(|error| store_error(&error))?;
        let mut value = current
            .as_deref()
            .and_then(|text| serde_json::from_str(text).ok())
            .unwrap_or_default();
        change(&mut value);
        let next = serde_json::to_string(&value).map_err(|error| store_error(&error))?;
        if store
            .meta_compare_and_set(key, current.as_deref(), &next)
            .map_err(|error| store_error(&error))?
        {
            return Ok(());
        }
    }
    Err(MetaUpdateFailure::CasExhausted(format!(
        "{key} kept changing under concurrent writers"
    )))
}

fn slot_is_under_temporary_root(slot: &Path, temporary: &Path) -> bool {
    let resolve = |path: &Path| std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let temporary = resolve(temporary);
    let slot = slot
        .parent()
        .map(|parent| resolve(parent).join(slot.file_name().unwrap_or_default()))
        .unwrap_or_else(|| slot.to_path_buf());
    slot.starts_with(&temporary)
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::process::Command;
    use std::time::Duration;

    fn git(root: &Path, args: &[&str]) -> String {
        let mut command = Command::new("git");
        let git_keys = std::env::vars_os()
            .map(|(key, _)| key)
            .filter(|key| key.to_string_lossy().starts_with("GIT_"))
            .collect::<Vec<_>>();
        for key in git_keys {
            command.env_remove(key);
        }
        let output = command.args(args).current_dir(root).output().unwrap();
        assert!(
            output.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8_lossy(&output.stdout).into_owned()
    }

    fn git_status(root: &Path, args: &[&str]) -> bool {
        let mut command = Command::new("git");
        let git_keys = std::env::vars_os()
            .map(|(key, _)| key)
            .filter(|key| key.to_string_lossy().starts_with("GIT_"))
            .collect::<Vec<_>>();
        for key in git_keys {
            command.env_remove(key);
        }
        command
            .args(args)
            .current_dir(root)
            .output()
            .unwrap()
            .status
            .success()
    }

    fn set_hook(hook: Option<Box<dyn FnMut()>>) {
        super::BEFORE_RETIRE_CLAIM.with(|cell| *cell.borrow_mut() = hook);
    }

    /// A repository with a local `origin` whose default branch is known, no
    /// closed-checkout grace, an ignore rule for a file nothing regenerates,
    /// and no process using any checkout.
    fn fixture() -> (
        tempfile::TempDir,
        crate::test_storage::TestStorage,
        crate::Broker,
    ) {
        let owner = tempfile::tempdir().unwrap();
        let root = owner.path().join("repository");
        std::fs::create_dir_all(&root).unwrap();
        git(&root, &["init", "-q", "-b", "main"]);
        git(&root, &["config", "user.name", "Retire test"]);
        git(&root, &["config", "user.email", "retire@example.invalid"]);
        std::fs::write(root.join(".gitignore"), "/.aethyme/\nsecrets.local\n").unwrap();
        std::fs::write(root.join("base.txt"), "base\n").unwrap();
        git(&root, &["add", ".gitignore", "base.txt"]);
        git(&root, &["commit", "-qm", "fixture"]);
        aethyme_testkit::ensure_origin(&root);
        git(&root, &["remote", "set-head", "origin", "main"]);
        std::fs::create_dir_all(root.join(".aethyme")).unwrap();
        std::fs::write(
            root.join(".aethyme/broker.toml"),
            "[retention]\nsession_abandoned_after_hours = 72\nclosed_worktree_grace_hours = 0\n",
        )
        .unwrap();
        let storage = crate::test_storage::TestStorage::new();
        let broker = storage.open(&root).unwrap();
        crate::session_holder::set_process_use_snapshot_for_tests(Some(
            crate::reclaim::OpenFileSnapshot::Complete(Vec::new()),
        ));
        (owner, storage, broker)
    }

    /// Start a session, let `setup` work in its checkout, then close it.
    fn closed(
        broker: &mut crate::Broker,
        label: &str,
        setup: impl FnOnce(&Path),
    ) -> (crate::Session, PathBuf) {
        let session = broker.start_worktree(label, None).unwrap();
        let worktree = PathBuf::from(&session.worktree_path);
        setup(&worktree);
        broker
            .close_abandoning_unpushed(session.id, "retire fixture")
            .unwrap();
        (session, worktree)
    }

    fn run(broker: &mut crate::Broker) -> CheckoutRetirementReport {
        broker
            .run_checkout_retirement(Instant::now() + Duration::from_secs(600))
            .unwrap()
    }

    /// The checkout is no longer there: gone, or (retired through an
    /// archive) replaced by its tombstone.
    fn retired_away(worktree: &Path) -> bool {
        !worktree.exists() || super::super::tombstone::is_checkout_tombstone(worktree)
    }

    /// Retire every closed checkout that needs one through the recovery
    /// archive writer, as the lane did before snapshots, so the tests of
    /// archive restore, tombstones and the archive bound still have archives
    /// to work on. The clean ones go through the lane as usual.
    fn archive_run(broker: &mut crate::Broker) -> CheckoutRetirementReport {
        let mut report = CheckoutRetirementReport::default();
        let deadline = Instant::now() + Duration::from_secs(600);
        let sessions = broker
            .store_ref()
            .closed_spawned_sessions_after(0, 1000)
            .unwrap();
        for session in sessions {
            let worktree = PathBuf::from(&session.worktree_path);
            if !worktree.is_dir() || super::super::tombstone::is_checkout_tombstone(&worktree) {
                continue;
            }
            let mut run = broker
                .begin_checkout_retirement_run(deadline)
                .unwrap()
                .unwrap();
            run.archive_deadline = deadline;
            let _lane = RetirementLaneScope::enter();
            let observation = run.process_use().unwrap();
            let _use = RunProcessUseScope::enter(observation);
            let context = broker
                .cleanup_resolve_retirement_context_until(Some(deadline))
                .unwrap();
            let plan = broker
                .cleanup_resolve_retirement_plan_with_context(session.id, false, &context)
                .unwrap();
            let preserves = !plan.unlanded_commits.is_empty()
                || plan.staged_patch_bytes > 0
                || plan.unstaged_patch_bytes > 0
                || !plan.untracked_files.is_empty()
                || !plan.ignored_files.is_empty();
            if !preserves {
                continue;
            }
            report.examined += 1;
            let outcome = broker
                .cleanup_resolve_retirement_apply(session.id, &plan.digest, false)
                .unwrap();
            if outcome.worktree_removed {
                broker.leave_checkout_tombstone(
                    session.id,
                    Some(super::super::tombstone::SavedIn::Recovery(outcome.archive)),
                );
                broker.forget_keep(session.id);
                report.retired_archived += 1;
            }
        }
        if report.retired_archived > 0 {
            // What the lane's run does after it archived something.
            broker.record_recovery_archive_bound(deadline);
        }
        let rest = run(broker);
        report.retired_clean += rest.retired_clean;
        report
    }

    fn is_cleaned(broker: &crate::Broker, session_id: i64) -> bool {
        broker
            .store_ref()
            .session(session_id)
            .unwrap()
            .cleanup_state
            == crate::SessionCleanupState::Cleaned
    }

    /// The archives written for `session_id`.
    fn archives(broker: &crate::Broker, session_id: i64) -> Vec<PathBuf> {
        broker
            .recovery_archive_roots()
            .iter()
            .filter_map(|root| std::fs::read_dir(root).ok())
            .flatten()
            .filter_map(Result::ok)
            .map(|entry| entry.path())
            .filter(|path| {
                path.is_dir()
                    && path
                        .file_name()
                        .and_then(|name| name.to_str())
                        .is_some_and(|name| {
                            name.starts_with(&format!("{session_id}-"))
                                && !name.ends_with(".partial")
                        })
            })
            .collect()
    }

    /// A clean checkout whose commits are all on the default branch is
    /// retired without an archive: renamed into the trash, drained, the row
    /// cleaned and the branch ref kept.
    #[test]
    fn a_clean_contained_checkout_is_retired_without_an_archive() {
        let (_owner, storage, mut broker) = fixture();
        let (session, worktree) = closed(&mut broker, "clean", |_| {});

        let report = run(&mut broker);

        let fixture_lock = storage
            .host_state_dir()
            .join(crate::checkout_trash::DELETER_LOCK_FILE);
        assert!(fixture_lock.is_file(), "{fixture_lock:?}");
        assert_eq!(report.retired_clean, 1, "{report:#?}");
        assert!(retired_away(&worktree));
        assert!(is_cleaned(&broker, session.id));
        assert!(
            archives(&broker, session.id).is_empty(),
            "no archive needed"
        );
        assert_eq!(report.trash.entries_pending, 0, "{report:#?}");
        let root = broker.main_root().to_path_buf();
        git(
            &root,
            &[
                "rev-parse",
                "--verify",
                &format!("refs/heads/{}", session.branch),
            ],
        );
    }

    /// Only a spawned session's checkout inside a broker-owned pool may go
    /// into a trash; a checkout anywhere else is removed by Git as before.
    #[test]
    fn a_checkout_outside_a_broker_pool_is_never_trashed() {
        let (owner, _storage, mut broker) = fixture();
        let session = broker.start_worktree("pooled", None).unwrap();
        let elsewhere = owner.path().join("elsewhere");
        let root = broker.main_root().to_path_buf();
        git(
            &root,
            &[
                "worktree",
                "add",
                "-q",
                "-b",
                "elsewhere",
                elsewhere.to_str().unwrap(),
            ],
        );
        let mut outside = session.clone();
        outside.worktree_path = elsewhere.to_string_lossy().into_owned();

        assert!(broker.trash_pool_for(&outside, &elsewhere).is_none());
        assert!(
            broker
                .trash_pool_for(&session, Path::new(&session.worktree_path))
                .is_some()
        );
        let mut adopted = session.clone();
        adopted.origin = crate::SessionOrigin::Adopted;
        assert!(
            broker
                .trash_pool_for(&adopted, Path::new(&session.worktree_path))
                .is_none()
        );
    }

    /// A dirty checkout (a tracked change, an untracked file, an ignored
    /// file nothing regenerates) is archived, the archive read back, and
    /// only then removed; the archive holds every file.
    #[test]
    #[ignore = "exercises the archive or plan path that retirement no longer takes; phase 5 deletes or rewrites it"]
    fn a_dirty_checkout_is_archived_then_retired() {
        let (_owner, _storage, mut broker) = fixture();
        let (session, worktree) = closed(&mut broker, "dirty", |worktree| {
            std::fs::write(worktree.join("base.txt"), "changed, not committed\n").unwrap();
            std::fs::write(worktree.join("notes.txt"), "untracked notes\n").unwrap();
            std::fs::write(worktree.join("secrets.local"), "only here\n").unwrap();
        });

        let report = run(&mut broker);

        assert_eq!(report.retired_archived, 1, "{report:#?}");
        assert!(retired_away(&worktree));
        assert!(is_cleaned(&broker, session.id));
        let archive = archives(&broker, session.id)
            .pop()
            .expect("a verified archive was kept");
        assert_eq!(
            std::fs::read_to_string(archive.join("untracked/notes.txt")).unwrap(),
            "untracked notes\n"
        );
        assert_eq!(
            std::fs::read_to_string(archive.join("ignored/secrets.local")).unwrap(),
            "only here\n"
        );
        let patch = std::fs::read_to_string(archive.join("unstaged.patch")).unwrap();
        assert!(patch.contains("+changed, not committed"), "{patch}");
    }

    /// A commit no delivery target holds is bundled; the bundle restores it.
    #[test]
    #[ignore = "exercises the archive or plan path that retirement no longer takes; phase 5 deletes or rewrites it"]
    fn an_unlanded_commit_is_bundled_then_retired() {
        let (_owner, _storage, mut broker) = fixture();
        let mut head = String::new();
        let (session, worktree) = closed(&mut broker, "unlanded", |worktree| {
            std::fs::write(worktree.join("work.txt"), "unlanded\n").unwrap();
            git(worktree, &["add", "work.txt"]);
            git(worktree, &["commit", "-qm", "unlanded work"]);
            head = git(worktree, &["rev-parse", "HEAD"]).trim().to_string();
        });

        let report = run(&mut broker);

        assert_eq!(report.retired_archived, 1, "{report:#?}");
        assert!(retired_away(&worktree));
        let archive = archives(&broker, session.id).pop().expect("an archive");
        let bundle = archive.join("commits.bundle");
        let root = broker.main_root().to_path_buf();
        git(&root, &["bundle", "verify", bundle.to_str().unwrap()]);
        let heads = git(&root, &["bundle", "list-heads", bundle.to_str().unwrap()]);
        assert!(heads.contains(&head), "{heads}");
    }

    /// An archive over the cap keeps the checkout and is shown by session id.
    #[test]
    #[ignore = "exercises the archive or plan path that retirement no longer takes; phase 5 deletes or rewrites it"]
    fn an_archive_over_the_cap_keeps_the_checkout() {
        let (_owner, _storage, mut broker) = fixture();
        let (session, worktree) = closed(&mut broker, "too large", |worktree| {
            std::fs::write(worktree.join("notes.txt"), "more than one byte\n").unwrap();
        });
        let _cap = retire_archive_cap_for_test(1);

        let report = run(&mut broker);

        assert_eq!(
            report.kept.get("archive_too_large"),
            Some(&1),
            "{report:#?}"
        );
        assert!(worktree.join("notes.txt").exists(), "kept untouched");
        assert!(broker.checkout_retirement_too_large().contains(&session.id));
        let view = broker.status(crate::clock::epoch_ms()).unwrap();
        let advice = view
            .advice
            .iter()
            .find(|advice| advice.id == "cleanup.retire-archive-too-large")
            .expect("shown");
        assert_eq!(advice.session_id, Some(session.id));
        let shown = serde_json::to_string(advice).unwrap();
        assert!(!shown.contains(&session.worktree_path), "{shown}");
    }

    /// An open session's checkout is never touched, and a closed one a
    /// process still uses is kept under that precondition.
    #[test]
    fn open_or_used_checkouts_are_never_touched() {
        let (_owner, _storage, mut broker) = fixture();
        let open = broker.start_worktree("still open", None).unwrap();
        let (used, used_worktree) = closed(&mut broker, "in use", |_| {});
        crate::session_holder::set_process_use_snapshot_for_tests(Some(
            crate::reclaim::OpenFileSnapshot::Complete(vec![crate::reclaim::OpenFileUse {
                pid: std::process::id(),
                command: "build".into(),
                descriptor: "cwd".into(),
                file_type: Some("DIR".into()),
                path: std::fs::canonicalize(&used_worktree).unwrap(),
            }]),
        ));

        let report = run(&mut broker);

        assert_eq!(
            report.kept.get("process_using_checkout"),
            Some(&1),
            "{report:#?}"
        );
        assert!(used_worktree.exists());
        assert!(!is_cleaned(&broker, used.id));
        assert!(Path::new(&open.worktree_path).join("base.txt").exists());
        assert_eq!(report.examined, 1, "the open session is never judged");
    }

    /// A backlog of closed checkouts is cleared in one run, with the open
    /// sessions' paths resolved once for the whole run.
    #[test]
    #[ignore = "exercises the archive or plan path that retirement no longer takes; phase 5 deletes or rewrites it"]
    fn a_backlog_is_cleared_in_one_run_resolving_open_paths_once() {
        let (_owner, _storage, mut broker) = fixture();
        let _open = broker.start_worktree("open meanwhile", None).unwrap();
        let backlog = (0..5)
            .map(|index| closed(&mut broker, &format!("backlog {index}"), |_| {}))
            .collect::<Vec<_>>();
        let recorder = crate::phase_telemetry::Recorder::default();

        let report = {
            let _installed = crate::phase_telemetry::install(recorder.clone());
            run(&mut broker)
        };

        assert_eq!(report.examined, 5, "{report:#?}");
        assert_eq!(report.retired_clean, 5, "{report:#?}");
        assert!(report.lap_complete);
        assert_eq!(report.open_path_resolutions, 1);
        assert_eq!(
            recorder
                .totals()
                .1
                .get("checkout_retirement_open_paths")
                .copied(),
            Some(1),
            "open paths resolved once per run, not per page or session"
        );
        let counts = recorder.totals().1;
        assert_eq!(
            counts.get("checkout_retirement_process_snapshot").copied(),
            Some(1),
            "one open-file observation for the whole run"
        );
        assert_eq!(
            counts.get("checkout_trash_run_process_use_reused").copied(),
            Some(5),
            "no rename took another"
        );
        for phase in [
            "checkout_retirement_phase_ownership",
            "checkout_retirement_phase_sessions",
            "checkout_retirement_phase_operation_state",
            "checkout_retirement_phase_process_use",
            "checkout_retirement_phase_plan",
            "checkout_retirement_phase_move",
        ] {
            assert_eq!(counts.get(phase).copied(), Some(5), "{phase}");
        }
        for (session, worktree) in backlog {
            assert!(retired_away(&worktree));
            assert!(is_cleaned(&broker, session.id));
        }
    }

    /// The cheap checks come before the Git calls: a checkout a process
    /// holds is kept as `process_using_checkout` even mid-rebase (the
    /// operation-state Git call is never made for it), and the lap goes on
    /// past it to retire the next checkout in the same run. The run
    /// records how many the closed lap judged and why it stopped.
    #[test]
    fn a_held_checkout_is_kept_before_any_git_call_and_the_lap_moves_on() {
        let (_owner, _storage, mut broker) = fixture();
        let root = broker.main_root().to_path_buf();
        let (held, held_worktree) = closed(&mut broker, "held mid rebase", |worktree| {
            std::fs::write(worktree.join("base.txt"), "session side\n").unwrap();
            git(worktree, &["commit", "-qam", "session side"]);
            std::fs::write(root.join("base.txt"), "main side\n").unwrap();
            git(&root, &["commit", "-qam", "main side"]);
            assert!(
                !git_status(worktree, &["rebase", "main"]),
                "the rebase conflicts"
            );
        });
        let (clean, clean_worktree) = closed(&mut broker, "clean after", |_| {});
        crate::session_holder::set_process_use_snapshot_for_tests(Some(
            crate::reclaim::OpenFileSnapshot::Complete(vec![crate::reclaim::OpenFileUse {
                pid: std::process::id(),
                command: "Finder".into(),
                descriptor: "7".into(),
                file_type: Some("DIR".into()),
                path: std::fs::canonicalize(&held_worktree).unwrap(),
            }]),
        ));

        let report = run(&mut broker);

        assert_eq!(
            report.kept.get("process_using_checkout"),
            Some(&1),
            "{report:#?}"
        );
        assert_eq!(
            report.kept.get("operation_in_progress"),
            None,
            "{report:#?}"
        );
        assert!(
            !broker.checkout_retirement_in_progress().contains(&held.id),
            "the operation state was never asked"
        );
        assert!(held_worktree.exists());
        assert_eq!(report.retired_clean, 1, "{report:#?}");
        assert!(retired_away(&clean_worktree));
        assert!(is_cleaned(&broker, clean.id));
        assert_eq!(report.closed_examined, 2, "{report:#?}");
        assert_eq!(report.closed_stop, "lap_complete");
        assert_eq!(report.failed_inspection_ms, 0);
    }

    /// A rebase stopped on conflicts keeps the checkout: its state lives in
    /// the registration and is neither in Git nor archived.
    #[test]
    fn a_checkout_mid_rebase_is_kept_untouched() {
        let (_owner, _storage, mut broker) = fixture();
        let root = broker.main_root().to_path_buf();
        let (session, worktree) = closed(&mut broker, "mid rebase", |worktree| {
            std::fs::write(worktree.join("base.txt"), "session side\n").unwrap();
            git(worktree, &["commit", "-qam", "session side"]);
            std::fs::write(root.join("base.txt"), "main side\n").unwrap();
            git(&root, &["commit", "-qam", "main side"]);
            assert!(
                !git_status(worktree, &["rebase", "main"]),
                "the rebase conflicts"
            );
        });

        let report = run(&mut broker);

        assert_eq!(
            report.kept.get("operation_in_progress"),
            Some(&1),
            "{report:#?}"
        );
        assert!(worktree.join("base.txt").exists());
        assert!(!is_cleaned(&broker, session.id));
        assert!(
            broker
                .checkout_retirement_in_progress()
                .contains(&session.id)
        );
        let view = broker.status(crate::clock::epoch_ms()).unwrap();
        assert!(
            view.advice
                .iter()
                .any(|advice| advice.id == "cleanup.retire-operation-in-progress"
                    && advice.session_id == Some(session.id))
        );
    }

    /// An ignored file nothing regenerates, written after the plan, keeps
    /// the checkout: the re-check under the claim sees ignored files.
    #[test]
    #[ignore = "exercises the archive or plan path that retirement no longer takes; phase 5 deletes or rewrites it"]
    fn an_ignored_file_written_after_the_plan_keeps_the_checkout() {
        let (_owner, _storage, mut broker) = fixture();
        let (session, worktree) = closed(&mut broker, "late ignored file", |_| {});
        let late = worktree.clone();
        set_hook(Some(Box::new(move || {
            std::fs::write(late.join("secrets.local"), "written late\n").unwrap();
        })));
        let report = run(&mut broker);
        set_hook(None);

        assert_eq!(report.kept.get("changed_ignored"), Some(&1), "{report:#?}");
        assert!(worktree.join("secrets.local").exists());
        assert!(!is_cleaned(&broker, session.id));
    }

    /// An ignored directory nothing catalogues as regenerable that holds no
    /// file: the plan archives it as zero files ("nothing to preserve") and
    /// the re-check under the claim now agrees, so the checkout is retired
    /// instead of being kept as changed on every run.
    #[test]
    fn an_empty_unknown_ignored_directory_does_not_keep_a_clean_checkout() {
        let (_owner, _storage, mut broker) = fixture();
        let (session, worktree) = closed(&mut broker, "empty ignored directory", |worktree| {
            std::fs::create_dir_all(worktree.join("secrets.local/nested/deeper")).unwrap();
        });

        let report = run(&mut broker);

        assert_eq!(report.retired_clean, 1, "{report:#?}");
        assert!(retired_away(&worktree));
        assert!(is_cleaned(&broker, session.id));
        assert!(archives(&broker, session.id).is_empty());
    }

    /// A file written into that empty ignored directory after the plan
    /// keeps the checkout: the re-check walks the directory again under the
    /// claim.
    #[test]
    #[ignore = "exercises the archive or plan path that retirement no longer takes; phase 5 deletes or rewrites it"]
    fn a_file_written_into_an_empty_ignored_directory_after_the_plan_keeps_the_checkout() {
        let (_owner, _storage, mut broker) = fixture();
        let (session, worktree) = closed(&mut broker, "late file in directory", |worktree| {
            std::fs::create_dir_all(worktree.join("secrets.local/nested")).unwrap();
        });
        let late = worktree.join("secrets.local/nested/notes.txt");
        let written = late.clone();
        set_hook(Some(Box::new(move || {
            std::fs::write(&written, "written late\n").unwrap();
        })));
        let report = run(&mut broker);
        set_hook(None);

        assert_eq!(report.kept.get("changed_ignored"), Some(&1), "{report:#?}");
        assert_eq!(std::fs::read_to_string(&late).unwrap(), "written late\n");
        assert!(!is_cleaned(&broker, session.id));
        assert!(
            !broker.checkout_retirement_keeps().contains_key(&session.id),
            "a late write is planned again on the next run, not remembered"
        );
    }

    /// A commit made after the plan keeps the checkout as `changed_head`.
    #[test]
    fn a_commit_after_the_plan_keeps_the_checkout_as_changed_head() {
        let (_owner, _storage, mut broker) = fixture();
        let (session, worktree) = closed(&mut broker, "late commit", |_| {});
        let late = worktree.clone();
        set_hook(Some(Box::new(move || {
            git(&late, &["commit", "--allow-empty", "-qm", "late commit"]);
        })));
        let report = run(&mut broker);
        set_hook(None);

        assert_eq!(report.kept.get("changed_head"), Some(&1), "{report:#?}");
        assert!(worktree.exists());
        assert!(!is_cleaned(&broker, session.id));
    }

    /// A session row that changed after the plan keeps the checkout as
    /// `changed_session`.
    #[test]
    fn a_session_row_changed_after_the_plan_keeps_the_checkout_as_changed_session() {
        let (_owner, _storage, mut broker) = fixture();
        let (session, worktree) = closed(&mut broker, "late row change", |_| {});
        let database = broker.store_ref().db_path().to_path_buf();
        let session_id = session.id;
        set_hook(Some(Box::new(move || {
            let connection = rusqlite::Connection::open(&database).unwrap();
            connection.busy_timeout(Duration::from_secs(30)).unwrap();
            connection
                .execute(
                    "UPDATE sessions SET worktree_path = worktree_path || '.moved' WHERE id = ?1",
                    [session_id],
                )
                .unwrap();
        })));
        let report = run(&mut broker);
        set_hook(None);

        assert_eq!(report.kept.get("changed_session"), Some(&1), "{report:#?}");
        assert!(worktree.exists());
    }

    /// A stash made on the session's branch: the plan does not look at
    /// stashes, so the re-check refused the same checkout on every run. It
    /// stays kept, as `changed_stash`, and is remembered with the keep
    /// back-off instead of being judged again on the next run.
    #[test]
    #[ignore = "exercises the archive or plan path that retirement no longer takes; phase 5 deletes or rewrites it"]
    fn a_stash_on_the_branch_keeps_the_checkout_with_the_back_off() {
        let (_owner, _storage, mut broker) = fixture();
        let (session, worktree) = closed(&mut broker, "stashed", |worktree| {
            std::fs::write(worktree.join("base.txt"), "parked work\n").unwrap();
            git(worktree, &["stash"]);
        });

        let first = run(&mut broker);
        assert_eq!(first.kept.get("changed_stash"), Some(&1), "{first:#?}");
        assert!(worktree.exists());
        assert!(!is_cleaned(&broker, session.id));
        assert_eq!(
            broker
                .checkout_retirement_keeps()
                .get(&session.id)
                .map(|keep| keep.reason.as_str()),
            Some("changed_stash")
        );

        let second = run(&mut broker);
        assert_eq!(second.keep_memo_skips, 1, "{second:#?}");
        assert_eq!(second.examined, 0, "{second:#?}");

        // Dropping the stash changes neither HEAD nor the index, yet lifts
        // the keep at once.
        git(&worktree, &["stash", "drop"]);
        let third = run(&mut broker);
        assert_eq!(third.keep_memo_skips, 0, "{third:#?}");
        assert_eq!(third.retired_clean, 1, "{third:#?}");
        assert!(is_cleaned(&broker, session.id));
    }

    /// A cleanup policy that cannot be read at the re-check keeps the
    /// checkout as `changed_policy_unavailable`.
    #[test]
    #[ignore = "exercises the archive or plan path that retirement no longer takes; phase 5 deletes or rewrites it"]
    fn an_unreadable_policy_at_the_recheck_keeps_the_checkout() {
        let (_owner, _storage, mut broker) = fixture();
        let (session, worktree) = closed(&mut broker, "policy unreadable", |_| {});
        let config = broker.main_root().join(".aethyme/config.toml");
        let written = config.clone();
        set_hook(Some(Box::new(move || {
            std::fs::write(&written, "[cleanup]\nno_such_key = true\n").unwrap();
        })));
        let report = run(&mut broker);
        set_hook(None);
        std::fs::remove_file(&config).unwrap();

        assert_eq!(
            report.kept.get("changed_policy_unavailable"),
            Some(&1),
            "{report:#?}"
        );
        assert!(worktree.exists());
        assert!(!is_cleaned(&broker, session.id));
    }

    /// Every reason proof 3 gives at the re-check has its own keep code and
    /// counter; none falls back to one shared `changed`.
    #[test]
    fn each_recheck_reason_has_its_own_keep_code() {
        for (reason, code) in [
            (
                "2 uncommitted or untracked path(s), first: notes.txt",
                "changed_uncommitted",
            ),
            (
                "at least 1 uncommitted or untracked path(s), first: notes.txt",
                "changed_uncommitted",
            ),
            ("a merge is in progress", "changed_operation"),
            (
                "a stash was made on agent/x: WIP on agent/x: 1234567 a merge is in progress",
                "changed_stash",
            ),
            (
                "ignored content requires explicit cleanup: ignored path logs/ is not a recognised build-output directory",
                "changed_ignored",
            ),
            (
                "3 uncommitted or untracked path(s), first: a merge is in progress/ignored content requires explicit cleanup",
                "changed_uncommitted",
            ),
            ("something no proof says", "changed_unclean_other"),
        ] {
            assert_eq!(super::recheck_keep_code(reason), code, "{reason}");
        }
        let codes = [
            "changed_session",
            "changed_head",
            "changed_policy_unavailable",
            "changed_uncommitted",
            "changed_operation",
            "changed_stash",
            "changed_ignored",
            "changed_unclean_other",
            "changed_unclean_unknown",
            "changed_after_archive",
        ];
        let counters = codes
            .iter()
            .copied()
            .map(super::kept_counter)
            .collect::<std::collections::BTreeSet<_>>();
        assert_eq!(counters.len(), codes.len());
        for code in codes {
            assert_eq!(
                super::kept_counter(code),
                format!("checkout_retirement_kept_{code}")
            );
        }
        assert!(super::remembered_keep("changed_stash"));
        assert!(!super::remembered_keep("changed_ignored"));
    }

    /// The run's one observation decides: a process arriving after it does
    /// not cost a second system-wide observation before the rename. The
    /// rename goes ahead (on Unix a process keeps a working directory that
    /// moved), and the deleter is what never deletes an entry in use.
    #[test]
    fn a_process_arriving_after_the_run_observation_does_not_stop_the_rename() {
        let (_owner, _storage, mut broker) = fixture();
        let (session, worktree) = closed(&mut broker, "late process", |_| {});
        let used = std::fs::canonicalize(&worktree).unwrap();
        set_hook(Some(Box::new(move || {
            crate::session_holder::set_process_use_snapshot_for_tests(Some(
                crate::reclaim::OpenFileSnapshot::Complete(vec![crate::reclaim::OpenFileUse {
                    pid: std::process::id(),
                    command: "build".into(),
                    descriptor: "cwd".into(),
                    file_type: Some("DIR".into()),
                    path: used.clone(),
                }]),
            ));
        })));
        let recorder = crate::phase_telemetry::Recorder::default();
        let report = {
            let _installed = crate::phase_telemetry::install(recorder.clone());
            run(&mut broker)
        };
        set_hook(None);

        assert_eq!(report.retired_clean, 1, "{report:#?}");
        assert!(retired_away(&worktree));
        assert!(is_cleaned(&broker, session.id));
        let counts = recorder.totals().1;
        assert_eq!(
            counts.get("checkout_retirement_process_snapshot").copied(),
            Some(1)
        );
        assert_eq!(
            counts.get("checkout_trash_run_process_use_reused").copied(),
            Some(1),
            "the rename reused the run's observation"
        );
    }

    /// Retire a closed checkout into the trash and age its entry past a
    /// day, so the trash is behind; returns the entry's path.
    fn trashed_day_old_entry(broker: &mut crate::Broker, label: &str) -> PathBuf {
        let (session, worktree) = closed(broker, label, |_| {});
        let current = broker.store_ref().session(session.id).unwrap();
        {
            let _lane = super::RetirementLaneScope::enter();
            broker
                .remove_checkout_through_trash(&current, &worktree, true)
                .unwrap();
        }
        let (dir, name, row) = broker
            .checkout_trash_rows()
            .into_iter()
            .flat_map(|(dir, entries)| {
                entries
                    .into_iter()
                    .map(move |(name, row)| (dir.clone(), name, row))
            })
            .find(|(_, _, row)| row.session_id == session.id && !row.stripped)
            .unwrap();
        let old = format!("0000000000001-{}-1-1", session.id);
        std::fs::rename(dir.join(&name), dir.join(&old)).unwrap();
        broker
            .update_meta_json(
                CHECKOUT_RETIREMENT_TRASH_ROWS_KEY,
                |rows: &mut crate::checkout_trash::TrashRows| {
                    if let Some(entries) = rows.get_mut(&dir) {
                        entries.remove(&name);
                        entries.insert(old.clone(), row);
                    }
                },
            )
            .unwrap();
        dir.join(old)
    }

    fn no_pressure() -> crate::checkout_trash::HostPressure {
        crate::checkout_trash::HostPressure::default()
    }

    fn critical_memory() -> crate::checkout_trash::HostPressure {
        crate::checkout_trash::HostPressure {
            memory_critical: true,
            ..crate::checkout_trash::HostPressure::default()
        }
    }

    /// The continuing catch-up lane drains while the trash is behind and
    /// ends once it is not; it stops at its cap and at critical memory
    /// pressure without deleting, and only one lane runs per host.
    #[test]
    fn the_catchup_lane_drains_until_caught_up_within_its_bounds() {
        let (owner, _storage, mut broker) = fixture();
        let entry = trashed_day_old_entry(&mut broker, "catch up");
        let host = owner.path();
        assert!(
            broker
                .checkout_trash_deletable_backlog(&broker.checkout_trash_rows())
                .behind(crate::clock::epoch_ms())
        );

        let capped = broker.run_checkout_trash_catchup(Some(host), Duration::ZERO, no_pressure);
        assert_eq!(capped.end, super::TrashCatchupEnd::Cap, "{capped:?}");
        assert_eq!(capped.slices, 0);
        assert!(entry.exists());

        let pressured =
            broker.run_checkout_trash_catchup(Some(host), Duration::from_secs(60), critical_memory);
        assert_eq!(
            pressured.end,
            super::TrashCatchupEnd::Pressure,
            "{pressured:?}"
        );
        assert!(entry.exists());

        let lane =
            crate::checkout_trash::try_deleter_lock(&host.join(super::TRASH_CATCHUP_LOCK_FILE))
                .unwrap()
                .unwrap();
        let busy =
            broker.run_checkout_trash_catchup(Some(host), Duration::from_secs(60), no_pressure);
        assert_eq!(busy.end, super::TrashCatchupEnd::LaneBusy, "{busy:?}");
        drop(lane);
        let unavailable =
            broker.run_checkout_trash_catchup(None, Duration::from_secs(60), no_pressure);
        assert_eq!(unavailable.end, super::TrashCatchupEnd::LaneBusy);
        assert!(entry.exists());

        let caught_up =
            broker.run_checkout_trash_catchup(Some(host), Duration::from_secs(60), no_pressure);
        assert_eq!(
            caught_up.end,
            super::TrashCatchupEnd::CaughtUp,
            "{caught_up:?}"
        );
        assert!(caught_up.slices >= 1, "{caught_up:?}");
        assert!(caught_up.entries_removed >= 1, "{caught_up:?}");
        assert!(!entry.exists());
        assert!(caught_up.elapsed < Duration::from_secs(60));
    }

    /// The lane process's body drains this repository's trash until no
    /// entry is deletable (the worker starts it whenever the trash holds
    /// entries), ends caught up, and reports a start delay measured from the
    /// worker's start; with this repository's own lane already live it ends
    /// at once, removing nothing.
    #[test]
    fn the_catchup_lane_process_drains_until_empty_from_the_workers_start() {
        let (owner, _storage, mut broker) = fixture();
        let entry = trashed_day_old_entry(&mut broker, "process");
        let host = owner.path();
        let lane_path = host.join(super::TRASH_CATCHUP_LOCK_FILE);
        // Another live process's lane of this repository (pid 1 stands in
        // for it) holds the host lane.
        let own = crate::checkout_trash::try_deleter_lock(&lane_path)
            .unwrap()
            .unwrap();
        std::fs::write(
            &lane_path,
            format!(
                "pid 1 since 0\nrepository {}\n",
                broker.main_root().display()
            ),
        )
        .unwrap();
        let busy = broker.run_checkout_trash_catchup_process(
            Some(host),
            Some(crate::clock::epoch_ms()),
            "important",
            no_pressure,
        );
        assert_eq!(busy.len(), 1, "own lane live: no retry ({busy:?})");
        assert_eq!(busy[0].end, super::TrashCatchupEnd::LaneBusy);
        assert!(busy[0].lane_held_by_own_repository);
        assert!(entry.exists());
        drop(own);
        std::fs::write(&lane_path, "").unwrap();

        let worker_started_ms = crate::clock::epoch_ms() - 5_000;
        let laps = broker.run_checkout_trash_catchup_process(
            Some(host),
            Some(worker_started_ms),
            "important",
            no_pressure,
        );
        assert_eq!(laps.len(), 1, "{laps:?}");
        assert_eq!(laps[0].end, super::TrashCatchupEnd::CaughtUp);
        assert!(laps[0].first_slice_at.is_some());
        assert!(!entry.exists());
        assert!(super::TrashCatchupBounds::worker().until_empty);
    }

    /// The worker's spawn decision: a lane process is wanted for a
    /// deletable entry, not for unconfirmed rows alone, and never while a
    /// lane process of this repository is alive (one waiter per
    /// repository); a second process for the repository ends at once.
    #[test]
    fn one_lane_process_per_repository_and_only_for_deletable_entries() {
        let (owner, _storage, mut broker) = fixture();
        let host = owner.path();
        assert!(
            !broker.checkout_trash_catchup_needed(Some(host)),
            "empty trash"
        );

        let (session, worktree) = closed(&mut broker, "pending only", |_| {});
        let pool = worktree.parent().unwrap().to_path_buf();
        let common = broker.main_git_common_dir().unwrap();
        let repo = crate::git::GitRepo::discover(broker.main_root()).unwrap();
        let mut pending = None;
        let trashed = crate::checkout_trash::move_worktree_to_trash(
            &repo,
            &common,
            &pool,
            &worktree,
            session.id,
            &mut |_, _, row| {
                pending = Some(row);
                Ok(())
            },
        )
        .unwrap();
        broker
            .record_checkout_trash_row(&trashed.trash_dir, &trashed.entry, pending.unwrap())
            .unwrap();
        assert!(
            !broker.checkout_trash_catchup_needed(Some(host)),
            "an unconfirmed row alone costs no process"
        );

        let entry = trashed_day_old_entry(&mut broker, "deletable");
        assert!(broker.checkout_trash_catchup_needed(Some(host)));
        let waiter = crate::checkout_trash::try_catchup_lane_lock(
            &broker.checkout_trash_repository_lane_lock_path(host),
            broker.main_root(),
        )
        .unwrap()
        .unwrap();
        assert!(broker.checkout_trash_lane_process_present(host));
        assert!(
            !broker.checkout_trash_catchup_needed(Some(host)),
            "a lane process of this repository is alive"
        );
        let second =
            broker.run_checkout_trash_catchup_process(Some(host), None, "important", no_pressure);
        assert!(second.is_empty(), "{second:?}");
        assert!(entry.exists());
        drop(waiter);
        assert!(!broker.checkout_trash_lane_process_present(host));
        assert!(broker.checkout_trash_catchup_needed(Some(host)));
    }

    /// Reproduces 0.8.134 on the busiest repository: the host lane lock
    /// held by something that is not a lane (a probe of an older release,
    /// whose holder line is `pid <n> since <ms>` with no repository) while
    /// a lane starts. The lane must not end `lane_busy`: it waits, retries,
    /// and drains once the lock is free.
    #[test]
    fn a_lane_waits_out_a_holder_that_names_no_repository_and_then_drains() {
        let (owner, _storage, mut broker) = fixture();
        let entry = trashed_day_old_entry(&mut broker, "probe holder");
        let host = owner.path();
        let lane_path = host.join(super::TRASH_CATCHUP_LOCK_FILE);
        let probe = crate::checkout_trash::try_deleter_lock(&lane_path)
            .unwrap()
            .unwrap();
        let holder = crate::checkout_trash::catchup_lane_holder(&lane_path).unwrap();
        assert_eq!(holder.repository, None, "{holder:?}");
        assert_eq!(
            broker.checkout_trash_catchup_lane_state(host),
            super::CatchupLaneState::OtherRepository
        );
        let release = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(1_500));
            drop(probe);
        });

        let laps = broker.run_checkout_trash_catchup_laps(
            Some(host),
            super::TrashCatchupBounds {
                total: Duration::from_secs(30),
                lap_max: Duration::from_secs(20),
                max_laps: 3,
                until_empty: true,
                lane_retry: Some(Duration::from_millis(300)),
            },
            no_pressure,
        );
        release.join().unwrap();

        assert!(laps.len() >= 2, "it waited and retried: {laps:?}");
        assert_eq!(laps[0].end, super::TrashCatchupEnd::LaneBusy);
        assert!(!laps[0].lane_held_by_own_repository);
        let last = laps.last().unwrap();
        assert_eq!(last.end, super::TrashCatchupEnd::CaughtUp, "{laps:?}");
        assert!(last.entries_removed >= 1, "{laps:?}");
        assert!(!entry.exists());
        // A lane empties its holder line when it lets go, so a lock-free
        // reader sees the lane gone.
        assert_eq!(
            crate::checkout_trash::catchup_lane_holder(&lane_path),
            None,
            "the lane cleared its line"
        );
        assert_eq!(
            broker.checkout_trash_catchup_lane_state(host),
            super::CatchupLaneState::Free
        );
    }

    /// A lane killed without running its drop (SIGKILL, a crash, a reboot)
    /// leaves `pid X ... repository A` in the host lane file and in A's
    /// lane-process file. With the locks free, a live unrelated process
    /// that now has pid X must not stop A's deletion: the probes read a free
    /// lock as no lane, so the retirement drain runs, a lane is wanted, and
    /// the lane drains.
    #[test]
    fn a_stale_own_line_with_a_live_unrelated_pid_does_not_stop_deletion() {
        let (owner, _storage, mut broker) = fixture();
        let host = owner.path();
        let stale = format!(
            "pid 1 since 0\nrepository {}\n",
            broker.main_root().display()
        );
        let lane_path = host.join(super::TRASH_CATCHUP_LOCK_FILE);
        let process_path = broker.checkout_trash_repository_lane_lock_path(host);
        std::fs::write(&lane_path, &stale).unwrap();
        std::fs::write(&process_path, &stale).unwrap();
        assert!(
            crate::checkout_trash::catchup_lane_holder(&lane_path)
                .unwrap()
                .alive()
        );

        assert_eq!(
            broker.checkout_trash_catchup_lane_state(host),
            super::CatchupLaneState::Free
        );
        assert!(!broker.checkout_trash_lane_process_present(host));
        let drained_by_retirement = trashed_day_old_entry(&mut broker, "retired");
        let drained =
            broker.retirement_trash_drain(Some(host), Instant::now() + Duration::from_secs(600));
        assert!(!drained.skipped_for_catchup_lane, "{drained:?}");
        assert!(!drained_by_retirement.exists());

        std::fs::write(&lane_path, &stale).unwrap();
        let entry = trashed_day_old_entry(&mut broker, "lane");
        assert!(
            broker.checkout_trash_catchup_needed(Some(host)),
            "a lane is wanted"
        );
        let laps = broker.run_checkout_trash_catchup_process(
            Some(host),
            Some(crate::clock::epoch_ms()),
            "important",
            no_pressure,
        );
        assert_eq!(laps.len(), 1, "{laps:?}");
        assert_eq!(laps[0].end, super::TrashCatchupEnd::CaughtUp);
        assert!(!entry.exists());
    }

    /// Laps follow one another only after a lap that hit its cap, and never
    /// more than the bound.
    #[test]
    fn back_to_back_catchup_laps_are_bounded() {
        let (owner, _storage, mut broker) = fixture();
        let entry = trashed_day_old_entry(&mut broker, "laps");
        let capped = |max_laps| super::TrashCatchupBounds {
            total: Duration::from_secs(60),
            lap_max: Duration::ZERO,
            max_laps,
            until_empty: false,
            lane_retry: None,
        };
        let laps =
            broker.run_checkout_trash_catchup_laps(Some(owner.path()), capped(3), no_pressure);
        assert_eq!(laps.len(), 3, "{laps:?}");
        assert!(
            laps.iter()
                .all(|lap| lap.end == super::TrashCatchupEnd::Cap)
        );
        let one =
            broker.run_checkout_trash_catchup_laps(Some(owner.path()), capped(1), no_pressure);
        assert_eq!(one.len(), 1);
        let no_time = broker.run_checkout_trash_catchup_laps(
            Some(owner.path()),
            super::TrashCatchupBounds {
                total: Duration::ZERO,
                ..capped(3)
            },
            no_pressure,
        );
        assert_eq!(no_time.len(), 1, "the total bounds the laps too");
        assert!(entry.exists());
        // A lap that is not capped (caught up) ends the run.
        let drained = broker.run_checkout_trash_catchup_laps(
            Some(owner.path()),
            super::TrashCatchupBounds {
                lap_max: Duration::from_secs(60),
                ..capped(3)
            },
            no_pressure,
        );
        assert_eq!(drained.len(), 1, "{drained:?}");
        assert_eq!(drained[0].end, super::TrashCatchupEnd::CaughtUp);
        assert!(!entry.exists());
        assert_eq!(
            super::TrashCatchupBounds::worker().max_laps,
            super::TRASH_CATCHUP_MAX_LAPS
        );
    }

    /// While this repository's catch-up lane is live, the retirement run
    /// skips its own drain (counted, the trash left to the lane) instead of
    /// waiting for the deleter lock. Another repository's live lane does not
    /// serve this trash: the drain runs as before.
    #[test]
    fn the_retirement_drain_is_skipped_only_for_this_repositorys_lane() {
        let (owner, _storage, mut broker) = fixture();
        let other = trashed_day_old_entry(&mut broker, "other lane");
        let host = owner.path();
        let lane_path = host.join(super::TRASH_CATCHUP_LOCK_FILE);
        let foreign_root = owner.path().join("another-repository");

        let foreign = crate::checkout_trash::try_catchup_lane_lock(&lane_path, &foreign_root)
            .unwrap()
            .unwrap();
        assert_eq!(
            broker.checkout_trash_catchup_lane_state(host),
            super::CatchupLaneState::OtherRepository
        );
        let drained =
            broker.retirement_trash_drain(Some(host), Instant::now() + Duration::from_secs(600));
        assert!(!drained.skipped_for_catchup_lane, "{drained:?}");
        assert!(
            !other.exists(),
            "drained although another repository's lane is live"
        );
        drop(foreign);

        let entry = trashed_day_old_entry(&mut broker, "own lane");
        let own = crate::checkout_trash::try_catchup_lane_lock(&lane_path, broker.main_root())
            .unwrap()
            .unwrap();
        assert_eq!(
            broker.checkout_trash_catchup_lane_state(host),
            super::CatchupLaneState::ThisRepository
        );
        let started = Instant::now();
        let skipped =
            broker.retirement_trash_drain(Some(host), Instant::now() + Duration::from_secs(600));
        assert!(skipped.skipped_for_catchup_lane, "{skipped:?}");
        assert_eq!(skipped.end_reason(), "skipped_for_catchup_lane");
        assert_eq!(skipped.entries_removed, 0);
        assert!(skipped.entries_pending >= 1);
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "no wait for the deleter lock"
        );
        assert!(entry.exists());
        drop(own);
        assert_eq!(
            broker.checkout_trash_catchup_lane_state(host),
            super::CatchupLaneState::Free
        );
        let drained =
            broker.retirement_trash_drain(Some(host), Instant::now() + Duration::from_secs(600));
        assert!(!drained.skipped_for_catchup_lane, "{drained:?}");
        assert!(!entry.exists());
    }

    /// A worker's lane that finds another repository's lane live notes that
    /// it waits and retries within its time bound instead of giving up; a
    /// holder that sees another repository waiting hands the lane over
    /// between laps instead of chaining the next one.
    #[test]
    fn a_lane_waits_for_another_repositorys_lane_and_the_holder_hands_over() {
        let (owner, _storage, mut broker) = fixture();
        let entry = trashed_day_old_entry(&mut broker, "waiting");
        let host = owner.path();
        let lane_path = host.join(super::TRASH_CATCHUP_LOCK_FILE);
        let waiter_path = host.join(super::TRASH_CATCHUP_WAITER_FILE);
        let foreign_root = owner.path().join("another-repository");

        let foreign = crate::checkout_trash::try_catchup_lane_lock(&lane_path, &foreign_root)
            .unwrap()
            .unwrap();
        let waited = broker.run_checkout_trash_catchup_laps(
            Some(host),
            super::TrashCatchupBounds {
                total: Duration::from_millis(2_500),
                lap_max: Duration::from_secs(60),
                max_laps: 3,
                until_empty: false,
                lane_retry: Some(Duration::from_millis(200)),
            },
            no_pressure,
        );
        assert!(waited.len() >= 2, "retried: {waited:?}");
        assert!(waited.iter().all(|lap| {
            lap.end == super::TrashCatchupEnd::LaneBusy && !lap.lane_held_by_own_repository
        }));
        let note = std::fs::read_to_string(&waiter_path).unwrap();
        assert!(
            note.contains(&broker.main_root().display().to_string()),
            "{note}"
        );
        assert!(entry.exists());
        drop(foreign);

        // Its own lane clears its note; another repository's note makes a
        // capped lap the last one.
        let done = broker.run_checkout_trash_catchup_laps(
            Some(host),
            super::TrashCatchupBounds {
                total: Duration::from_secs(60),
                lap_max: Duration::ZERO,
                max_laps: 3,
                until_empty: false,
                lane_retry: None,
            },
            no_pressure,
        );
        assert_eq!(done.len(), 3, "{done:?}");
        assert!(!waiter_path.exists(), "the lane cleared its own note");
        std::fs::write(
            &waiter_path,
            format!("repository {}\n", foreign_root.display()),
        )
        .unwrap();
        let handed_over = broker.run_checkout_trash_catchup_laps(
            Some(host),
            super::TrashCatchupBounds {
                total: Duration::from_secs(60),
                lap_max: Duration::ZERO,
                max_laps: 3,
                until_empty: false,
                lane_retry: None,
            },
            no_pressure,
        );
        assert_eq!(handed_over.len(), 1, "{handed_over:?}");
        assert_eq!(handed_over[0].end, super::TrashCatchupEnd::Cap);
    }

    /// A catch-up slice stops at once, resumably, at a reading of critical
    /// memory pressure, instead of going on at the floor; the entry stays
    /// recorded and is not counted as failing.
    #[test]
    fn a_catchup_slice_yields_at_once_to_critical_memory_pressure() {
        let (owner, _storage, mut broker) = fixture();
        let entry = trashed_day_old_entry(&mut broker, "yield");
        let lock = owner.path().join(crate::checkout_trash::DELETER_LOCK_FILE);
        let drained = broker.drain_checkout_trash_with(
            Some(&lock),
            Instant::now() + Duration::from_secs(60),
            super::DrainOptions {
                lock_wait: Duration::ZERO,
                yield_on_memory_critical: true,
                sample: critical_memory,
                threads: 1,
            },
        );
        assert!(drained.yielded_to_pressure, "{drained:?}");
        assert_eq!(drained.end_reason(), "pressure");
        assert!(drained.failed.is_empty(), "{drained:?}");
        assert!(entry.exists());
        let rows = broker.checkout_trash_rows();
        let name = entry.file_name().unwrap().to_string_lossy().into_owned();
        let row = rows
            .values()
            .find_map(|entries| entries.get(&name))
            .unwrap();
        assert_eq!(row.failures, 0);
    }

    /// An entry a process still uses is passed over, not waited on: the
    /// entries behind it are deleted in the same run, and it is deleted by a
    /// later run once nothing uses it (its row stays recorded meanwhile).
    #[test]
    fn an_entry_in_use_never_blocks_the_entries_behind_it() {
        let (owner, _storage, mut broker) = fixture();
        let mut moved = Vec::new();
        for label in ["first in use", "second free"] {
            let (session, worktree) = closed(&mut broker, label, |_| {});
            let current = broker.store_ref().session(session.id).unwrap();
            let _lane = super::RetirementLaneScope::enter();
            broker
                .remove_checkout_through_trash(&current, &worktree, true)
                .unwrap();
            moved.push(session.id);
        }
        let entries = broker
            .checkout_trash_rows()
            .into_iter()
            .flat_map(|(dir, entries)| {
                entries
                    .into_iter()
                    .filter(|(_, row)| !row.stripped)
                    .map(move |(name, row)| (dir.join(name), row.session_id))
            })
            .collect::<Vec<_>>();
        assert_eq!(entries.len(), 2, "{entries:?}");
        // Rows are ordered by name, which is the drain's order: the first
        // is the one the drain reaches first.
        let (first, _) = entries[0].clone();
        let (second, _) = entries[1].clone();
        let inside = std::fs::canonicalize(&first).unwrap();
        crate::session_holder::set_process_use_snapshot_for_tests(Some(
            crate::reclaim::OpenFileSnapshot::Complete(vec![crate::reclaim::OpenFileUse {
                pid: std::process::id(),
                command: "shell".into(),
                descriptor: "cwd".into(),
                file_type: Some("DIR".into()),
                path: inside.clone(),
            }]),
        ));
        let lock = owner.path().join(crate::checkout_trash::DELETER_LOCK_FILE);
        let far = Instant::now() + Duration::from_secs(600);

        let passed_over = broker.drain_checkout_trash_with_lock(Some(&lock), far);
        assert_eq!(
            (passed_over.entries_in_use, passed_over.entries_pending),
            (1, 1),
            "{passed_over:?}"
        );
        assert!(passed_over.failed.is_empty(), "{passed_over:?}");
        assert!(inside.exists(), "the entry in use is kept");
        assert!(!second.exists(), "the entry behind it went in the same run");
        let held_name = first.file_name().unwrap().to_string_lossy().into_owned();
        assert_eq!(passed_over.in_use_names, vec![held_name.clone()]);
        // Recorded as passed over, it no longer counts toward "behind",
        // however old it is.
        broker
            .store_ref()
            .meta_set(
                CHECKOUT_RETIREMENT_PROGRESS_KEY,
                &serde_json::to_string(&CheckoutRetirementProgress {
                    trash_in_use_entries: passed_over.in_use_names.clone(),
                    ..CheckoutRetirementProgress::default()
                })
                .unwrap(),
            )
            .unwrap();
        let rows = broker.checkout_trash_rows();
        assert_eq!(broker.checkout_trash_deletable_backlog(&rows).entries, 0);
        assert_eq!(
            crate::checkout_trash::TrashBacklog::of(&rows).entries,
            1,
            "{held_name} still counts for the advice"
        );

        crate::session_holder::set_process_use_snapshot_for_tests(Some(
            crate::reclaim::OpenFileSnapshot::Complete(Vec::new()),
        ));
        let retried = broker.drain_checkout_trash_with_lock(Some(&lock), far);
        assert_eq!(retried.entries_pending, 0, "{retried:?}");
        assert!(!inside.exists(), "retried once nothing uses it");
        assert_eq!(moved.len(), 2);
    }

    /// The drain has its own share of the run: a third, half while the
    /// trash is behind. Phases that ran to the lane's deadline still leave
    /// it that whole share, and phases that end early leave it the rest.
    #[test]
    fn the_drain_keeps_its_own_budget() {
        let window = Duration::from_secs(180);
        let started = Instant::now();
        let deadline = started + window;
        assert_eq!(
            super::retirement_sweep_deadline(started, window, false),
            started + window * 2 / 3
        );
        assert_eq!(
            super::retirement_sweep_deadline(started, window, true),
            started + window / 2,
            "behind, the phases before the drain get half"
        );
        assert_eq!(
            super::trash_drain_deadline(deadline, started + Duration::from_secs(30), window, true),
            deadline,
            "phases that ended early leave the drain the rest of the lane"
        );
        assert_eq!(
            super::trash_drain_deadline(deadline, deadline, window, false),
            deadline + window / 3,
            "phases that overran still leave the drain its share"
        );
        assert_eq!(
            super::trash_drain_deadline(deadline, deadline, window, true),
            deadline + window / 2
        );
        assert_eq!(super::next_trash_growing_runs(2, 10, 11), 3);
        assert_eq!(super::next_trash_growing_runs(2, 10, 10), 2);
        assert_eq!(super::next_trash_growing_runs(2, 10, 9), 0);
    }

    /// `broker status` names a trash backlog a day old, or one that grew
    /// for several runs in a row, and stays quiet otherwise.
    #[test]
    fn status_names_a_trash_backlog_that_is_old_or_growing() {
        let (_owner, _storage, mut broker) = fixture();
        let mut has_advice = |progress: &CheckoutRetirementProgress| {
            broker
                .store_ref()
                .meta_set(
                    CHECKOUT_RETIREMENT_PROGRESS_KEY,
                    &serde_json::to_string(progress).unwrap(),
                )
                .unwrap();
            broker
                .status(crate::clock::epoch_ms())
                .unwrap()
                .advice
                .iter()
                .any(|advice| advice.id == "cleanup.trash-backlog")
        };
        let now = crate::clock::epoch_ms();
        let recent = CheckoutRetirementProgress {
            trash_pending: 40,
            trash_oldest_entry_ms: Some(now - 60_000),
            trash_growing_runs: 1,
            ..CheckoutRetirementProgress::default()
        };
        assert!(!has_advice(&recent));
        assert!(has_advice(&CheckoutRetirementProgress {
            trash_oldest_entry_ms: Some(now - crate::checkout_trash::TRASH_BACKLOG_AGE_MS - 1),
            ..recent.clone()
        }));
        assert!(has_advice(&CheckoutRetirementProgress {
            trash_growing_runs: super::TRASH_GROWING_RUNS_ADVICE_AT,
            ..recent.clone()
        }));
        assert!(!has_advice(&CheckoutRetirementProgress {
            trash_pending: 0,
            trash_growing_runs: super::TRASH_GROWING_RUNS_ADVICE_AT,
            ..recent
        }));
    }

    /// The deleter leaves an entry alone while a process still has its
    /// working directory inside, and deletes it once the process is gone.
    #[test]
    fn the_deleter_never_deletes_an_entry_a_process_still_uses() {
        let (owner, _storage, mut broker) = fixture();
        let (session, worktree) = closed(&mut broker, "still inside", |_| {});
        let current = broker.store_ref().session(session.id).unwrap();
        {
            let _lane = super::RetirementLaneScope::enter();
            broker
                .remove_checkout_through_trash(&current, &worktree, true)
                .unwrap();
        }
        let (trash_dir, entry) = broker
            .checkout_trash_rows()
            .into_iter()
            .flat_map(|(dir, entries)| entries.into_keys().map(move |name| (dir.clone(), name)))
            .next()
            .unwrap();
        let inside = std::fs::canonicalize(trash_dir.join(&entry)).unwrap();
        crate::session_holder::set_process_use_snapshot_for_tests(Some(
            crate::reclaim::OpenFileSnapshot::Complete(vec![crate::reclaim::OpenFileUse {
                pid: std::process::id(),
                command: "shell".into(),
                descriptor: "cwd".into(),
                file_type: Some("DIR".into()),
                path: inside.clone(),
            }]),
        ));
        let lock = owner.path().join(crate::checkout_trash::DELETER_LOCK_FILE);
        let far = Instant::now() + Duration::from_secs(600);

        let held = broker.drain_checkout_trash_with_lock(Some(&lock), far);
        assert_eq!(
            (
                held.entries_removed,
                held.entries_in_use,
                held.entries_pending
            ),
            (0, 1, 1),
            "{held:?}"
        );
        assert!(inside.exists());

        crate::session_holder::set_process_use_snapshot_for_tests(Some(
            crate::reclaim::OpenFileSnapshot::Incomplete {
                reason: "lsof timed out".into(),
                observed: Vec::new(),
            },
        ));
        let unknown = broker.drain_checkout_trash_with_lock(Some(&lock), far);
        assert!(unknown.process_use_unknown, "{unknown:?}");
        assert_eq!(unknown.entries_removed, 0);
        assert!(inside.exists());

        crate::session_holder::set_process_use_snapshot_for_tests(Some(
            crate::reclaim::OpenFileSnapshot::Complete(Vec::new()),
        ));
        let drained = broker.drain_checkout_trash_with_lock(Some(&lock), far);
        assert_eq!(drained.entries_removed, 1, "{drained:?}");
        assert!(!inside.exists());
    }

    /// An open-file observation the run cannot take completely is not a
    /// verdict about any checkout: the lap stops where it needed it, keeps
    /// nothing in memory, says so, and the next run retires it.
    #[test]
    fn an_unavailable_process_observation_stops_the_lap_and_retries() {
        let (_owner, _storage, mut broker) = fixture();
        let (first, first_path) = closed(&mut broker, "first", |_| {});
        let (second, second_path) = closed(&mut broker, "second", |_| {});
        crate::session_holder::set_process_use_snapshot_for_tests(Some(
            crate::reclaim::OpenFileSnapshot::Incomplete {
                reason: "lsof exceeded its time limit".into(),
                observed: Vec::new(),
            },
        ));

        let stalled = run(&mut broker);

        assert!(stalled.process_use_unavailable, "{stalled:#?}");
        assert_eq!(
            stalled.examined, 1,
            "the lap stopped at the first: {stalled:#?}"
        );
        assert_eq!(stalled.kept.get("process_use_unknown"), Some(&1));
        assert!(!stalled.lap_complete);
        assert!(first_path.exists() && second_path.exists());
        assert!(broker.checkout_retirement_keeps().is_empty());
        assert!(
            broker
                .checkout_retirement_progress()
                .process_use_unavailable
        );

        crate::session_holder::set_process_use_snapshot_for_tests(Some(
            crate::reclaim::OpenFileSnapshot::Complete(Vec::new()),
        ));
        let resumed = run(&mut broker);
        assert_eq!(resumed.retired_clean, 2, "{resumed:#?}");
        assert!(is_cleaned(&broker, first.id) && is_cleaned(&broker, second.id));
        assert!(
            !broker
                .checkout_retirement_progress()
                .process_use_unavailable
        );
    }

    /// What an abandoned-merge fixture left behind.
    struct AbandonedMerge {
        session: crate::Session,
        worktree: PathBuf,
        session_head: String,
        staged_blob: String,
    }

    /// Set `path`'s modification time two days back.
    fn two_days_old(path: &Path) {
        std::fs::File::options()
            .write(true)
            .open(path)
            .unwrap()
            .set_modified(std::time::SystemTime::now() - Duration::from_secs(48 * 3_600))
            .unwrap();
    }

    /// A closed session left mid-merge: a conflicted file, an untracked
    /// file, and a file staged then edited again (its staged version lives
    /// only in the index). Every marker, the index, the reflog and the
    /// changed files are two days old, and so is the session's activity.
    fn abandoned_merge(broker: &mut crate::Broker) -> AbandonedMerge {
        let root = broker.main_root().to_path_buf();
        let mut session_head = String::new();
        let mut staged_blob = String::new();
        let (session, worktree) = closed(broker, "abandoned merge", |worktree| {
            std::fs::write(worktree.join("base.txt"), "session side\n").unwrap();
            git(worktree, &["commit", "-qam", "session side"]);
            session_head = git(worktree, &["rev-parse", "HEAD"]).trim().to_string();
            std::fs::write(root.join("base.txt"), "main side\n").unwrap();
            git(&root, &["commit", "-qam", "main side"]);
            assert!(
                !git_status(worktree, &["merge", "main"]),
                "the merge conflicts"
            );
            std::fs::write(worktree.join("scratch.txt"), "untracked notes\n").unwrap();
            std::fs::write(worktree.join("extra.txt"), "staged version\n").unwrap();
            git(worktree, &["add", "extra.txt"]);
            staged_blob = git(worktree, &["rev-parse", ":extra.txt"])
                .trim()
                .to_string();
            std::fs::write(worktree.join("extra.txt"), "edited after staging\n").unwrap();
        });
        let git_dir = crate::git::checked_worktree_git_dir(&worktree)
            .unwrap()
            .unwrap();
        for path in [
            git_dir.join("MERGE_HEAD"),
            git_dir.join("index"),
            git_dir.join("logs/HEAD"),
            worktree.join("base.txt"),
            worktree.join("scratch.txt"),
            worktree.join("extra.txt"),
        ] {
            if path.exists() {
                two_days_old(&path);
            }
        }
        let old = crate::clock::epoch_ms() - 48 * 3_600_000;
        broker
            .store()
            .connection()
            .execute(
                "UPDATE sessions SET last_activity_at = ?1, closed_at = ?1 WHERE id = ?2",
                rusqlite::params![old, session.id],
            )
            .unwrap();
        AbandonedMerge {
            session,
            worktree,
            session_head,
            staged_blob,
        }
    }

    /// The operation archives written for `session_id`.
    fn operation_archive(broker: &crate::Broker, session_id: i64) -> Option<PathBuf> {
        archives(broker, session_id).into_iter().find(|path| {
            path.file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.contains("-operation-"))
        })
    }

    /// A closed session's merge abandoned past the threshold is archived
    /// (operation state, raw index, conflicted files, and a pack of every
    /// object only the index held) and its checkout retired. After `git gc`
    /// prunes everything unreachable, the archive restores every staged and
    /// unmerged blob.
    #[test]
    #[ignore = "exercises the archive or plan path that retirement no longer takes; phase 5 deletes or rewrites it"]
    fn an_abandoned_merge_is_archived_with_its_state_then_retired() {
        use std::os::unix::fs::PermissionsExt;
        let (_owner, _storage, mut broker) = fixture();
        let root = broker.main_root().to_path_buf();
        let fixture = abandoned_merge(&mut broker);
        let (session, worktree) = (&fixture.session, &fixture.worktree);

        let report = run(&mut broker);

        assert_eq!(report.retired_operation_archived, 1, "{report:#?}");
        assert!(retired_away(worktree));
        assert!(is_cleaned(&broker, session.id));
        let archive = operation_archive(&broker, session.id).expect("an operation archive");
        assert!(archive.join("git-state/MERGE_HEAD").is_file());
        assert!(archive.join("git-state/index").is_file());
        assert!(
            std::fs::read_to_string(archive.join("worktree/base.txt"))
                .unwrap()
                .contains("<<<<<<<"),
            "the conflicted file is archived as it was"
        );
        assert_eq!(
            std::fs::read_to_string(archive.join("worktree/extra.txt")).unwrap(),
            "edited after staging\n"
        );
        assert!(archive.join("README.md").is_file());
        assert!(archive.join("manifest.json").is_file());
        let mode = |path: &Path| std::fs::metadata(path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&archive), 0o700);
        assert_eq!(
            mode(archive.parent().unwrap()),
            0o700,
            "the archive root is private"
        );
        assert_eq!(mode(&archive.join("worktree/scratch.txt")), 0o600);
        // The session's own commit is pinned.
        git(
            &root,
            &[
                "rev-parse",
                "--verify",
                &format!(
                    "refs/aethyme/retired/{}/{}",
                    session.id, fixture.session_head
                ),
            ],
        );
        assert_eq!(
            broker
                .checkout_retirement_progress()
                .abandoned_operations_archived,
            1
        );
        assert!(
            !broker
                .checkout_retirement_in_progress()
                .contains(&session.id)
        );
        let view = broker.status(crate::clock::epoch_ms()).unwrap();
        assert!(
            view.advice
                .iter()
                .any(|advice| advice.id == "cleanup.retire-abandoned-operations-archived")
        );

        // Nothing but the archive holds the staged version once Git prunes.
        git(&root, &["reflog", "expire", "--expire=now", "--all"]);
        git(&root, &["gc", "--prune=now", "-q"]);
        assert!(
            !git_status(&root, &["cat-file", "-e", &fixture.staged_blob]),
            "pruned from the repository"
        );
        let pack_dir = root.join(".git/objects/pack");
        for entry in std::fs::read_dir(archive.join("objects")).unwrap() {
            let path = entry.unwrap().path();
            let name = path.file_name().unwrap().to_str().unwrap().to_string();
            if name.ends_with(".pack") || name.ends_with(".idx") {
                std::fs::copy(&path, pack_dir.join(&name)).unwrap();
            }
        }
        assert!(git_status(&root, &["cat-file", "-e", &fixture.staged_blob]));
        let mut listing = Command::new("git");
        for (key, _) in std::env::vars_os() {
            if key.to_string_lossy().starts_with("GIT_") {
                listing.env_remove(key);
            }
        }
        let output = listing
            .env("GIT_INDEX_FILE", archive.join("git-state/index"))
            .args(["ls-files", "--stage"])
            .current_dir(&root)
            .output()
            .unwrap();
        assert!(output.status.success());
        let entries = String::from_utf8(output.stdout).unwrap();
        let stages = entries
            .lines()
            .map(|line| line.split_whitespace().nth(1).unwrap().to_string())
            .collect::<Vec<_>>();
        assert!(
            stages.len() >= 4,
            "three conflict stages and the staged file: {entries}"
        );
        for id in stages {
            assert!(
                git_status(&root, &["cat-file", "-e", &id]),
                "{id} reads back"
            );
        }
    }

    /// A working file edited recently keeps the checkout, however old the
    /// merge markers are: someone may be resolving the conflicts.
    #[test]
    fn a_recently_edited_working_file_keeps_an_old_merge() {
        let (_owner, _storage, mut broker) = fixture();
        let fixture = abandoned_merge(&mut broker);
        std::fs::write(fixture.worktree.join("scratch.txt"), "still working\n").unwrap();

        let report = run(&mut broker);

        assert_eq!(
            report.kept.get("operation_in_progress"),
            Some(&1),
            "{report:#?}"
        );
        assert!(fixture.worktree.join("scratch.txt").is_file());
        assert!(operation_archive(&broker, fixture.session.id).is_none());
    }

    /// An edit between the copy and the move keeps the checkout (the edit
    /// would otherwise reach only the trash) and forgets the keep.
    #[test]
    #[ignore = "exercises the archive or plan path that retirement no longer takes; phase 5 deletes or rewrites it"]
    fn an_edit_between_the_copy_and_the_move_keeps_the_checkout() {
        let (_owner, _storage, mut broker) = fixture();
        let fixture = abandoned_merge(&mut broker);
        let scratch = fixture.worktree.join("scratch.txt");
        let edited = scratch.clone();
        super::BEFORE_OPERATION_MOVE.with(|hook| {
            *hook.borrow_mut() = Some(Box::new(move || {
                std::fs::write(&edited, "edited after the copy\n").unwrap();
            }));
        });
        let report = run(&mut broker);
        super::BEFORE_OPERATION_MOVE.with(|hook| *hook.borrow_mut() = None);

        assert_eq!(
            report.kept.get("changed_after_archive"),
            Some(&1),
            "{report:#?}"
        );
        assert_eq!(
            std::fs::read_to_string(&scratch).unwrap(),
            "edited after the copy\n"
        );
        assert!(!is_cleaned(&broker, fixture.session.id));
        assert!(
            !broker
                .checkout_retirement_keeps()
                .contains_key(&fixture.session.id)
        );
    }

    /// A partial operation archive older than a day whose creator is gone
    /// is swept; a recent one and a finished archive are left alone, and
    /// the storage ledger never reads either partial as an archive.
    #[test]
    fn stale_partial_operation_archives_are_swept_once_their_creator_is_gone() {
        let root = tempfile::tempdir().unwrap();
        let now = crate::clock::epoch_ms();
        let gone_pid = i32::MAX;
        let stale = root.path().join(format!(
            ".partial-operation-7-{}-{gone_pid}-1-ab",
            now - 48 * 3_600_000
        ));
        let fresh = root
            .path()
            .join(format!(".partial-operation-7-{now}-{gone_pid}-1-cd"));
        let finished = root.path().join("7-operation-0123456789ab-ef");
        for directory in [&stale, &fresh, &finished] {
            std::fs::create_dir_all(directory).unwrap();
            std::fs::write(directory.join("ids.txt"), "x\n").unwrap();
        }

        assert_eq!(
            super::super::retire_operation::sweep_stale_partials(root.path()),
            1
        );
        assert!(!stale.exists());
        assert!(fresh.exists() && finished.exists());
        assert!(crate::storage_ledger::is_partial_archive_name(
            fresh.file_name().unwrap().to_str().unwrap()
        ));
        assert!(crate::storage_ledger::is_partial_archive_name(
            "12.retirement-v6.partial"
        ));
        assert!(!crate::storage_ledger::is_partial_archive_name(
            "7-operation-0123456789ab-ef"
        ));
    }

    /// A plan refusal is remembered with the refusing step's own words,
    /// which `broker gc plan --json` shows per session.
    #[test]
    #[ignore = "exercises the archive or plan path that retirement no longer takes; phase 5 deletes or rewrites it"]
    fn a_plan_refusal_keeps_its_reason_for_the_gc_plan() {
        let (_owner, _storage, mut broker) = fixture();
        let (session, worktree) = closed(&mut broker, "nested repository", |worktree| {
            let nested = worktree.join("nested");
            std::fs::create_dir_all(&nested).unwrap();
            git(&nested, &["init", "-q"]);
        });

        let report = run(&mut broker);

        assert_eq!(report.kept.get("plan_refused"), Some(&1), "{report:#?}");
        assert!(worktree.exists());
        let keeps = broker.checkout_retirement_keep_report();
        let keep = keeps
            .iter()
            .find(|keep| keep.session_id == session.id)
            .expect("remembered");
        assert_eq!(keep.reason, "plan_refused");
        assert!(
            keep.detail
                .as_deref()
                .is_some_and(|detail| !detail.trim().is_empty()),
            "{keep:?}"
        );
    }

    /// An ignored directory nothing catalogues as regenerable no longer
    /// refuses the plan: its files are archived and the checkout retired.
    #[test]
    #[ignore = "exercises the archive or plan path that retirement no longer takes; phase 5 deletes or rewrites it"]
    fn an_unknown_ignored_directory_is_archived_then_retired() {
        let (_owner, _storage, mut broker) = fixture();
        let root = broker.main_root().to_path_buf();
        std::fs::create_dir_all(root.join(".git/info")).unwrap();
        std::fs::write(root.join(".git/info/exclude"), "/tool-notes/\n").unwrap();
        let (session, worktree) = closed(&mut broker, "ignored directory", |worktree| {
            std::fs::create_dir_all(worktree.join("tool-notes/quality")).unwrap();
            std::fs::write(worktree.join("tool-notes/quality/index.json"), "{}\n").unwrap();
        });

        let report = run(&mut broker);

        assert_eq!(report.retired_archived, 1, "{report:#?}");
        assert!(retired_away(&worktree));
        let archive = archives(&broker, session.id).into_iter().next().unwrap();
        assert_eq!(
            std::fs::read_to_string(archive.join("ignored/tool-notes/quality/index.json")).unwrap(),
            "{}\n"
        );
    }

    /// A worktree its user locked is kept, never removed synchronously by
    /// Git inside the lane.
    #[test]
    fn a_refused_trash_move_keeps_the_checkout() {
        let (_owner, _storage, mut broker) = fixture();
        let (session, worktree) = closed(&mut broker, "user locked", |_| {});
        let root = broker.main_root().to_path_buf();
        git(
            &root,
            &[
                "worktree",
                "lock",
                "--reason",
                "mine",
                worktree.to_str().unwrap(),
            ],
        );
        let report = run(&mut broker);
        assert_eq!(report.kept.get("worktree_locked"), Some(&1), "{report:#?}");
        assert!(worktree.join("base.txt").exists());
        assert!(!is_cleaned(&broker, session.id));
        assert!(
            broker.checkout_retirement_owns(session.id),
            "the old lanes skip it"
        );
    }

    /// A commit only the checkout's reflog reaches is pinned under a ref
    /// before the registration (and its reflog) goes.
    #[test]
    #[ignore = "exercises the archive or plan path that retirement no longer takes; phase 5 deletes or rewrites it"]
    fn a_reflog_only_commit_is_pinned_before_retirement() {
        let (_owner, _storage, mut broker) = fixture();
        let mut lost = String::new();
        let (session, worktree) = closed(&mut broker, "reflog only", |worktree| {
            std::fs::write(worktree.join("work.txt"), "only in the reflog\n").unwrap();
            git(worktree, &["add", "work.txt"]);
            git(worktree, &["commit", "-qm", "soon unreachable"]);
            lost = git(worktree, &["rev-parse", "HEAD"]).trim().to_string();
            git(worktree, &["reset", "-q", "--hard", "HEAD~1"]);
        });

        let report = run(&mut broker);

        assert_eq!(report.retired_clean, 1, "{report:#?}");
        assert!(retired_away(&worktree));
        let root = broker.main_root().to_path_buf();
        let pinned = git(
            &root,
            &[
                "rev-parse",
                &format!("refs/aethyme/retired/{}/{lost}", session.id),
            ],
        );
        assert_eq!(pinned.trim(), lost);
    }

    /// A commit reset away in the checkout (only its HEAD reflog names it)
    /// and a commit only a per-worktree bisect ref points at both survive
    /// retirement, `reflog expire` and `gc --prune=now`: they are pinned.
    #[test]
    #[ignore = "exercises the archive or plan path that retirement no longer takes; phase 5 deletes or rewrites it"]
    fn reflog_and_bisect_ref_commits_survive_retirement_and_gc() {
        let (_owner, _storage, mut broker) = fixture();
        let mut reset_away = String::new();
        let mut bisect_only = String::new();
        let (session, worktree) = closed(&mut broker, "reflog and bisect", |worktree| {
            std::fs::write(worktree.join("work.txt"), "reset away\n").unwrap();
            git(worktree, &["add", "work.txt"]);
            git(worktree, &["commit", "-qm", "soon reset away"]);
            reset_away = git(worktree, &["rev-parse", "HEAD"]).trim().to_string();
            git(worktree, &["reset", "-q", "--hard", "HEAD~1"]);
            let tree = git(worktree, &["rev-parse", "HEAD^{tree}"])
                .trim()
                .to_string();
            bisect_only = git(
                worktree,
                &[
                    "commit-tree",
                    "-p",
                    "HEAD",
                    "-m",
                    "only a bisect ref",
                    &tree,
                ],
            )
            .trim()
            .to_string();
            git(worktree, &["update-ref", "refs/bisect/bad", &bisect_only]);
        });

        let report = run(&mut broker);

        assert_eq!(report.retired_clean, 1, "{report:#?}");
        assert!(retired_away(&worktree));
        let root = broker.main_root().to_path_buf();
        git(&root, &["reflog", "expire", "--expire=now", "--all"]);
        git(&root, &["gc", "--prune=now", "-q"]);
        for commit in [&reset_away, &bisect_only] {
            assert!(
                git_status(&root, &["cat-file", "-e", &format!("{commit}^{{commit}}")]),
                "{commit} survived"
            );
            git(
                &root,
                &[
                    "rev-parse",
                    "--verify",
                    &format!("refs/aethyme/retired/{}/{commit}", session.id),
                ],
            );
        }
    }

    /// A detached HEAD's commit is pinned even when the worktree has no
    /// HEAD reflog, and the missing reflog is recorded.
    #[test]
    fn a_detached_head_without_a_reflog_is_pinned() {
        let (_owner, _storage, mut broker) = fixture();
        let mut detached = String::new();
        let (session, worktree) = closed(&mut broker, "detached no reflog", |worktree| {
            git(worktree, &["checkout", "-q", "--detach"]);
            std::fs::write(worktree.join("detached.txt"), "only HEAD\n").unwrap();
            git(worktree, &["add", "detached.txt"]);
            git(worktree, &["commit", "-qm", "detached work"]);
            detached = git(worktree, &["rev-parse", "HEAD"]).trim().to_string();
        });
        let git_dir = crate::git::checked_worktree_git_dir(&worktree)
            .unwrap()
            .unwrap();
        std::fs::remove_file(git_dir.join("logs/HEAD")).unwrap();
        let recorder = crate::phase_telemetry::Recorder::default();
        {
            let _installed = crate::phase_telemetry::install(recorder.clone());
            broker
                .pin_reflog_only_commits(session.id, &worktree)
                .unwrap();
        }
        assert_eq!(
            recorder
                .totals()
                .1
                .get("checkout_trash_worktree_reflog_missing")
                .copied(),
            Some(1)
        );
        git(
            broker.main_root(),
            &[
                "rev-parse",
                "--verify",
                &format!("refs/aethyme/retired/{}/{detached}", session.id),
            ],
        );
    }

    /// More candidates than the per-checkout cap keeps the checkout, with
    /// the reason remembered for `broker gc plan --json`.
    #[test]
    #[ignore = "exercises the archive or plan path that retirement no longer takes; phase 5 deletes or rewrites it"]
    fn too_many_pin_candidates_keep_the_checkout_with_the_reason() {
        let (_owner, _storage, mut broker) = fixture();
        let (session, worktree) = closed(&mut broker, "huge reflog", |_| {});
        let git_dir = crate::git::checked_worktree_git_dir(&worktree)
            .unwrap()
            .unwrap();
        let mut reflog = std::fs::read_to_string(git_dir.join("logs/HEAD")).unwrap_or_default();
        for index in 0..=RETIRE_PIN_CANDIDATES_MAX {
            let id = format!("{:040x}", index + 1);
            reflog.push_str(&format!(
                "{id} {id} Retire test <r@example.invalid> 0 +0000\tfake\n"
            ));
        }
        std::fs::write(git_dir.join("logs/HEAD"), reflog).unwrap();

        let report = run(&mut broker);

        assert_eq!(report.kept.get("trash_refused"), Some(&1), "{report:#?}");
        assert!(worktree.join("base.txt").exists());
        let keep = broker
            .checkout_retirement_keep_report()
            .into_iter()
            .find(|keep| keep.session_id == session.id)
            .expect("remembered");
        assert!(
            keep.detail
                .as_deref()
                .is_some_and(|detail| detail.contains(&RETIRE_PIN_CANDIDATES_MAX.to_string())),
            "{keep:?}"
        );
    }

    /// A kept checkout is not planned again every lap; a change to its
    /// index lifts the remembered keep at once.
    #[test]
    #[ignore = "exercises the archive or plan path that retirement no longer takes; phase 5 deletes or rewrites it"]
    fn a_remembered_keep_skips_until_the_checkout_changes() {
        let (_owner, _storage, mut broker) = fixture();
        let (session, worktree) = closed(&mut broker, "remembered", |worktree| {
            std::fs::write(worktree.join("notes.txt"), "more than one byte\n").unwrap();
        });
        let _cap = retire_archive_cap_for_test(1);
        let first = run(&mut broker);
        assert_eq!(first.kept.get("archive_too_large"), Some(&1), "{first:#?}");

        let second = run(&mut broker);
        assert_eq!(second.keep_memo_skips, 1, "{second:#?}");
        assert_eq!(second.examined, 0);

        git(&worktree, &["add", "notes.txt"]);
        let third = run(&mut broker);
        assert_eq!(third.keep_memo_skips, 0, "{third:#?}");
        assert_eq!(third.examined, 1);
        assert!(broker.checkout_retirement_owns(session.id));
    }

    /// A session whose checkout is in the trash but whose cleaned record was
    /// lost is recorded as cleaned, not skipped forever.
    #[test]
    fn a_trashed_session_missing_its_cleaned_record_is_reconciled() {
        let (owner, _storage, mut broker) = fixture();
        let (session, worktree) = closed(&mut broker, "lost record", |_| {});
        std::fs::rename(&worktree, owner.path().join("gone")).unwrap();
        broker
            .record_checkout_trash_row(
                &owner.path().join("pool/.aethyme-checkout-trash"),
                "0000000000001-1-1-1",
                crate::checkout_trash::TrashRow {
                    device: 1,
                    inode: 1,
                    session_id: session.id,
                    failures: 0,
                    pending: false,
                    creator_pid: 0,
                    creator_started_ms: 0,
                    stripped: false,
                    scratch: false,
                    verification: false,
                    identity_mismatch: None,
                    environments_pending: false,
                },
            )
            .unwrap();
        let report = run(&mut broker);
        assert_eq!(report.reconciled_trashed, 1, "{report:#?}");
        assert!(is_cleaned(&broker, session.id));
    }

    /// The deleter never runs without the host-wide lock: held elsewhere,
    /// or unavailable, it deletes nothing (no weaker fallback lock).
    #[test]
    fn the_deleter_never_runs_without_the_host_lock() {
        let (owner, _storage, mut broker) = fixture();
        let (session, worktree) = closed(&mut broker, "locked out", |_| {});
        let current = broker.store_ref().session(session.id).unwrap();
        let _lane = super::RetirementLaneScope::enter();
        broker
            .remove_checkout_through_trash(&current, &worktree, true)
            .unwrap();
        let lock = owner.path().join(crate::checkout_trash::DELETER_LOCK_FILE);
        let held = crate::checkout_trash::try_deleter_lock(&lock)
            .unwrap()
            .unwrap();
        let far = Instant::now() + Duration::from_secs(600);

        let busy = broker.drain_checkout_trash_with_lock(Some(&lock), far);
        let unavailable = broker.drain_checkout_trash_with_lock(None, far);
        drop(held);
        let drained = broker.drain_checkout_trash_with_lock(Some(&lock), far);

        assert_eq!((busy.entries_removed, busy.entries_pending), (0, 1));
        assert_eq!(
            (unavailable.entries_removed, unavailable.entries_pending),
            (0, 1)
        );
        assert_eq!(drained.entries_removed, 1, "{drained:?}");
    }

    /// Submit's verification slot goes into the trash with one rename: the
    /// path is free for the next submit at once, the row is `stripped` (not
    /// the session's checkout), and the paced deleter removes it.
    #[test]
    fn a_verification_slot_is_moved_into_the_trash() {
        let (owner, _storage, mut broker) = fixture();
        let session = broker.start_worktree("submitting", None).unwrap();
        let main = broker.main_root().to_path_buf();
        let head = broker.repo_handle().head_commit().unwrap();
        let mut slot =
            crate::verification::ExactTreeVerificationSlot::acquire(&main, "merge-sim").unwrap();
        let checkout = slot.materialize(broker.repo_handle(), &head).unwrap();
        std::fs::write(checkout.root().join("gate-output.log"), "built\n").unwrap();
        let path = slot.path().to_path_buf();

        assert!(broker.trash_verification_slot_with_temporary_root(
            &path,
            session.id,
            Path::new("/no-such-temporary-root")
        ));
        assert!(!path.exists(), "the slot's path is free at once");
        let rows = broker
            .checkout_trash_rows()
            .into_values()
            .flat_map(|entries| entries.into_values())
            .collect::<Vec<_>>();
        assert_eq!(rows.len(), 1, "{rows:?}");
        assert!(rows[0].stripped && !rows[0].pending && rows[0].session_id == session.id);
        assert!(
            !broker.checkout_in_trash(session.id),
            "a verification slot is never the session's checkout"
        );
        // The slot materializes again at the same path.
        slot.cleanup();
        let again = slot.materialize(broker.repo_handle(), &head).unwrap();
        assert!(again.root().join("base.txt").exists());
        slot.cleanup();

        let lock = owner.path().join(crate::checkout_trash::DELETER_LOCK_FILE);
        let drained = broker
            .drain_checkout_trash_with_lock(Some(&lock), Instant::now() + Duration::from_secs(600));
        assert_eq!(drained.entries_removed, 1, "{drained:?}");
    }

    /// A slot the gates give back while they wait goes into the trash with
    /// one rename and its trash row, through the same path as a submit's
    /// final slot, and the gate's re-acquire then materializes the same
    /// commit at that slot path again.
    #[test]
    fn a_slot_handed_back_by_the_gates_is_trashed_and_taken_again_in_place() {
        use crate::gates::VerificationSlotHandoff as _;
        let (_owner, _storage, mut broker) = fixture();
        let session = broker.start_worktree("handing a slot back", None).unwrap();
        let main = broker.main_root().to_path_buf();
        let head = broker.repo_handle().head_commit().unwrap();
        let plan = crate::verification::default_worktree_root_plan(&main);
        let mut slot = crate::verification::ExactTreeVerificationSlot::acquire_pooled_until(
            &main,
            "handoff-trash",
            1,
            &plan,
            Duration::MAX,
            &mut |_, _| false,
        )
        .unwrap();
        let checkout = slot
            .as_mut()
            .unwrap()
            .materialize(broker.repo_handle(), &head)
            .unwrap();
        std::fs::write(checkout.root().join("gate-output.log"), "built\n").unwrap();
        let path = slot.as_ref().unwrap().path().to_path_buf();
        let canonical = path.canonicalize().unwrap();
        let trash = broker.verification_slot_trasher_with_temporary_root(
            session.id,
            PathBuf::from("/no-such-temporary-root"),
        );
        let handoff = crate::verification::PooledSlotHandoff::new(
            &mut slot,
            &main,
            "handoff-trash",
            1,
            &plan,
            &head,
            None,
        )
        .with_trash(&trash);

        handoff.release(broker.store_ref());
        assert!(
            !path.exists(),
            "the released slot's checkout was not moved away"
        );
        let rows = broker
            .checkout_trash_rows()
            .into_values()
            .flat_map(|entries| entries.into_values())
            .collect::<Vec<_>>();
        assert_eq!(rows.len(), 1, "{rows:?}");
        assert!(rows[0].stripped && !rows[0].pending && rows[0].session_id == session.id);

        let again = handoff
            .reacquire(&mut || {})
            .unwrap()
            .expect("the only slot was free again");
        assert_eq!(again.root().canonicalize().unwrap(), canonical);
        assert!(again.root().join("base.txt").exists());
        assert!(
            !again.root().join("gate-output.log").exists(),
            "the re-acquired checkout kept the released one's output"
        );
        assert_eq!(handoff.counts(), (1, 1));
        assert!(slot.is_some(), "the slot taken again is the caller's");
    }

    /// Two submits in a row reuse one slot path, each moving it into the
    /// trash; a slot directory deleted behind the broker's back (its Git
    /// registration left) still materializes again; a slot in the
    /// temporary-directory fallback keeps Git's removal.
    #[test]
    fn verification_slots_are_reused_across_trash_moves_and_leftovers() {
        let (owner, _storage, mut broker) = fixture();
        let session = broker.start_worktree("submitting twice", None).unwrap();
        let main = broker.main_root().to_path_buf();
        let head = broker.repo_handle().head_commit().unwrap();
        let mut slot =
            crate::verification::ExactTreeVerificationSlot::acquire(&main, "merge-sim").unwrap();
        let path = slot.path().to_path_buf();
        for _ in 0..2 {
            slot.materialize(broker.repo_handle(), &head).unwrap();
            assert!(broker.trash_verification_slot_with_temporary_root(
                &path,
                session.id,
                Path::new("/no-such-temporary-root")
            ));
            assert!(!path.exists());
        }
        let rows = broker
            .checkout_trash_rows()
            .into_values()
            .flat_map(|entries| entries.into_values())
            .collect::<Vec<_>>();
        assert_eq!(rows.len(), 2, "{rows:?}");
        assert!(rows.iter().all(|row| row.verification && row.stripped));

        // The leftover after a failed registration removal: the directory
        // is gone, Git still lists it.
        slot.materialize(broker.repo_handle(), &head).unwrap();
        std::fs::remove_dir_all(&path).unwrap();
        let again = slot.materialize(broker.repo_handle(), &head).unwrap();
        assert!(again.root().join("base.txt").exists());
        slot.cleanup();

        let lock = owner.path().join(crate::checkout_trash::DELETER_LOCK_FILE);
        let drained = broker
            .drain_checkout_trash_with_lock(Some(&lock), Instant::now() + Duration::from_secs(600));
        assert_eq!(drained.entries_removed, 2, "{drained:?}");
        assert_eq!(drained.verification_entries_removed, 2);
        assert_eq!(
            (drained.stripped_entries_removed, drained.stripped_bytes),
            (0, 0),
            "verification slots never count as strip"
        );

        // The slot fixtures here live in the temporary fallback themselves:
        // the public entry point keeps Git's removal for them.
        slot.materialize(broker.repo_handle(), &head).unwrap();
        let in_temporary =
            slot_is_under_temporary_root(&path, &std::env::temp_dir().join("aethyme-run"));
        assert_eq!(
            !broker.trash_verification_slot(&path, session.id),
            in_temporary
        );
        let elsewhere = std::env::temp_dir().join("aethyme-run/key/merge-sim/slot");
        assert!(!broker.trash_verification_slot(&elsewhere, session.id));
        slot.cleanup();
    }

    /// Rows whose trash directory's parent vanished (a temporary directory a
    /// reboot cleared) are dropped: nothing is left to delete.
    #[test]
    fn rows_of_a_vanished_trash_are_dropped() {
        let (owner, _storage, broker) = fixture();
        let pool = owner.path().join("vanishing-pool");
        std::fs::create_dir_all(&pool).unwrap();
        let trash = crate::checkout_trash::open_trash(&pool).unwrap();
        let trash_dir = trash.path().to_path_buf();
        drop(trash);
        broker
            .record_checkout_trash_row(
                &trash_dir,
                &crate::checkout_trash::new_entry_name(7),
                crate::checkout_trash::TrashRow {
                    device: 1,
                    inode: 2,
                    session_id: 7,
                    failures: 0,
                    pending: false,
                    creator_pid: 0,
                    creator_started_ms: 0,
                    stripped: true,
                    scratch: false,
                    verification: true,
                    identity_mismatch: None,
                    environments_pending: false,
                },
            )
            .unwrap();
        std::fs::remove_dir_all(&pool).unwrap();
        let lock = owner.path().join(crate::checkout_trash::DELETER_LOCK_FILE);
        let drained = broker
            .drain_checkout_trash_with_lock(Some(&lock), Instant::now() + Duration::from_secs(600));
        assert_eq!(drained.vanished_rows_dropped, 1, "{drained:?}");
        assert!(
            broker
                .checkout_trash_rows()
                .values()
                .all(std::collections::BTreeMap::is_empty),
            "{:?}",
            broker.checkout_trash_rows()
        );
    }

    /// An automatic close with time left retires the checkout inline.
    #[test]
    fn a_close_with_time_left_retires_inline() {
        let (_owner, _storage, mut broker) = fixture();
        let (session, worktree) = closed(&mut broker, "inline", |_| {});
        broker
            .retire_inline_after_close(session.id, Some(Instant::now() + Duration::from_secs(600)));
        assert!(retired_away(&worktree));
        assert!(is_cleaned(&broker, session.id));
    }

    /// `start --reuse` on a retired checkout recreates it from the session
    /// branch; one with archived leftovers is restored from its archive.
    #[test]
    fn a_retired_checkout_is_recreated_for_reuse() {
        let (_owner, _storage, mut broker) = fixture();
        broker
            .store_ref()
            .meta_set(super::super::retire_deadline::FORCE_ENABLED_KEY, "true")
            .unwrap();
        let (clean, clean_path) = closed(&mut broker, "reuse clean", |_| {});
        let (dirty, dirty_path) = closed(&mut broker, "reuse dirty", |worktree| {
            std::fs::write(worktree.join("notes.txt"), "leftover\n").unwrap();
        });
        let report = run(&mut broker);
        assert_eq!(report.retired_clean, 2, "{report:#?}");
        assert!(is_cleaned(&broker, clean.id) && is_cleaned(&broker, dirty.id));

        assert!(broker.recreate_retired_checkout(&clean_path).unwrap());
        assert!(clean_path.join("base.txt").exists());
        assert!(broker.recreate_retired_checkout(&dirty_path).unwrap());
        assert_eq!(
            std::fs::read_to_string(dirty_path.join("notes.txt")).unwrap(),
            "leftover\n"
        );
        // Idempotent: a checkout that is back is left alone.
        assert!(!broker.recreate_retired_checkout(&dirty_path).unwrap());
    }

    /// Recreating a retired checkout takes the lifecycle claim: while
    /// another holder has it, nothing is created.
    #[test]
    fn recreating_a_retired_checkout_takes_the_lifecycle_claim() {
        let (_owner, _storage, mut broker) = fixture();
        let (_session, path) = closed(&mut broker, "claimed", |_| {});
        assert_eq!(run(&mut broker).retired_clean, 1);
        let held = broker
            .try_claim_worktree_lifecycle("retire")
            .unwrap()
            .unwrap();
        let error = broker
            .recreate_retired_checkout(&path)
            .unwrap_err()
            .to_string();
        assert!(error.contains("lifecycle"), "{error}");
        assert!(!path.exists());
        drop(held);
        assert!(broker.recreate_retired_checkout(&path).unwrap());
    }

    /// A retired-commit pin expires once another ref holds its commit, is
    /// counted in status meanwhile, and is never pruned otherwise.
    #[test]
    fn retired_commit_pins_expire_only_when_held_elsewhere_or_old() {
        let (_owner, _storage, mut broker) = fixture();
        let mut lost = String::new();
        let (session, worktree) = closed(&mut broker, "pinned", |worktree| {
            std::fs::write(worktree.join("work.txt"), "only in the reflog\n").unwrap();
            git(worktree, &["add", "work.txt"]);
            git(worktree, &["commit", "-qm", "soon unreachable"]);
            lost = git(worktree, &["rev-parse", "HEAD"]).trim().to_string();
            git(worktree, &["reset", "-q", "--hard", "HEAD~1"]);
        });
        // Retirement leaves the pins to the snapshot now; the pins older
        // releases wrote are what this prunes.
        broker
            .pin_reflog_only_commits(session.id, &worktree)
            .unwrap();
        assert_eq!(run(&mut broker).retired_clean, 1);
        let pin = format!("refs/aethyme/retired/{}/{lost}", session.id);
        let root = broker.main_root().to_path_buf();
        assert_eq!(
            broker.prune_retired_pins().unwrap(),
            1,
            "kept while only it holds the commit"
        );
        assert_eq!(broker.checkout_retirement_progress().retired_pins, 1);
        let view = broker.status(crate::clock::epoch_ms()).unwrap();
        assert!(
            view.advice
                .iter()
                .any(|advice| advice.id == "cleanup.retired-pins")
        );

        // Another local branch (a session's, deleted later) is not enough.
        git(&root, &["branch", "keeps-it-for-now", &lost]);
        assert_eq!(broker.prune_retired_pins().unwrap(), 1);
        assert!(git_status(&root, &["rev-parse", "--verify", &pin]));
        // A remote-tracking ref holds it: the pin expires.
        git(
            &root,
            &["update-ref", "refs/remotes/origin/keeps-it", &lost],
        );
        assert_eq!(broker.prune_retired_pins().unwrap(), 0);
        assert!(!git_status(&root, &["rev-parse", "--verify", &pin]));
    }

    /// Inline retirement at close takes only the clean path: a checkout that
    /// needs an archive is left to the lane.
    #[test]
    fn inline_retirement_leaves_a_dirty_checkout_to_the_lane_until_enforcement() {
        let (_owner, _storage, mut broker) = fixture();
        let (session, worktree) = closed(&mut broker, "needs an archive", |worktree| {
            std::fs::write(worktree.join("notes.txt"), "leftover\n").unwrap();
        });
        broker
            .store_ref()
            .meta_set(super::super::retire_deadline::FORCE_ENABLED_KEY, "false")
            .unwrap();
        broker
            .retire_inline_after_close(session.id, Some(Instant::now() + Duration::from_secs(600)));
        assert!(worktree.join("notes.txt").exists());
        assert!(!is_cleaned(&broker, session.id));
        assert!(archives(&broker, session.id).is_empty());
        assert_eq!(
            broker.checkout_retirement_keeps()[&session.id].reason,
            "would_remove_dirty"
        );
        assert!(worktree.join("notes.txt").exists());
    }

    /// Pins are checked a bounded number per run, from a cursor: every pin
    /// is reached across runs.
    #[test]
    fn retired_pins_are_checked_in_bounded_batches() {
        let (_owner, _storage, broker) = fixture();
        let root = broker.main_root().to_path_buf();
        let base = git(&root, &["rev-parse", "origin/main"]).trim().to_string();
        for session in [901, 902, 903] {
            git(
                &root,
                &[
                    "update-ref",
                    &format!("refs/aethyme/retired/{session}/{base}"),
                    &base,
                ],
            );
        }
        assert_eq!(
            broker.prune_retired_pins().unwrap(),
            1,
            "two checked this run"
        );
        assert_eq!(
            broker.prune_retired_pins().unwrap(),
            0,
            "the cursor reaches the third"
        );
    }

    /// A pending row nothing could confirm (its mover's start time unknown)
    /// is confirmed by the explicit gc path once a day old, when its entry
    /// still matches and no open session uses the path; then it is drained.
    #[test]
    fn gc_confirms_a_stale_unconfirmable_trash_row() {
        let (_owner, _storage, mut broker) = fixture();
        let (session, worktree) = closed(&mut broker, "unconfirmable", |_| {});
        let pool = worktree.parent().unwrap().to_path_buf();
        let common = broker.main_git_common_dir().unwrap();
        let repo = crate::git::GitRepo::discover(broker.main_root()).unwrap();
        let mut pending = None;
        let trashed = crate::checkout_trash::move_worktree_to_trash(
            &repo,
            &common,
            &pool,
            &worktree,
            session.id,
            &mut |_, _, row| {
                pending = Some(row);
                Ok(())
            },
        )
        .unwrap();
        let mut row = pending.unwrap();
        row.creator_started_ms = 0;
        let old = format!("0000000000001-{}-1-1", session.id);
        std::fs::rename(trashed.path(), trashed.trash_dir.join(&old)).unwrap();
        broker
            .record_checkout_trash_row(&trashed.trash_dir, &old, row)
            .unwrap();

        let report = broker.drain_checkout_trash(Instant::now() + Duration::from_secs(600));
        assert_eq!(report.stale_pending, vec![old.clone()], "{report:?}");
        assert_eq!(report.entries_removed, 0);

        assert_eq!(broker.confirm_stale_pending_trash_rows(), 1);
        let report = broker.drain_checkout_trash(Instant::now() + Duration::from_secs(600));
        assert_eq!(report.entries_removed, 1, "{report:?}");
    }

    /// Move a new closed session's checkout into the trash and record its
    /// confirmed row as `change` leaves it; returns the entry name and the
    /// trash directory.
    fn confirmed_trash_entry(
        broker: &mut crate::Broker,
        label: &str,
        change: impl FnOnce(&mut crate::checkout_trash::TrashRow),
    ) -> (String, PathBuf) {
        let (session, worktree) = closed(broker, label, |_| {});
        let pool = worktree.parent().unwrap().to_path_buf();
        let common = broker.main_git_common_dir().unwrap();
        let repo = crate::git::GitRepo::discover(broker.main_root()).unwrap();
        let trashed = crate::checkout_trash::move_worktree_to_trash(
            &repo,
            &common,
            &pool,
            &worktree,
            session.id,
            &mut |_, _, _| Ok(()),
        )
        .unwrap();
        let mut row = trashed.row;
        assert!(!row.pending);
        change(&mut row);
        broker
            .record_checkout_trash_row(&trashed.trash_dir, &trashed.entry, row)
            .unwrap();
        (trashed.entry.clone(), trashed.trash_dir.clone())
    }

    /// The sweep looks at confirmed rows too. One whose entry is gone from
    /// its present, marked trash on the recorded device is dropped. One
    /// whose entry exists with another identity (here another inode on the
    /// recorded device: another directory, never a remount) is marked: it
    /// leaves the deletable backlog, is reported in the sweep, the drain and
    /// `broker status`, and is never deleted. Once it matches again the mark
    /// is cleared and it is deleted as usual.
    #[test]
    fn the_sweep_drops_a_missing_confirmed_row_and_holds_back_a_changed_one() {
        let (_owner, _storage, mut broker) = fixture();
        let (gone, trash) = confirmed_trash_entry(&mut broker, "confirmed-gone", |_| {});
        std::fs::remove_dir_all(trash.join(&gone)).unwrap();
        let (changed, _) = confirmed_trash_entry(&mut broker, "confirmed-changed", |row| {
            row.inode = row.inode.wrapping_add(1);
        });
        assert_eq!(broker.checkout_trash_backlog_summary().deletable, 2);

        let report = broker.gc_sweep_artifacts().unwrap();
        let trash_report = report.checkout_trash;
        assert_eq!(
            trash_report.confirmed_dropped_missing_this_pass, 1,
            "{trash_report:?}"
        );
        assert_eq!(trash_report.identity_changed, 1, "{trash_report:?}");
        assert_eq!(trash_report.identity_changed_inode, 1, "{trash_report:?}");
        assert_eq!(trash_report.rebound_this_pass, 0, "{trash_report:?}");
        assert_eq!(trash_report.deletable, 0, "{trash_report:?}");
        assert_eq!(trash_report.held_back(), 1, "{trash_report:?}");
        assert!(row_of(&broker, &gone).is_none(), "nothing left to delete");
        assert_eq!(
            row_of(&broker, &changed).unwrap().identity_mismatch,
            Some(crate::checkout_trash::IdentityMismatch::InodeChanged)
        );
        assert!(trash.join(&changed).exists(), "the sweep deletes nothing");

        let view = broker.status(crate::clock::epoch_ms()).unwrap();
        let advice = view
            .advice
            .iter()
            .find(|advice| advice.id == "cleanup.trash-identity-changed")
            .expect("status names the held-back entry");
        assert!(advice.evidence[0].ends_with(&format!("{changed}: inode_changed")));

        let drained = broker.drain_checkout_trash(Instant::now() + Duration::from_secs(600));
        assert_eq!(drained.entries_removed, 0, "{drained:?}");
        assert_eq!(drained.identity_changed, 1, "{drained:?}");
        assert_eq!(drained.unrecognized, 0, "{drained:?}");
        assert!(trash.join(&changed).exists(), "never deleted");

        // The record is put right: it matches again.
        broker
            .update_meta_json(
                CHECKOUT_RETIREMENT_TRASH_ROWS_KEY,
                |rows: &mut crate::checkout_trash::TrashRows| {
                    let row = rows.get_mut(&trash).unwrap().get_mut(&changed).unwrap();
                    row.inode = row.inode.wrapping_sub(1);
                },
            )
            .unwrap();
        let report = broker.gc_sweep_artifacts().unwrap();
        assert_eq!(report.checkout_trash.identity_changed, 0, "{report:?}");
        assert_eq!(report.checkout_trash.deletable, 1, "{report:?}");
        let drained = broker.drain_checkout_trash(Instant::now() + Duration::from_secs(600));
        assert_eq!(drained.entries_removed, 1, "{drained:?}");
    }

    /// After a remount every directory on the volume has a new device
    /// number while inodes stay, so every row of the trash records the one
    /// old device. The sweep rebinds the confirmed row and the pending row
    /// (only the device changes: the pending row stays pending), deletes
    /// nothing, and the paced deleter then deletes the confirmed entry
    /// through its usual checks. The pending entry is left until its own
    /// proofs confirm it on a later pass.
    #[test]
    fn the_sweep_rebinds_confirmed_and_pending_rows_after_a_remount() {
        let (_owner, _storage, mut broker) = fixture();
        let (confirmed, trash) = confirmed_trash_entry(&mut broker, "remount-confirmed", |_| {});
        let (_session, pending, pending_trash) =
            stale_unconfirmable_trash_entry(&mut broker, "remount-pending");
        assert_eq!(trash, pending_trash, "one trash holds both");
        let device = row_of(&broker, &confirmed).unwrap().device;
        assert_eq!(row_of(&broker, &pending).unwrap().device, device);
        broker
            .update_meta_json(
                CHECKOUT_RETIREMENT_TRASH_ROWS_KEY,
                |rows: &mut crate::checkout_trash::TrashRows| {
                    for row in rows.get_mut(&trash).unwrap().values_mut() {
                        row.device = row.device.wrapping_add(1000);
                    }
                },
            )
            .unwrap();

        let report = broker.gc_sweep_artifacts().unwrap();
        let trash_report = report.checkout_trash;
        assert_eq!(trash_report.rebound_this_pass, 2, "{trash_report:?}");
        assert_eq!(trash_report.rebind_refused_this_pass, 0, "{trash_report:?}");
        assert_eq!(
            trash_report.confirmed_this_pass, 0,
            "a rebind confirms nothing: {trash_report:?}"
        );
        assert_eq!(trash_report.identity_changed, 0, "{trash_report:?}");
        assert_eq!(trash_report.deletable, 1, "{trash_report:?}");
        let rebound = row_of(&broker, &confirmed).unwrap();
        assert_eq!((rebound.device, rebound.identity_mismatch), (device, None));
        let rebound_pending = row_of(&broker, &pending).unwrap();
        assert!(rebound_pending.pending, "{rebound_pending:?}");
        assert_eq!(rebound_pending.device, device);
        assert!(trash.join(&confirmed).exists(), "the sweep deletes nothing");
        assert!(trash.join(&pending).exists(), "the sweep deletes nothing");

        let drained = broker.drain_checkout_trash(Instant::now() + Duration::from_secs(600));
        assert_eq!(drained.entries_removed, 1, "{drained:?}");
        assert_eq!(drained.rebind.rebound, 0, "already rebound: {drained:?}");
        assert!(!trash.join(&confirmed).exists());
        assert!(
            trash.join(&pending).exists(),
            "a pending row waits for its own confirmation"
        );

        let report = broker.gc_sweep_artifacts().unwrap();
        assert_eq!(report.checkout_trash.confirmed_this_pass, 1, "{report:?}");
        assert_eq!(report.checkout_trash.rebound_this_pass, 0, "{report:?}");
    }

    /// A row recorded under a directory that is not named as the trash
    /// concludes nothing: the sweep neither drops nor confirms it.
    #[test]
    fn the_sweep_concludes_nothing_under_another_directory_name() {
        let (_owner, _storage, mut broker) = fixture();
        let (_session, old, trash) = stale_unconfirmable_trash_entry(&mut broker, "renamed-dir");
        // Recorded on another device too, as after a remount: a directory
        // not named as the trash still concludes nothing and counts no
        // rebind refusal.
        let row = crate::checkout_trash::TrashRow {
            device: row_of(&broker, &old).unwrap().device.wrapping_add(1000),
            ..row_of(&broker, &old).unwrap()
        };
        let elsewhere = trash.with_file_name("not-the-trash");
        broker
            .update_meta_json(
                CHECKOUT_RETIREMENT_TRASH_ROWS_KEY,
                |rows: &mut crate::checkout_trash::TrashRows| {
                    rows.clear();
                    rows.entry(elsewhere.clone())
                        .or_default()
                        .insert(old.clone(), row);
                },
            )
            .unwrap();
        let reconcile = broker.reconcile_stale_pending_trash_rows();
        assert_eq!(reconcile.confirmed, 0, "{reconcile:?}");
        assert_eq!(reconcile.dropped_missing, 0, "{reconcile:?}");
        assert_eq!(reconcile.trash_unavailable, 1, "{reconcile:?}");
        assert_eq!(
            (reconcile.rebound, reconcile.rebind_refused),
            (0, 0),
            "{reconcile:?}"
        );
        assert_eq!(row_of(&broker, &old), Some(row), "untouched");
    }

    /// Record a pending trash entry for a new closed session, named as moved
    /// in at `created_ms`, with the mover start time `creator_started_ms`
    /// (0: unreadable); returns the session, the entry name and the trash.
    fn pending_trash_entry(
        broker: &mut crate::Broker,
        label: &str,
        created_ms: i64,
        creator_started_ms: i64,
    ) -> (crate::Session, String, PathBuf) {
        let (session, worktree) = closed(broker, label, |_| {});
        let pool = worktree.parent().unwrap().to_path_buf();
        let common = broker.main_git_common_dir().unwrap();
        let repo = crate::git::GitRepo::discover(broker.main_root()).unwrap();
        let mut pending = None;
        let trashed = crate::checkout_trash::move_worktree_to_trash(
            &repo,
            &common,
            &pool,
            &worktree,
            session.id,
            &mut |_, _, row| {
                pending = Some(row);
                Ok(())
            },
        )
        .unwrap();
        let mut row = pending.unwrap();
        row.creator_pid = 999_999;
        row.creator_started_ms = creator_started_ms;
        let name = format!("{created_ms:013}-{}-1-1", session.id);
        std::fs::rename(trashed.path(), trashed.trash_dir.join(&name)).unwrap();
        broker
            .record_checkout_trash_row(&trashed.trash_dir, &name, row)
            .unwrap();
        (session, name, trashed.trash_dir.clone())
    }

    /// A stale, unconfirmable entry: a day-old name, mover start time unread.
    fn stale_unconfirmable_trash_entry(
        broker: &mut crate::Broker,
        label: &str,
    ) -> (crate::Session, String, PathBuf) {
        pending_trash_entry(broker, label, 1, 0)
    }

    fn row_of(broker: &crate::Broker, name: &str) -> Option<crate::checkout_trash::TrashRow> {
        broker
            .checkout_trash_rows()
            .values()
            .find_map(|entries| entries.get(name).copied())
    }

    /// The explicit sweep, which is also the scheduled GC service's tick,
    /// confirms a stale unconfirmable entry under the same proofs as
    /// `gc apply`, reports the trash it leaves, and deletes nothing itself:
    /// the paced deleter removes the entry afterwards.
    #[test]
    fn the_explicit_sweep_confirms_a_stale_unconfirmable_trash_row() {
        let (_owner, _storage, mut broker) = fixture();
        let (_session, old, _) = stale_unconfirmable_trash_entry(&mut broker, "sweep-confirms");
        let before = broker.checkout_trash_backlog_summary();
        assert_eq!(
            (
                before.recorded,
                before.deletable,
                before.pending,
                before.stale_pending
            ),
            (1, 0, 1, 1),
            "{before:?}"
        );

        let report = broker.gc_sweep_artifacts().unwrap();
        assert_eq!(report.checkout_trash.confirmed_this_pass, 1, "{report:?}");
        assert_eq!(report.checkout_trash.pending, 0, "{report:?}");
        assert_eq!(report.checkout_trash.deletable, 1, "{report:?}");
        assert!(
            row_of(&broker, &old).is_some_and(|row| !row.pending),
            "the sweep confirms; it does not delete"
        );

        let drained = broker.drain_checkout_trash(Instant::now() + Duration::from_secs(600));
        assert_eq!(drained.entries_removed, 1, "{drained:?}");
    }

    /// An entry whose session is open again fails the proofs: the sweep
    /// leaves it unconfirmed and reports why.
    #[test]
    fn the_explicit_sweep_leaves_an_entry_of_an_open_session_unconfirmed() {
        let (_owner, _storage, mut broker) = fixture();
        let (session, old, _) = stale_unconfirmable_trash_entry(&mut broker, "sweep-keeps");
        broker
            .store()
            .connection()
            .execute(
                "UPDATE sessions SET cleanup_state = 'open' WHERE id = ?1",
                [session.id],
            )
            .unwrap();

        let report = broker.gc_sweep_artifacts().unwrap();
        assert_eq!(report.checkout_trash.confirmed_this_pass, 0, "{report:?}");
        assert_eq!(report.checkout_trash.kept_session_in_use, 1, "{report:?}");
        assert_eq!(report.checkout_trash.stale_pending, 1, "{report:?}");
        assert_eq!(report.checkout_trash.deletable, 0, "{report:?}");
        assert!(row_of(&broker, &old).is_some_and(|row| row.pending));
    }

    /// Another open session at the trashed session's path also keeps it.
    #[test]
    fn the_explicit_sweep_keeps_an_entry_whose_path_another_open_session_uses() {
        let (_owner, _storage, mut broker) = fixture();
        let (session, old, _) = stale_unconfirmable_trash_entry(&mut broker, "path-reused");
        let other = broker.start_worktree("path-user", None).unwrap();
        broker
            .store()
            .connection()
            .execute(
                "UPDATE sessions SET worktree_path = ?1 WHERE id = ?2",
                rusqlite::params![session.worktree_path, other.id],
            )
            .unwrap();

        let report = broker.gc_sweep_artifacts().unwrap();
        assert_eq!(report.checkout_trash.confirmed_this_pass, 0, "{report:?}");
        assert_eq!(report.checkout_trash.kept_session_in_use, 1, "{report:?}");
        assert!(row_of(&broker, &old).is_some_and(|row| row.pending));
    }

    /// An entry younger than a day stays pending, and so does a row whose
    /// mover start time is known (the process table confirms those).
    #[test]
    fn the_explicit_sweep_keeps_young_rows_and_rows_with_a_known_mover() {
        let (_owner, _storage, mut broker) = fixture();
        let now = crate::clock::epoch_ms();
        let (_, young, _) = pending_trash_entry(&mut broker, "young", now, 0);
        let (_, known, _) = pending_trash_entry(&mut broker, "known-mover", 1, 12_345);

        let report = broker.gc_sweep_artifacts().unwrap();
        assert_eq!(report.checkout_trash.confirmed_this_pass, 0, "{report:?}");
        assert_eq!(report.checkout_trash.kept_too_young, 1, "{report:?}");
        assert!(row_of(&broker, &young).is_some_and(|row| row.pending));
        assert!(row_of(&broker, &known).is_some_and(|row| row.pending));
    }

    /// Something else under the entry's name (another directory, a file, a
    /// symbolic link) keeps the row pending.
    #[test]
    fn the_explicit_sweep_keeps_an_entry_whose_identity_changed() {
        let (_owner, _storage, mut broker) = fixture();
        let mut names = Vec::new();
        for (index, replacement) in ["directory", "file", "symlink"].into_iter().enumerate() {
            let (_, name, trash) =
                stale_unconfirmable_trash_entry(&mut broker, &format!("replaced-{index}"));
            let entry = trash.join(&name);
            // The replacement directory is made before the entry goes, so
            // it can never reuse the entry's inode (ext4 hands a freed
            // inode straight back, which made this a same-identity entry).
            let replacement_dir = trash.with_file_name(format!("replacement-{index}"));
            if replacement == "directory" {
                std::fs::create_dir(&replacement_dir).unwrap();
            }
            std::fs::remove_dir_all(&entry).unwrap();
            match replacement {
                "directory" => std::fs::rename(&replacement_dir, &entry).unwrap(),
                "file" => std::fs::write(&entry, b"not the checkout").unwrap(),
                _ => std::os::unix::fs::symlink(trash.parent().unwrap(), &entry).unwrap(),
            }
            names.push(name);
        }

        let report = broker.gc_sweep_artifacts().unwrap();
        assert_eq!(report.checkout_trash.confirmed_this_pass, 0, "{report:?}");
        assert_eq!(report.checkout_trash.kept_identity_changed, 3, "{report:?}");
        assert_eq!(report.checkout_trash.dropped_missing_this_pass, 0);
        for name in names {
            assert!(row_of(&broker, &name).is_some_and(|row| row.pending));
        }
    }

    /// A row whose entry does not exist is dropped only when its trash is
    /// present; with the trash gone (an unmounted volume) it is kept.
    #[test]
    fn a_phantom_row_is_dropped_only_from_a_present_trash() {
        let (_owner, _storage, mut broker) = fixture();
        let (_, phantom, trash) = stale_unconfirmable_trash_entry(&mut broker, "phantom");
        std::fs::remove_dir_all(trash.join(&phantom)).unwrap();
        let away = trash.with_file_name("trash-away-for-test");
        std::fs::rename(&trash, &away).unwrap();

        let report = broker.gc_sweep_artifacts().unwrap();
        assert_eq!(
            report.checkout_trash.kept_trash_unavailable, 1,
            "{report:?}"
        );
        assert_eq!(report.checkout_trash.dropped_missing_this_pass, 0);
        assert!(row_of(&broker, &phantom).is_some());
        // Later steps of the sweep may create an empty trash; put the
        // recorded one back in its place.
        if trash.exists() {
            std::fs::remove_dir_all(&trash).unwrap();
        }
        std::fs::rename(&away, &trash).unwrap();
        let report = broker.gc_sweep_artifacts().unwrap();
        assert_eq!(
            report.checkout_trash.dropped_missing_this_pass, 1,
            "{report:?}"
        );
        assert!(row_of(&broker, &phantom).is_none());
    }

    /// With another GC holding the lock, the sweep reports the lane as
    /// yielded; a read-only snapshot confirms nothing.
    #[test]
    fn a_held_lock_is_reported_and_a_snapshot_writes_nothing() {
        let (_owner, _storage, mut broker) = fixture();
        let (_, old, _) = stale_unconfirmable_trash_entry(&mut broker, "snapshot");
        assert!(!broker.store_ref().is_read_only());
        let root = broker.main_root().to_path_buf();
        if let Ok(mut snapshot) = crate::Broker::open_snapshot(&root) {
            assert!(snapshot.store_ref().is_read_only());
            if let Ok(report) = snapshot.gc_sweep_artifacts() {
                assert_eq!(report.checkout_trash.confirmed_this_pass, 0);
            }
        }
        assert!(row_of(&broker, &old).is_some_and(|row| row.pending));

        let _lock = crate::gc::GcLock::acquire(&root).unwrap();
        let report = broker.gc_sweep_artifacts().unwrap();
        assert_eq!(report.artifact_lane, crate::ArtifactSweepLane::GcLockHeld);
    }

    /// A session whose cleaned record was lost after its checkout was
    /// trashed and drained is reconciled from the tombstone.
    #[test]
    fn a_lost_cleaned_record_is_reconciled_after_the_drain() {
        let (_owner, _storage, mut broker) = fixture();
        let (session, worktree) = closed(&mut broker, "tombstone", |_| {});
        let first = run(&mut broker);
        assert_eq!(first.retired_clean, 1, "{first:#?}");
        assert!(retired_away(&worktree));
        assert!(broker.checkout_trash_rows().is_empty(), "drained");
        // The cleaned record is lost, as a database error would leave it.
        broker
            .store()
            .connection()
            .execute(
                "UPDATE sessions SET cleanup_state = 'closed', cleanup_completed_at = NULL WHERE id = ?1",
                [session.id],
            )
            .unwrap();
        broker.mark_session_in_set(CHECKOUT_RETIREMENT_TRASHED_SESSIONS_KEY, session.id, true);

        let second = run(&mut broker);
        assert_eq!(second.reconciled_trashed, 1, "{second:#?}");
        assert!(is_cleaned(&broker, session.id));
    }

    /// Ignore `node_modules/` for every checkout of the fixture without a
    /// tracked change (the common directory's `info/exclude`).
    fn exclude_node_modules(broker: &crate::Broker) {
        let info = broker.main_root().join(".git/info");
        std::fs::create_dir_all(&info).unwrap();
        std::fs::write(info.join("exclude"), "node_modules/\n").unwrap();
    }

    /// A closed checkout holding an ignored top-level and a nested
    /// `node_modules`, an unignored `vendor` directory and an untracked note.
    fn closed_with_dependencies(
        broker: &mut crate::Broker,
        label: &str,
    ) -> (crate::Session, PathBuf) {
        exclude_node_modules(broker);
        // Populated after the close: closing already reclaims build output
        // and strips; these tests exercise the lane's pass.
        let (session, worktree) = closed(broker, label, |_| {});
        for dir in ["node_modules/left-pad", "packages/app/node_modules/dep"] {
            std::fs::create_dir_all(worktree.join(dir)).unwrap();
            std::fs::write(worktree.join(dir).join("index.js"), "module.exports = 1;\n").unwrap();
        }
        for dir in ["node_modules", "packages/app/node_modules"] {
            std::fs::write(worktree.join(dir).join(".package-lock.json"), "{}\n").unwrap();
        }
        std::fs::create_dir_all(worktree.join("vendor")).unwrap();
        std::fs::write(worktree.join("vendor/keep.js"), "kept\n").unwrap();
        (session, worktree)
    }

    fn strip_pass(broker: &crate::Broker) -> super::super::strip::CheckoutStripReport {
        let far = Instant::now() + Duration::from_secs(600);
        let mut run = broker
            .begin_checkout_retirement_run(far)
            .unwrap()
            .expect("open paths resolve");
        broker.strip_closed_checkouts(&mut run, far, super::super::strip::STRIP_CHECKOUTS_PER_RUN)
    }

    /// Regenerable directories leave a closed checkout by rename, top-level
    /// and nested, while tracked and unignored content stays; the entries
    /// are recorded as stripped (never as the checkout itself) and the
    /// deleter removes them and counts their bytes.
    #[test]
    fn a_closed_checkout_is_stripped_of_regenerable_directories() {
        let (owner, _storage, mut broker) = fixture();
        let (session, worktree) = closed_with_dependencies(&mut broker, "strip");

        let report = strip_pass(&broker);

        assert_eq!(report.directories_stripped, 2, "{report:#?}");
        assert_eq!(report.checkouts_stripped, 1, "{report:#?}");
        assert!(!worktree.join("node_modules").exists());
        assert!(!worktree.join("packages/app/node_modules").exists());
        assert!(worktree.join("packages/app").is_dir());
        assert!(
            worktree.join("vendor/keep.js").exists(),
            "unignored content stays"
        );
        assert!(worktree.join("base.txt").exists(), "tracked content stays");
        let rows = broker.checkout_trash_rows();
        let stripped = rows
            .values()
            .flat_map(|entries| entries.values())
            .filter(|row| row.session_id == session.id && row.stripped && !row.pending)
            .count();
        assert_eq!(stripped, 2, "{rows:?}");
        assert!(
            !broker.checkout_retirement_owns(session.id),
            "a stripped directory never stands for the checkout"
        );
        for dir in rows.keys() {
            assert!(
                !dir.starts_with(&worktree),
                "the trash is outside the checkout"
            );
        }
        let lock = owner.path().join(crate::checkout_trash::DELETER_LOCK_FILE);
        let drained = broker
            .drain_checkout_trash_with_lock(Some(&lock), Instant::now() + Duration::from_secs(600));
        assert_eq!(drained.stripped_entries_removed, 2, "{drained:?}");
        // Bytes are the volume's free-space change across each removal (no
        // per-file stat), which other writers on a shared test volume can
        // hide for a tree this small, so the unlinks are checked instead.
        assert!(drained.unlinks >= 8, "{drained:?}");
        // The pass remembers the checkout and does not list it again.
        let again = strip_pass(&broker);
        assert_eq!(again.checkouts_examined, 0, "{again:#?}");
    }

    /// An open session's checkout is never stripped, nor a closed one a
    /// process still uses.
    #[test]
    fn open_or_used_checkouts_are_never_stripped() {
        let (_owner, _storage, mut broker) = fixture();
        exclude_node_modules(&broker);
        let open = broker.start_worktree("still open", None).unwrap();
        let open_worktree = PathBuf::from(&open.worktree_path);
        std::fs::create_dir_all(open_worktree.join("node_modules/dep")).unwrap();
        std::fs::write(open_worktree.join("node_modules/dep/index.js"), "x\n").unwrap();
        let (_used, used_worktree) = closed_with_dependencies(&mut broker, "in use");
        crate::session_holder::set_process_use_snapshot_for_tests(Some(
            crate::reclaim::OpenFileSnapshot::Complete(vec![crate::reclaim::OpenFileUse {
                pid: std::process::id(),
                command: "node".into(),
                descriptor: "cwd".into(),
                file_type: Some("DIR".into()),
                path: std::fs::canonicalize(&used_worktree).unwrap(),
            }]),
        ));

        let report = strip_pass(&broker);

        assert_eq!(report.directories_stripped, 0, "{report:#?}");
        assert_eq!(
            report.refused.get("process_using_checkout"),
            Some(&1),
            "{report:#?}"
        );
        assert!(open_worktree.join("node_modules/dep/index.js").exists());
        assert!(
            used_worktree
                .join("node_modules/left-pad/index.js")
                .exists()
        );
    }

    /// The retirement run strips first, then judges the small tree that is
    /// left: the checkout retires clean in the same run.
    #[test]
    fn a_run_strips_then_retires_the_remainder() {
        let (_owner, _storage, mut broker) = fixture();
        exclude_node_modules(&broker);
        let (session, worktree) = closed(&mut broker, "strip then retire", |_| {});
        std::fs::create_dir_all(worktree.join("node_modules/dep")).unwrap();
        std::fs::write(worktree.join("node_modules/dep/index.js"), "x\n").unwrap();
        std::fs::write(
            worktree.join("node_modules/.modules.yaml"),
            "layoutVersion: 5\n",
        )
        .unwrap();

        let report = run(&mut broker);

        assert!(!report.closed_lap_first, "a small backlog strips first");
        assert_eq!(report.strip.directories_stripped, 1, "{report:#?}");
        assert_eq!(report.retired_clean, 1, "{report:#?}");
        assert!(retired_away(&worktree));
        assert!(is_cleaned(&broker, session.id));
        let progress = broker.checkout_strip_progress();
        assert_eq!(progress.last_directories_stripped, 1, "{progress:#?}");
        assert!(progress.backlog.observed_at_ms > 0, "{progress:#?}");
    }

    /// `finish` strips the closed checkout through the same rules.
    #[test]
    fn finish_strips_a_closed_checkout() {
        let (_owner, _storage, mut broker) = fixture();
        let (session, worktree) = closed_with_dependencies(&mut broker, "finish strip");

        let stripped = broker.strip_checkout_at_finish(session.id).unwrap();

        assert_eq!(stripped, 2);
        assert!(!worktree.join("node_modules").exists());
        assert!(worktree.join("vendor/keep.js").exists());
    }

    /// An inspection that failed or timed out on its own is remembered with
    /// the keep back-off (a slow `git status` would cost the same on the
    /// next run), under its own code, never as a plan refusal.
    #[test]
    fn an_inspection_failure_is_remembered_not_retried_next_run() {
        let timed_out = BrokerOpError::CleanupResolveRefused {
            id: 7,
            reason: "its worktree is inspection_failed (cleanup inspection failed: git -c core.fsmonitor=false -c core.untrackedCache=false status --porcelain=v1 did not finish within 3s and was killed), which resolve does not archive".into(),
        };
        let refused = BrokerOpError::CleanupResolveRefused {
            id: 7,
            reason: "ignored path x is a special file, which an archive cannot preserve".into(),
        };
        assert!(inspection_failed(&timed_out));
        assert!(!inspection_failed(&refused));
        let enriched = BrokerOpError::CleanupResolveRefused {
            id: 7,
            reason: "its worktree is checked (git status timed out after 3.0 s (limit 3.0 s, outer command deadline) in a/b)".into(),
        };
        assert!(inspection_failed(&enriched));
        assert!(remembered_keep("inspection_failed"));
        assert!(!remembered_keep("deadline"));
        assert!(remembered_keep("plan_refused"));
        assert_eq!(
            kept_counter("inspection_failed"),
            "checkout_retirement_kept_inspection_failed"
        );
    }

    /// One `git worktree list` serves every lookup of a run.
    #[test]
    fn a_run_lists_worktrees_once() {
        let (_owner, _storage, broker) = fixture();
        let repo = broker.repo_handle();
        let scope = crate::git::WorktreeInventoryRunScope::enter();
        let first = repo.worktree_inventory_for_run().unwrap();
        let root = broker.main_root().to_path_buf();
        git(&root, &["worktree", "add", "-q", "-b", "later", "../later"]);
        let second = repo.worktree_inventory_for_run().unwrap();
        assert_eq!(first, second, "the run reuses its listing");
        drop(scope);
        assert_eq!(repo.worktree_inventory().unwrap().len(), first.len() + 1);
        assert_eq!(
            repo.worktree_inventory_for_run().unwrap().len(),
            first.len() + 1,
            "outside a run scope nothing is cached"
        );
    }

    /// A folder left behind by a session already recorded as cleaned is
    /// stripped, judged and retired by the leftover lap, and counted.
    #[test]
    fn a_cleaned_sessions_leftover_folder_is_retired() {
        let (_owner, _storage, mut broker) = fixture();
        exclude_node_modules(&broker);
        let (session, worktree) = closed(&mut broker, "leftover", |_| {});
        std::fs::create_dir_all(worktree.join("node_modules/dep")).unwrap();
        std::fs::write(worktree.join("node_modules/dep/index.js"), "x\n").unwrap();
        std::fs::write(
            worktree.join("node_modules/.modules.yaml"),
            "layoutVersion: 5\n",
        )
        .unwrap();
        broker
            .store()
            .set_session_status(session.id, crate::SessionStatus::Cleaned, None)
            .unwrap();
        assert!(is_cleaned(&broker, session.id));
        assert!(worktree.exists(), "the folder outlived its cleaned record");

        let report = run(&mut broker);

        assert_eq!(report.strip.directories_stripped, 1, "{report:#?}");
        assert_eq!(report.retired_cleaned_leftovers, 1, "{report:#?}");
        assert!(retired_away(&worktree));
        let progress = broker.checkout_strip_progress();
        let today = progress.days.values().last().expect("a day recorded");
        assert_eq!(today.cleaned_leftovers_retired, 1, "{progress:#?}");
        assert!(today.sessions_created >= 1, "{progress:#?}");
        assert!(today.checkouts_retired >= 1, "{progress:#?}");
    }

    /// Under the claim, a path another open session now names keeps the
    /// checkout.
    #[test]
    fn a_path_reopened_by_another_session_is_kept() {
        let (_owner, _storage, mut broker) = fixture();
        let (session, worktree) = closed(&mut broker, "reopened", |_| {});
        // Cleaned, so the path is free for another live registration (the
        // live-worktree index is partial on cleaned rows).
        broker
            .store()
            .set_session_status(session.id, crate::SessionStatus::Cleaned, None)
            .unwrap();
        let current = broker.store_ref().session(session.id).unwrap();
        assert_eq!(broker.reused_path_keep(&current, &worktree, true), None);
        let other = broker.start_worktree("other", None).unwrap();
        broker
            .store()
            .connection()
            .execute(
                "UPDATE sessions SET worktree_path = ?1 WHERE id = ?2",
                rusqlite::params![session.worktree_path, other.id],
            )
            .unwrap();
        assert_eq!(
            broker.reused_path_keep(&current, &worktree, true),
            Some("open_session")
        );
    }

    /// A folder born after the session closed is not the one it left.
    #[test]
    fn a_folder_created_after_the_close_is_kept() {
        let (_owner, _storage, mut broker) = fixture();
        let (session, worktree) = closed(&mut broker, "recreated", |_| {});
        let old = crate::clock::epoch_ms() - 10 * 60_000;
        broker
            .store()
            .connection()
            .execute(
                "UPDATE sessions SET created_at = ?1, closed_at = ?2 WHERE id = ?3",
                rusqlite::params![old, old + 1_000, session.id],
            )
            .unwrap();
        let current = broker.store_ref().session(session.id).unwrap();
        assert_eq!(
            broker.reused_path_keep(&current, &worktree, false),
            Some("created_after_close")
        );
    }

    /// A start holding the folder's reservation keeps it, in the strip pass
    /// too (the reservation is asked only under the claim).
    #[test]
    fn a_held_start_reservation_keeps_the_folder() {
        let (_owner, _storage, mut broker) = fixture();
        let (session, worktree) = closed_with_dependencies(&mut broker, "reserved");
        let name = worktree.file_name().unwrap().to_str().unwrap().to_string();
        // A start in another process holding its real reservation.
        let held = crate::start_reservation::hold_foreign_reservation(
            broker.main_root(),
            &name,
            &worktree,
            &format!("agent/{name}"),
            "base",
        );
        let current = broker.store_ref().session(session.id).unwrap();
        assert_eq!(
            broker.reused_path_keep(&current, &worktree, false),
            Some("start_reserved")
        );

        let report = strip_pass(&broker);

        assert_eq!(
            report.refused.get("start_reserved"),
            Some(&1),
            "{report:#?}"
        );
        assert!(worktree.join("node_modules/left-pad/index.js").exists());
        drop(held);
        assert_eq!(broker.reused_path_keep(&current, &worktree, false), None);
    }

    /// Record another session at `session`'s path, in `cleanup_state`, with
    /// the same times: a path reused by a later task.
    fn record_again_at_path(
        broker: &crate::Broker,
        session: &crate::Session,
        cleanup_state: &str,
    ) -> i64 {
        let connection = broker.store_ref().connection();
        connection
            .execute(
                "INSERT INTO sessions (worktree_path, branch, origin, status, created_at,
                    updated_at, last_activity_at, cleanup_state, closed_at, cleanup_completed_at)
                 SELECT worktree_path, branch || '-again', origin, 'cleaned', created_at,
                    updated_at, last_activity_at, ?2, closed_at, cleanup_completed_at
                 FROM sessions WHERE id = ?1",
                rusqlite::params![session.id, cleanup_state],
            )
            .unwrap();
        connection.last_insert_rowid()
    }

    /// The strip spends its budget on folders that exist: thousands of
    /// recorded sessions whose folders are gone (and closed earlier) cost
    /// one pool listing, and the backlog is counted only after every
    /// checkout was stripped, so counting never eats the stripping budget
    /// (on the busiest repository the count took 7 to 65 s and ran first,
    /// and no pass ever reached a checkout).
    #[test]
    fn the_strip_starts_from_existing_folders_and_counts_the_backlog_last() {
        let (_owner, _storage, mut broker) = fixture();
        let mut worktrees = Vec::new();
        for index in 0..5 {
            let (_session, worktree) =
                closed_with_dependencies(&mut broker, &format!("pool member {index}"));
            worktrees.push(worktree);
        }
        let pool = worktrees[0]
            .parent()
            .unwrap()
            .to_string_lossy()
            .into_owned();
        broker
            .store()
            .connection()
            .execute(
                "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 3000)
                 INSERT INTO sessions (worktree_path, branch, origin, status, created_at,
                    updated_at, last_activity_at, cleanup_state, closed_at, cleanup_completed_at)
                 SELECT ?1 || '/gone-' || i, 'agent/gone-' || i, 'spawned', 'cleaned', 1000,
                    1000, 1000, 'cleaned', 1000 + i, 1000 + i FROM n",
                rusqlite::params![pool],
            )
            .unwrap();
        let seen = std::rc::Rc::new(std::cell::RefCell::new(None));
        let hook_seen = seen.clone();
        let hook_worktrees = worktrees.clone();
        super::super::strip::set_before_backlog_hook(Some(Box::new(move || {
            *hook_seen.borrow_mut() = Some(
                hook_worktrees
                    .iter()
                    .filter(|worktree| worktree.join("node_modules").exists())
                    .count(),
            );
        })));

        let report = strip_pass(&broker);
        super::super::strip::set_before_backlog_hook(None);

        assert_eq!(
            *seen.borrow(),
            Some(0),
            "every checkout was stripped before the backlog count began"
        );
        assert_eq!(report.folders_found, 5, "{report:#?}");
        assert_eq!(report.checkouts_examined, 5, "{report:#?}");
        assert_eq!(report.checkouts_stripped, 5, "{report:#?}");
        assert_eq!(report.directories_stripped, 10, "{report:#?}");
        assert_eq!(report.backlog.closed_folders, 5, "{report:#?}");
        assert!(!report.more_remaining, "{report:#?}");
    }

    /// A sub-project's virtual environment (`backend/.venv`) is found and
    /// stripped with its witness, a marker file the repository declared
    /// under `[cleanup] venv_markers` included. An undeclared dotfile keeps
    /// its environment, and so does `.env` whatever is declared; the names
    /// (only the names) are reported for `broker status`.
    #[test]
    fn a_nested_sub_project_venv_is_stripped_with_its_witness() {
        let (_owner, _storage, mut broker) = fixture();
        let info = broker.main_root().join(".git/info");
        std::fs::create_dir_all(&info).unwrap();
        std::fs::write(info.join("exclude"), ".venv/\n").unwrap();
        std::fs::write(
            broker.main_root().join(".aethyme/config.toml"),
            "[cleanup]\nvenv_markers = [\".env-check.json\"]\n",
        )
        .unwrap();
        let (_session, worktree) = closed(&mut broker, "nested venv", |_| {});
        for project in ["backend", "worker", "api"] {
            let venv = worktree.join(project).join(".venv");
            std::fs::create_dir_all(venv.join("lib/python3.12/site-packages/dep")).unwrap();
            std::fs::create_dir_all(venv.join("bin")).unwrap();
            std::fs::write(venv.join("pyvenv.cfg"), "home = /usr/bin\n").unwrap();
            std::fs::write(venv.join(".gitignore"), "*\n").unwrap();
            std::fs::write(venv.join(".env-check.json"), "{}\n").unwrap();
        }
        std::fs::write(worktree.join("worker/.venv/.tool-state"), "x\n").unwrap();
        std::fs::write(worktree.join("api/.venv/.env"), "TOKEN=secret\n").unwrap();

        let report = strip_pass(&broker);

        assert_eq!(report.candidates_found, 3, "{report:#?}");
        assert_eq!(report.directories_stripped, 1, "{report:#?}");
        assert_eq!(
            report.refused.get("unexpected_content"),
            Some(&2),
            "{report:#?}"
        );
        assert!(!worktree.join("backend/.venv").exists());
        assert!(worktree.join("backend").is_dir());
        assert!(worktree.join("worker/.venv/.tool-state").exists());
        assert!(worktree.join("api/.venv/.env").exists());
        assert_eq!(
            report.venv_unexpected.iter().cloned().collect::<Vec<_>>(),
            [".env", ".tool-state"],
            "{report:#?}"
        );
        let progress = broker.next_checkout_strip_progress(
            &super::super::strip::CheckoutStripProgress::default(),
            &CheckoutRetirementReport {
                strip: report.clone(),
                ..CheckoutRetirementReport::default()
            },
        );
        assert_eq!(
            progress.venv_unexpected.keys().cloned().collect::<Vec<_>>(),
            [".env", ".tool-state"]
        );
    }

    /// A behind, locally edited primary checkout (its config lacks the
    /// marker) while the default branch's tip declares it: a real strip of
    /// a closed checkout removes the venv holding the marker file. A strip
    /// that ran before the tip declared it (and so remembered the checkout
    /// as handled) judges the checkout again once the declaration lands.
    #[test]
    fn a_marker_declared_only_on_the_integration_tip_strips_the_venv() {
        let (_owner, _storage, mut broker) = fixture();
        let root = broker.main_root().to_path_buf();
        let base = git(&root, &["rev-parse", "HEAD"]).trim().to_string();
        let local = "[cleanup]\nstrict = false\n";
        let publish_tip = |config: &str| {
            std::fs::write(root.join(".aethyme/config.toml"), config).unwrap();
            git(&root, &["add", "-f", ".aethyme/config.toml"]);
            git(&root, &["commit", "-qm", "tip"]);
            git(&root, &["update-ref", "refs/remotes/origin/main", "HEAD"]);
            git(&root, &["reset", "-q", "--hard", &base]);
            std::fs::write(root.join(".aethyme/config.toml"), local).unwrap();
        };
        let info = root.join(".git/info");
        std::fs::create_dir_all(&info).unwrap();
        std::fs::write(info.join("exclude"), ".venv/\n").unwrap();
        let (_session, worktree) = closed(&mut broker, "tip marker", |_| {});
        publish_tip(local);
        let venv = worktree.join("backend/.venv");
        std::fs::create_dir_all(venv.join("lib/python3.12/site-packages/dep")).unwrap();
        std::fs::write(venv.join("pyvenv.cfg"), "home = /usr/bin\n").unwrap();
        std::fs::write(venv.join(".env-check.json"), "{}\n").unwrap();

        let before = strip_pass(&broker);
        assert_eq!(before.directories_stripped, 0, "{before:#?}");
        assert!(venv.exists());

        publish_tip("[cleanup]\nvenv_markers = [\".env-check.json\"]\n");
        assert_eq!(
            aethyme_config::read_config_toml(&root.join(".aethyme"), "config")
                .unwrap()
                .unwrap()
                .1,
            local
        );
        let after = strip_pass(&broker);
        assert_eq!(after.directories_stripped, 1, "{after:#?}");
        assert!(!venv.exists());
        assert!(worktree.join("backend").is_dir());
    }

    /// The strip memo records the marker set it was written under. A failed
    /// tip read or a removed declaration only shrinks the set and leaves
    /// the memo alone (and is never recorded); a gained marker sends
    /// remembered checkouts back to be judged.
    #[test]
    fn the_strip_memo_resets_only_when_a_marker_is_gained() {
        let (_owner, _storage, mut broker) = fixture();
        let root = broker.main_root().to_path_buf();
        let base = git(&root, &["rev-parse", "HEAD"]).trim().to_string();
        let local = "[cleanup]\nstrict = false\n";
        let publish_tip = |config: &str| {
            std::fs::write(root.join(".aethyme/config.toml"), config).unwrap();
            git(&root, &["add", "-f", ".aethyme/config.toml"]);
            git(&root, &["commit", "-qm", "tip"]);
            git(&root, &["update-ref", "refs/remotes/origin/main", "HEAD"]);
            git(&root, &["reset", "-q", "--hard", &base]);
            std::fs::write(root.join(".aethyme/config.toml"), local).unwrap();
        };
        let tip_with = |name: &str| format!("[cleanup]\nvenv_markers = [\"{name}\"]\n");
        let info = root.join(".git/info");
        std::fs::create_dir_all(&info).unwrap();
        std::fs::write(info.join("exclude"), ".venv/\n").unwrap();
        let (_session, worktree) = closed(&mut broker, "memo markers", |_| {});
        let venv = worktree.join("backend/.venv");
        std::fs::create_dir_all(venv.join("lib")).unwrap();
        std::fs::write(venv.join("pyvenv.cfg"), "home = /usr/bin\n").unwrap();
        std::fs::write(venv.join(".env-check.json"), "{}\n").unwrap();
        let recorded = |broker: &crate::Broker| {
            broker.meta_json::<Vec<String>>(super::super::strip::CHECKOUT_STRIP_MARKERS_KEY)
        };

        publish_tip(&tip_with(".env-check.json"));
        let first = strip_pass(&broker);
        assert_eq!(first.directories_stripped, 1, "{first:#?}");
        assert_eq!(recorded(&broker), [".env-check.json"]);

        // A failed tip read (origin/HEAD pointing outside origin/ is a Git
        // error): the set shrinks, the memo is kept and not rewritten.
        git(
            &root,
            &[
                "symbolic-ref",
                "refs/remotes/origin/HEAD",
                "refs/heads/main",
            ],
        );
        let recorder = crate::phase_telemetry::Recorder::default();
        let failed = {
            let _installed = crate::phase_telemetry::install(recorder.clone());
            strip_pass(&broker)
        };
        assert_eq!(failed.skipped_remembered, 1, "{failed:#?}");
        assert_eq!(recorded(&broker), [".env-check.json"]);
        assert_eq!(
            recorder
                .totals()
                .1
                .get("checkout_strip_venv_markers_tip_read_failed"),
            Some(&1)
        );

        // A marker gained locally while the tip is unreadable is judged
        // again, but the incomplete set is not recorded.
        std::fs::write(root.join(".aethyme/config.toml"), tip_with(".local-marker")).unwrap();
        let local_gain = strip_pass(&broker);
        assert_eq!(local_gain.skipped_remembered, 0, "{local_gain:#?}");
        assert_eq!(recorded(&broker), [".env-check.json"]);

        // The declaration removed on a readable tip: still kept, not stored.
        git(
            &root,
            &[
                "symbolic-ref",
                "refs/remotes/origin/HEAD",
                "refs/remotes/origin/main",
            ],
        );
        publish_tip(local);
        let removed = strip_pass(&broker);
        assert_eq!(removed.skipped_remembered, 1, "{removed:#?}");
        assert_eq!(recorded(&broker), [".env-check.json"]);

        // A marker gained: the checkout is judged again and the set stored.
        publish_tip(&tip_with(".other-marker"));
        let gained = strip_pass(&broker);
        assert_eq!(gained.skipped_remembered, 0, "{gained:#?}");
        assert_eq!(recorded(&broker), [".other-marker"]);
    }

    /// A checkout kept only for a transient reason (here every Git probe
    /// fails) is backed off: the next pass skips it without counting it
    /// toward the cap, so a newer checkout is still stripped; once the
    /// backoff has passed and the probe works, it is stripped and the
    /// backoff cleared.
    #[test]
    fn a_transient_keep_backs_off_without_using_the_cap() {
        let (_owner, _storage, mut broker) = fixture();
        let (session, worktree) = closed_with_dependencies(&mut broker, "probe fails");
        super::super::strip::set_probes_fail_for_tests(true);
        let far = Instant::now() + Duration::from_secs(600);
        let pass = |broker: &crate::Broker, cap: usize| {
            let mut run = broker
                .begin_checkout_retirement_run(far)
                .unwrap()
                .expect("open paths resolve");
            broker.strip_closed_checkouts(&mut run, far, cap)
        };

        let first = pass(&broker, 1);

        assert_eq!(first.refused.get("probe_failed"), Some(&2), "{first:#?}");
        assert_eq!(first.backoff_set, 1, "{first:#?}");
        let backoff: std::collections::BTreeMap<i64, super::super::strip::StripBackoff> =
            broker.meta_json(super::super::strip::CHECKOUT_STRIP_BACKOFF_KEY);
        assert_eq!(backoff[&session.id].failures, 1, "{backoff:?}");

        super::super::strip::set_probes_fail_for_tests(false);
        let (_newer, newer_worktree) = closed_with_dependencies(&mut broker, "newer");
        let second = pass(&broker, 1);

        assert_eq!(second.skipped_backoff, 1, "{second:#?}");
        assert_eq!(second.checkouts_stripped, 1, "{second:#?}");
        assert!(!newer_worktree.join("node_modules").exists());
        assert!(worktree.join("node_modules").exists());

        broker
            .update_meta_json(
                super::super::strip::CHECKOUT_STRIP_BACKOFF_KEY,
                |stored: &mut std::collections::BTreeMap<
                    i64,
                    super::super::strip::StripBackoff,
                >| {
                    for entry in stored.values_mut() {
                        entry.until_ms = 0;
                    }
                },
            )
            .unwrap();
        let third = pass(&broker, 1);

        assert_eq!(third.checkouts_stripped, 1, "{third:#?}");
        assert!(!worktree.join("node_modules").exists());
        let backoff: std::collections::BTreeMap<i64, super::super::strip::StripBackoff> =
            broker.meta_json(super::super::strip::CHECKOUT_STRIP_BACKOFF_KEY);
        assert!(backoff.is_empty(), "{backoff:?}");
    }

    /// Every outcome of a pass is a phase counter by reason, beside the
    /// discovery, proof and move timings, so the next reading shows what
    /// the lane did and where its time went.
    #[test]
    fn every_strip_outcome_is_counted_by_reason() {
        let (_owner, _storage, mut broker) = fixture();
        let (_session, _worktree) = closed_with_dependencies(&mut broker, "counted");
        let (_kept, kept_worktree) = closed(&mut broker, "counted kept", |_| {});
        std::fs::create_dir_all(kept_worktree.join("node_modules/dep")).unwrap();
        let (_empty, _empty_worktree) = closed(&mut broker, "counted empty", |_| {});
        let recorder = crate::phase_telemetry::Recorder::default();
        let installed = crate::phase_telemetry::install(recorder.clone());

        let report = strip_pass(&broker);
        drop(installed);

        let (_millis, counts) = recorder.totals();
        let count = |name: &str| counts.get(name).copied().unwrap_or(0);
        assert_eq!(count("checkout_strip_examined"), 3, "{counts:?}");
        assert_eq!(count("checkout_strip_stripped_checkout"), 1, "{counts:?}");
        assert_eq!(count("checkout_strip_stripped_directory"), 2, "{counts:?}");
        assert_eq!(
            count("checkout_strip_stripped_node_modules"),
            2,
            "{counts:?}"
        );
        assert_eq!(count("checkout_strip_found_node_modules"), 3, "{counts:?}");
        assert_eq!(
            count("checkout_strip_refused_witness_missing"),
            1,
            "{counts:?}"
        );
        assert_eq!(count("checkout_strip_nothing_found"), 1, "{counts:?}");
        for span in [
            "checkout_strip_folder_listing",
            "checkout_strip_preconditions",
            "checkout_strip_discover",
            "checkout_strip_prove",
            "checkout_strip_move",
            "checkout_strip_backlog",
        ] {
            assert!(count(span) > 0, "{span}: {counts:?}");
        }
        assert_eq!(
            report.refused.get("witness_missing"),
            Some(&1),
            "{report:#?}"
        );
        let attached = recorder.attachments();
        assert_eq!(
            attached["checkout_strip"]["directories_stripped"],
            serde_json::json!(2),
            "{attached:?}"
        );
    }

    /// A folder whose recorded sessions are all cleaned is retired through
    /// any of them: no row is kept as superseded by another cleaned one.
    #[test]
    fn a_path_with_several_cleaned_rows_is_retired() {
        let (_owner, _storage, mut broker) = fixture();
        exclude_node_modules(&broker);
        let (session, worktree) = closed(&mut broker, "reused cleaned", |_| {});
        std::fs::create_dir_all(worktree.join("node_modules/dep")).unwrap();
        std::fs::write(
            worktree.join("node_modules/.modules.yaml"),
            "layoutVersion: 5\n",
        )
        .unwrap();
        broker
            .store()
            .set_session_status(session.id, crate::SessionStatus::Cleaned, None)
            .unwrap();
        let again = record_again_at_path(&broker, &session, "cleaned");
        let first = broker.store_ref().session(session.id).unwrap();
        let second = broker.store_ref().session(again).unwrap();
        assert_eq!(broker.reused_path_keep(&first, &worktree, true), None);
        assert_eq!(broker.reused_path_keep(&second, &worktree, true), None);

        let report = run(&mut broker);

        assert_eq!(report.strip.directories_stripped, 1, "{report:#?}");
        assert_eq!(report.retired_cleaned_leftovers, 1, "{report:#?}");
        assert_eq!(report.kept.get("leftover_superseded"), None, "{report:#?}");
        assert!(retired_away(&worktree));
    }

    /// A cleaned row never takes a folder from a closed row at the same
    /// path: the closed session owns it and its own judgement (plan and
    /// archive) retires it.
    #[test]
    fn a_path_with_a_closed_row_keeps_the_cleaned_leftover() {
        let (_owner, _storage, mut broker) = fixture();
        let (session, worktree) = closed(&mut broker, "reused closed", |_| {});
        let again = record_again_at_path(&broker, &session, "cleaned");
        let closed_row = broker.store_ref().session(session.id).unwrap();
        let cleaned_row = broker.store_ref().session(again).unwrap();
        assert_eq!(closed_row.cleanup_state, crate::SessionCleanupState::Closed);
        assert_eq!(
            broker.reused_path_keep(&cleaned_row, &worktree, false),
            Some("leftover_superseded")
        );
        assert_eq!(broker.reused_path_keep(&closed_row, &worktree, false), None);

        let report = run(&mut broker);

        assert_eq!(report.retired_clean, 1, "{report:#?}");
        assert_eq!(report.retired_cleaned_leftovers, 0, "{report:#?}");
        assert!(retired_away(&worktree));
        assert!(is_cleaned(&broker, session.id));
    }

    /// Open paths that take most of the window (0.8.122 on the busiest
    /// repository: 89 s) no longer leave the laps nothing: each phase gets a
    /// floor of the lane's time, and the closed lap still retires.
    #[test]
    fn a_slow_open_path_resolution_leaves_the_laps_their_share() {
        let (_owner, _storage, mut broker) = fixture();
        let (session, worktree) = closed(&mut broker, "slow open paths", |_| {});
        super::AFTER_OPEN_PATHS.with(|cell| {
            *cell.borrow_mut() = Some(Box::new(|| {
                std::thread::sleep(Duration::from_secs(7));
            }));
        });

        // A 12-second lane whose open paths take 7 s: the sweep window ends
        // at 8 s, so the old shares (strip to 4 s, closed lap to 6 s) had
        // passed before the laps began.
        let report = broker
            .run_checkout_retirement(Instant::now() + Duration::from_secs(12))
            .unwrap();
        super::AFTER_OPEN_PATHS.with(|cell| *cell.borrow_mut() = None);

        assert_eq!(report.retired_clean, 1, "{report:#?}");
        assert!(retired_away(&worktree));
        assert!(is_cleaned(&broker, session.id));
    }

    /// The median of the plans that completed: the lower middle of an even
    /// count, none without one.
    #[test]
    fn inspection_stats_report_the_median_successful_plan() {
        let mut stats = super::InspectionStats::default();
        assert_eq!(stats.median_succeeded_ms(), None);
        stats.succeeded_ms = vec![5];
        assert_eq!(stats.median_succeeded_ms(), Some(5));
        stats.succeeded_ms = vec![9, 1, 7, 3];
        assert_eq!(stats.median_succeeded_ms(), Some(3));
        stats.succeeded_ms = vec![9, 1, 7];
        assert_eq!(stats.median_succeeded_ms(), Some(7));
    }

    /// A lap inspection's listings get the retirement allowance instead of
    /// 15 s, only while its scope is held, and the previous one comes back.
    #[test]
    fn the_inspection_allowance_applies_only_inside_its_scope() {
        assert_eq!(
            crate::cleanup_resolve::cleanup_listing_allowance(),
            Duration::from_secs(15)
        );
        {
            let _scope = crate::cleanup_resolve::InspectionAllowanceScope::enter(
                super::RETIRE_INSPECTION_ALLOWANCE,
            );
            assert_eq!(
                crate::cleanup_resolve::cleanup_listing_allowance(),
                Duration::from_secs(60)
            );
        }
        assert_eq!(
            crate::cleanup_resolve::cleanup_listing_allowance(),
            Duration::from_secs(15)
        );
    }

    /// A planning context captured under a deadline that has passed plans
    /// again once moved to the current lap's deadline (the cleaned lap
    /// reuses the closed lap's context).
    #[test]
    #[ignore = "exercises the archive or plan path that retirement no longer takes; phase 5 deletes or rewrites it"]
    fn a_context_moved_to_a_later_deadline_plans_after_the_first_passed() {
        let (_owner, _storage, mut broker) = fixture();
        let (session, _worktree) = closed(&mut broker, "later lap", |_| {});
        let mut context = broker
            .cleanup_resolve_retirement_context_until(Some(
                Instant::now() + Duration::from_secs(30),
            ))
            .unwrap();
        context.set_deadline(Instant::now());
        std::thread::sleep(Duration::from_millis(20));
        assert!(
            broker
                .cleanup_resolve_retirement_plan_with_context(session.id, false, &context)
                .is_err(),
            "a deadline already past starts no Git call"
        );

        context.set_deadline(Instant::now() + Duration::from_secs(60));

        broker
            .cleanup_resolve_retirement_plan_with_context(session.id, false, &context)
            .expect("plans under the later deadline");
    }

    fn calm_host() -> crate::checkout_trash::HostPressure {
        crate::checkout_trash::HostPressure::default()
    }

    /// The lane process judges the closed backlog with the same judgement
    /// as the worker's laps and ends once both laps reached their end,
    /// recording its inspections.
    #[test]
    fn the_retirement_lane_process_retires_the_backlog_and_ends() {
        let (_owner, _storage, mut broker) = fixture();
        let backlog = (0..2)
            .map(|index| closed(&mut broker, &format!("lane {index}"), |_| {}))
            .collect::<Vec<_>>();
        let host = tempfile::tempdir().unwrap();
        let recorder = crate::phase_telemetry::Recorder::default();

        let lane = {
            let _installed = crate::phase_telemetry::install(recorder.clone());
            broker.run_checkout_retirement_lane_process(host.path(), calm_host)
        };

        assert_eq!(lane.end_reason, "backlog_done", "{lane:#?}");
        assert_eq!(lane.examined, 2, "{lane:#?}");
        assert_eq!(lane.retired, 2, "{lane:#?}");
        for (session, worktree) in backlog {
            assert!(retired_away(&worktree));
            assert!(is_cleaned(&broker, session.id));
        }
        assert!(
            recorder
                .attachments()
                .contains_key("checkout_retirement_lane")
        );
        assert!(
            !broker.checkout_retirement_lane_present(host.path()),
            "the lane lock is let go"
        );
    }

    /// A second lane process of the same repository ends at once, and one
    /// at critical memory pressure ends before judging anything.
    #[test]
    fn the_retirement_lane_runs_once_per_repository_and_yields_to_pressure() {
        let (_owner, _storage, mut broker) = fixture();
        let (_session, worktree) = closed(&mut broker, "lane bounds", |_| {});
        let host = tempfile::tempdir().unwrap();
        {
            let _held = crate::checkout_trash::try_catchup_lane_lock(
                &broker.checkout_retirement_lane_lock_path(host.path()),
                broker.main_root(),
            )
            .unwrap()
            .expect("lock free");
            assert!(broker.checkout_retirement_lane_present(host.path()));
            assert!(!broker.checkout_retirement_lane_needed(host.path()));
            let lane = broker.run_checkout_retirement_lane_process(host.path(), calm_host);
            assert_eq!(lane.end_reason, "lane_present", "{lane:#?}");
        }

        let lane = broker.run_checkout_retirement_lane_process(host.path(), critical_memory);

        assert_eq!(lane.end_reason, "pressure", "{lane:#?}");
        assert_eq!(lane.examined, 0);
        assert!(worktree.exists());
    }

    /// A judgement that never had its volume's turn is no verdict: the lap
    /// stops there with its own reason and leaves the cursor before that
    /// checkout, instead of passing over it and every checkout after it.
    #[test]
    fn a_missing_volume_turn_stops_the_lap_without_moving_the_cursor() {
        let (_owner, _storage, mut broker) = fixture();
        let (_first, first_worktree) = closed(&mut broker, "turn first", |_| {});
        let (_second, second_worktree) = closed(&mut broker, "turn second", |_| {});
        let host = tempfile::tempdir().unwrap();
        let path = host.path().join("checkout-retirement-volume-1.lock");
        let _held = super::lane::take_volume_turn(&path, Instant::now() + Duration::from_secs(1))
            .unwrap()
            .expect("free turn");
        // No stored cursor reads as the start of the lap, 0.
        let cursor_before = broker
            .store_ref()
            .meta_get(CHECKOUT_RETIREMENT_CURSOR_KEY)
            .unwrap()
            .and_then(|value| value.parse::<i64>().ok())
            .unwrap_or(0);
        let deadline = Instant::now() + Duration::from_secs(2);
        let mut run = broker
            .begin_checkout_retirement_run(deadline)
            .unwrap()
            .expect("open paths resolve");
        run.volume_turn = Some(path.clone());
        let mut report = CheckoutRetirementReport::default();

        let complete = broker
            .retirement_lap(&mut run, &mut report, false, deadline)
            .unwrap();

        assert!(!complete, "{report:#?}");
        assert_eq!(report.closed_stop, "volume_turn_unavailable", "{report:#?}");
        assert_eq!(
            report.kept.get("volume_turn_unavailable"),
            Some(&1),
            "{report:#?}"
        );
        assert_eq!(
            broker
                .store_ref()
                .meta_get(CHECKOUT_RETIREMENT_CURSOR_KEY)
                .unwrap()
                .and_then(|value| value.parse::<i64>().ok())
                .unwrap_or(0),
            cursor_before,
            "the cursor stays before the checkout that was not judged"
        );
        assert!(first_worktree.exists() && second_worktree.exists());
    }

    /// While the lane lock is held (the lane process lives), the worker's
    /// run leaves both laps to it; the strip passes still run.
    #[test]
    fn the_worker_leaves_its_laps_to_a_live_lane_process() {
        let (_owner, _storage, mut broker) = fixture();
        let (_session, worktree) = closed(&mut broker, "lane owns laps", |_| {});
        let Some((host_dir, _)) = crate::host_state::resolve_host_state_dir() else {
            return;
        };
        let _lane = crate::checkout_trash::try_catchup_lane_lock(
            &broker.checkout_retirement_lane_lock_path(&host_dir),
            broker.main_root(),
        )
        .unwrap()
        .expect("lock free");

        let report = run(&mut broker);

        assert_eq!(
            report.closed_stop, "not_reached_lane_process",
            "{report:#?}"
        );
        assert_eq!(report.examined, 0, "{report:#?}");
        assert!(worktree.exists());
    }

    /// A waiter's note names it while fresh, and only then.
    #[test]
    fn a_volume_turn_waiter_note_is_fresh_for_a_second() {
        let host = tempfile::tempdir().unwrap();
        let note = host.path().join("turn.waiting");
        std::fs::write(&note, "pid 42 at 10000\n").unwrap();
        assert_eq!(super::lane::fresh_waiter(&note, 10_500), Some(42));
        assert_eq!(super::lane::fresh_waiter(&note, 11_000), None);
        std::fs::write(&note, "garbage").unwrap();
        assert_eq!(super::lane::fresh_waiter(&note, 10_500), None);
    }

    /// An incomplete open-file observation that used its whole budget ran
    /// out of time (retried longer); one that ended early was refused.
    #[test]
    fn an_incomplete_observation_is_judged_by_its_duration() {
        let budget = Duration::from_secs(10);
        assert_eq!(
            super::process_use_failure(Duration::from_millis(10_400), budget),
            super::ProcessUseFailure::TimedOut
        );
        assert_eq!(
            super::process_use_failure(Duration::from_millis(9_000), budget),
            super::ProcessUseFailure::TimedOut
        );
        assert_eq!(
            super::process_use_failure(Duration::from_millis(300), budget),
            super::ProcessUseFailure::Refused
        );
    }

    /// A lap with less time left than an inspection's allowance does not
    /// start one: it stops with its own reason and leaves the cursor
    /// before that checkout, for the next lap to start with.
    #[test]
    #[ignore = "exercises the archive or plan path that retirement no longer takes; phase 5 deletes or rewrites it"]
    fn a_lap_does_not_start_an_inspection_it_cannot_give_its_allowance() {
        let (_owner, _storage, mut broker) = fixture();
        let (_session, worktree) = closed(&mut broker, "too little lap", |_| {});
        let cursor = |broker: &crate::Broker| {
            broker
                .store_ref()
                .meta_get(CHECKOUT_RETIREMENT_CURSOR_KEY)
                .unwrap()
                .and_then(|value| value.parse::<i64>().ok())
                .unwrap_or(0)
        };
        let before = cursor(&broker);
        let mut run = broker
            .begin_checkout_retirement_run(Instant::now() + Duration::from_secs(30))
            .unwrap()
            .expect("open paths resolve");
        // Less than the (test) minimum left when the plan would start.
        let deadline = Instant::now() + Duration::from_millis(900);
        run.deadline = deadline;
        let mut report = CheckoutRetirementReport::default();

        let complete = broker
            .retirement_lap(&mut run, &mut report, false, deadline)
            .unwrap();

        assert!(!complete, "{report:#?}");
        assert_eq!(report.closed_stop, "inspection_deferred", "{report:#?}");
        assert_eq!(run.inspections.started, 0, "{report:#?}");
        assert_eq!(cursor(&broker), before);
        assert!(worktree.exists());
    }

    /// Lane runs that retire nothing count up (a run that ran no slice
    /// leaves the count), and one that retires resets it; the lane's own
    /// run records it.
    #[test]
    fn lane_runs_that_retire_nothing_are_counted_for_status() {
        let idle = super::lane::RetirementLaneReport {
            examined: 24,
            inspections_started: 16,
            inspections_failed: 12,
            inspections_cut_by_deadline: 4,
            slices: 5,
            end_reason: "backlog_done",
            ..Default::default()
        };
        let mut record = super::RetirementLaneRecord::default();
        for _ in 0..super::RETIRE_LANE_IDLE_ADVICE_AT {
            record = super::lane::next_lane_record(&record, &idle, 1);
        }
        assert_eq!(
            record.runs_without_retirement,
            super::RETIRE_LANE_IDLE_ADVICE_AT
        );
        assert_eq!(record.last_inspections_failed, 12);
        let no_slice = super::lane::RetirementLaneReport {
            end_reason: "lane_present",
            ..Default::default()
        };
        assert_eq!(
            super::lane::next_lane_record(&record, &no_slice, 2).runs_without_retirement,
            super::RETIRE_LANE_IDLE_ADVICE_AT
        );
        assert_eq!(
            super::lane::next_lane_record(&record, &no_slice, 2).last_at_ms,
            1,
            "only a run with a slice is a recent one"
        );
        let retired = super::lane::RetirementLaneReport {
            retired: 1,
            slices: 1,
            ..Default::default()
        };
        assert_eq!(
            super::lane::next_lane_record(&record, &retired, 3).runs_without_retirement,
            0
        );

        let (_owner, _storage, mut broker) = fixture();
        let host = tempfile::tempdir().unwrap();
        let lane = broker.run_checkout_retirement_lane_process(host.path(), calm_host);
        assert_eq!(lane.retired, 0, "{lane:#?}");
        let stored = broker.checkout_retirement_lane_record();
        assert_eq!(stored.last_end_reason, lane.end_reason);
        // Only a run with a slice sets the time.
        assert_eq!(stored.last_at_ms > 0, lane.slices > 0, "{lane:#?}");
    }

    /// Runs `hook` before each timed step of a judgement, until dropped.
    struct BeforeStep;

    impl BeforeStep {
        fn set(hook: impl FnMut(&mut RetireRun, &'static str) + 'static) -> Self {
            super::BEFORE_TIMED_STEP.with(|cell| *cell.borrow_mut() = Some(Box::new(hook)));
            Self
        }

        /// The judgement's deadline passes as `cut` starts.
        fn cut(cut: &'static str) -> Self {
            Self::set(move |run, step| {
                if step == cut {
                    run.deadline = Instant::now();
                    run.archive_deadline = run.deadline;
                }
            })
        }
    }

    impl Drop for BeforeStep {
        fn drop(&mut self) {
            super::BEFORE_TIMED_STEP.with(|cell| *cell.borrow_mut() = None);
        }
    }

    /// A closed checkout that needs an archive.
    fn closed_needing_archive(
        broker: &mut crate::Broker,
        label: &str,
    ) -> (crate::Session, PathBuf) {
        closed(broker, label, |worktree| {
            std::fs::write(worktree.join("notes.txt"), "untracked notes\n").unwrap();
        })
    }

    /// Remember that an attempt ran out of time on `session`'s checkout,
    /// long enough ago to be judged again.
    fn ran_out_of_time(broker: &crate::Broker, session: &crate::Session) {
        broker.remember_keep(session, "out_of_time", None);
        broker
            .update_meta_json(
                CHECKOUT_RETIREMENT_KEEPS_KEY,
                |keeps: &mut std::collections::BTreeMap<i64, RetireKeep>| {
                    keeps.get_mut(&session.id).unwrap().at_ms = 0;
                },
            )
            .unwrap();
    }

    /// A lane process's run with `left` of its slice.
    fn lane_run(broker: &crate::Broker, host: &Path, left: Duration) -> RetireRun {
        let mut run = broker
            .begin_checkout_retirement_run(Instant::now() + Duration::from_secs(60))
            .unwrap()
            .expect("open paths resolve");
        run.deadline = Instant::now() + left;
        run.archive_deadline = run.deadline;
        run.volume_turn = Some(host.join("checkout-retirement-volume-1.lock"));
        run.lane_end = Some(Instant::now() + Duration::from_secs(60 * 60));
        run.long_slot = true;
        run
    }

    fn lap(broker: &mut crate::Broker, run: &mut RetireRun) -> CheckoutRetirementReport {
        let mut report = CheckoutRetirementReport::default();
        broker
            .retirement_lap(
                run,
                &mut report,
                false,
                Instant::now() + Duration::from_secs(600),
            )
            .unwrap();
        report
    }

    /// Observe a process using `path`.
    fn a_process_uses(path: &Path) {
        crate::session_holder::set_process_use_snapshot_for_tests(Some(
            crate::reclaim::OpenFileSnapshot::Complete(vec![crate::reclaim::OpenFileUse {
                pid: std::process::id(),
                command: "build".into(),
                descriptor: "cwd".into(),
                file_type: Some("DIR".into()),
                path: path.to_path_buf(),
            }]),
        ));
    }

    /// A lane's archive cut after a full slice is remembered: the next lap
    /// does not redo it, and a changed checkout is judged again.
    #[test]
    #[ignore = "exercises the archive or plan path that retirement no longer takes; phase 5 deletes or rewrites it"]
    fn an_archive_cut_by_its_deadline_is_not_redone_every_slice() {
        let (_owner, _storage, mut broker) = fixture();
        let (session, worktree) = closed_needing_archive(&mut broker, "cut archive");
        let host = tempfile::tempdir().unwrap();
        let mut run = lane_run(&broker, host.path(), Duration::from_secs(300));

        let cut = BeforeStep::cut("archive");
        let first = lap(&mut broker, &mut run);
        assert_eq!(first.kept.get("out_of_time"), Some(&1), "{first:#?}");
        let keep = broker
            .checkout_retirement_keeps()
            .remove(&session.id)
            .expect("remembered");
        assert_eq!((keep.attempts, keep.out_of_time), (1, true));

        let second = lap(&mut broker, &mut run);
        assert_eq!(second.examined, 0, "{second:#?}");
        assert_eq!(second.keep_memo_skips, 1, "{second:#?}");
        drop(cut);

        git(&worktree, &["add", "notes.txt"]);
        let third = lap(&mut broker, &mut run);
        assert_eq!(third.retired_archived, 1, "{third:#?}");
        assert!(retired_away(&worktree));
    }

    /// A plan and an abandoned operation's archive cut after a full slice
    /// are remembered too.
    #[test]
    #[ignore = "exercises the archive or plan path that retirement no longer takes; phase 5 deletes or rewrites it"]
    fn a_cut_plan_or_operation_archive_is_remembered() {
        for step in ["plan", "operation"] {
            let (_owner, _storage, mut broker) = fixture();
            let session = if step == "plan" {
                closed_needing_archive(&mut broker, "cut plan").0
            } else {
                abandoned_merge(&mut broker).session
            };
            let host = tempfile::tempdir().unwrap();
            let mut run = lane_run(&broker, host.path(), Duration::from_secs(300));
            let _cut = BeforeStep::cut(step);

            let outcome = broker.retire_closed_checkout(session.id, &mut run).unwrap();

            assert_eq!(outcome, RetireOutcome::Kept("out_of_time"), "{step}");
            assert!(Path::new(&session.worktree_path).exists());
        }
    }

    /// A lane's cut after less than a full slice stops the lap with the
    /// cursor before the checkout, once; the next slice gives it a whole
    /// one. Outside the lane a cut is never remembered.
    #[test]
    #[ignore = "exercises the archive or plan path that retirement no longer takes; phase 5 deletes or rewrites it"]
    fn a_short_cut_is_tried_once_more_with_a_whole_slice() {
        let (_owner, _storage, mut broker) = fixture();
        let (session, _) = closed_needing_archive(&mut broker, "short cut");
        let host = tempfile::tempdir().unwrap();
        let _cut = BeforeStep::cut("archive");

        let mut worker = lane_run(&broker, host.path(), Duration::from_secs(300));
        worker.lane_end = None;
        let outcome = broker
            .retire_closed_checkout(session.id, &mut worker)
            .unwrap();
        assert_eq!(outcome, RetireOutcome::Kept("deadline"));
        assert!(broker.checkout_retirement_keeps().is_empty());

        let mut run = lane_run(&broker, host.path(), Duration::from_secs(200));
        let first = lap(&mut broker, &mut run);
        assert_eq!(first.closed_stop, "cut_short", "{first:#?}");
        assert!(broker.checkout_retirement_keeps().is_empty());

        // Still a short slice: the checkout gets its own whole one.
        let second = lap(&mut broker, &mut run);
        assert_eq!(second.kept.get("out_of_time"), Some(&1), "{second:#?}");
        assert!(run.granted > super::RETIRE_FULL_SLICE, "{:?}", run.granted);

        // Not with the lane itself ending: passed over, not retried again.
        broker.forget_keep(session.id);
        run.lane_end = Some(Instant::now() + Duration::from_secs(200));
        let third = lap(&mut broker, &mut run);
        assert_eq!(third.kept.get("deadline"), Some(&1), "{third:#?}");
        assert_eq!(third.closed_stop, "lap_complete", "{third:#?}");
    }

    /// A lane's plan that succeeds but leaves too little for the archive is a
    /// cut like any other; outside the lane it only waits.
    #[test]
    #[ignore = "exercises the archive or plan path that retirement no longer takes; phase 5 deletes or rewrites it"]
    fn a_plan_that_leaves_no_time_for_its_archive_is_a_cut() {
        let (_owner, _storage, mut broker) = fixture();
        let (session, _) = closed_needing_archive(&mut broker, "slow plan");
        let host = tempfile::tempdir().unwrap();
        let _slow = BeforeStep::set(|run, step| {
            if step == "plan" {
                run.archive_deadline = Instant::now() + Duration::from_secs(30);
            }
        });
        for (left, in_lane, expected) in [
            (300, false, "archive_deferred"),
            (200, true, "cut_short"),
            (300, true, "out_of_time"),
        ] {
            let mut run = lane_run(&broker, host.path(), Duration::from_secs(left));
            if !in_lane {
                run.lane_end = None;
            }
            assert_eq!(
                broker.retire_closed_checkout(session.id, &mut run).unwrap(),
                RetireOutcome::Kept(expected)
            );
        }
        assert!(!broker.checkout_retirement_owns(session.id));
    }

    /// In the lane process the next attempt gets 20 minutes, whatever is left of the slice, which keeps its own deadline; one
    /// per lane run.
    #[test]
    #[ignore = "exercises the archive or plan path that retirement no longer takes; phase 5 deletes or rewrites it"]
    fn a_checkout_that_ran_out_of_time_gets_longer_once_per_lane_run() {
        let (_owner, _storage, mut broker) = fixture();
        let (first, first_worktree) = closed_needing_archive(&mut broker, "long first");
        let (second, _) = closed_needing_archive(&mut broker, "long second");
        ran_out_of_time(&broker, &first);
        ran_out_of_time(&broker, &second);
        let host = tempfile::tempdir().unwrap();
        // Less than an archive needs: only the longer deadline allows it.
        let mut run = lane_run(&broker, host.path(), Duration::from_secs(30));
        let slice = run.deadline;

        let outcome = broker.retire_closed_checkout(first.id, &mut run).unwrap();

        assert!(outcome.retired(), "{outcome:?}");
        assert!(retired_away(&first_worktree));
        assert_eq!(run.granted, super::lane::RETIRE_LONG_JUDGEMENT);
        assert_eq!((run.deadline, run.archive_deadline), (slice, slice));
        assert_eq!(
            broker.retire_closed_checkout(second.id, &mut run).unwrap(),
            RetireOutcome::Kept("deferred_to_lane"),
            "one long judgement per lane run"
        );

        let mut next = lane_run(&broker, host.path(), Duration::from_secs(30));
        let outcome = broker.retire_closed_checkout(second.id, &mut next).unwrap();
        assert!(outcome.retired(), "{outcome:?}");
        assert_eq!(next.granted, super::lane::RETIRE_LONG_JUDGEMENT);
    }

    /// A cheap keep, and an abandoned operation's archive, leave the lane
    /// run's long judgement to the next checkout.
    #[test]
    #[ignore = "exercises the archive or plan path that retirement no longer takes; phase 5 deletes or rewrites it"]
    fn a_judgement_that_does_not_need_it_leaves_the_long_one() {
        let (_owner, _storage, mut broker) = fixture();
        let (held, held_worktree) = closed_needing_archive(&mut broker, "held");
        let operation = abandoned_merge(&mut broker).session;
        let (waiting, _) = closed_needing_archive(&mut broker, "waiting");
        for session in [&held, &operation, &waiting] {
            ran_out_of_time(&broker, session);
        }
        a_process_uses(&std::fs::canonicalize(&held_worktree).unwrap());
        let host = tempfile::tempdir().unwrap();
        let mut run = lane_run(&broker, host.path(), Duration::from_secs(300));

        assert_eq!(
            broker.retire_closed_checkout(held.id, &mut run).unwrap(),
            RetireOutcome::Kept("process_using_checkout")
        );
        assert!(run.long_slot);
        let cut = BeforeStep::cut("operation");
        assert_eq!(
            broker
                .retire_closed_checkout(operation.id, &mut run)
                .unwrap(),
            RetireOutcome::Kept("out_of_time")
        );
        drop(cut);
        assert!(run.long_slot);
        let outcome = broker.retire_closed_checkout(waiting.id, &mut run).unwrap();
        assert!(outcome.retired(), "{outcome:?}");
        assert!(!run.long_slot);
    }

    /// The worker leaves the checkout to the lane while one ran recently,
    /// and tries it itself otherwise; a lane that ends too soon defers it.
    #[test]
    #[ignore = "exercises the archive or plan path that retirement no longer takes; phase 5 deletes or rewrites it"]
    fn a_checkout_that_ran_out_of_time_waits_for_a_lane_unless_none_runs() {
        let (_owner, _storage, mut broker) = fixture();
        let (session, worktree) = closed_needing_archive(&mut broker, "long waits");
        ran_out_of_time(&broker, &session);
        let host = tempfile::tempdir().unwrap();
        let mut ending = lane_run(&broker, host.path(), Duration::from_secs(300));
        ending.lane_end = Some(Instant::now() + Duration::from_secs(300));
        assert_eq!(
            broker
                .retire_closed_checkout(session.id, &mut ending)
                .unwrap(),
            RetireOutcome::Kept("deferred_to_lane")
        );
        assert_eq!(broker.checkout_retirement_keeps()[&session.id].attempts, 1);

        let record = |broker: &crate::Broker, last_at_ms: i64| {
            let record = super::RetirementLaneRecord {
                last_at_ms,
                last_end_reason: "backlog_done".into(),
                ..Default::default()
            };
            broker
                .store_ref()
                .meta_set(
                    super::lane::CHECKOUT_RETIREMENT_LANE_RECORD_KEY,
                    &serde_json::to_string(&record).unwrap(),
                )
                .unwrap();
        };
        record(&broker, crate::clock::epoch_ms());
        let report = run(&mut broker);
        assert_eq!(report.kept.get("deferred_to_lane"), Some(&1), "{report:#?}");
        assert!(worktree.exists());

        record(
            &broker,
            crate::clock::epoch_ms() - super::RETIRE_LANE_RECENT_MS,
        );
        let report = run(&mut broker);
        assert_eq!(report.retired_archived, 1, "{report:#?}");
    }

    /// Attempts go on through the keeps of one checkout's archives, so
    /// neither its back-off nor its budget starts again.
    #[test]
    #[ignore = "exercises archive keeps that retirement no longer records (obsolete keeps are discarded on read); phase 5 deletes or rewrites it"]
    fn archive_attempts_are_counted_through_their_reasons() {
        let (_owner, _storage, mut broker) = fixture();
        let (session, _) = closed_needing_archive(&mut broker, "alternating");
        for reason in ["out_of_time", "archive_cleanup_failed", "out_of_time"] {
            broker.remember_keep(&session, reason, None);
        }
        let keep = broker.checkout_retirement_keeps()[&session.id].clone();
        assert_eq!((keep.attempts, keep.out_of_time), (3, true));
        assert!(broker.ran_out_of_time(&session));
        broker.remember_keep(&session, "lease_held", None);
        let keep = broker.checkout_retirement_keeps()[&session.id].clone();
        assert_eq!((keep.attempts, keep.out_of_time), (1, false));
    }

    /// A turn lock that cannot be opened is not a held one: the lane ends
    /// `error` after its first slice, counted as a run that retired nothing.
    #[test]
    fn a_turn_lock_that_cannot_be_opened_ends_the_lane() {
        let (_owner, _storage, mut broker) = fixture();
        let (_session, worktree) = closed(&mut broker, "no turn lock", |_| {});
        let host = tempfile::tempdir().unwrap();
        let pool = broker
            .require_bound_repository_worktree_root("test")
            .unwrap();
        // A directory where the lock file belongs.
        std::fs::create_dir(host.path().join(format!(
            "checkout-retirement-volume-{}.lock",
            super::lane::volume_key(&pool)
        )))
        .unwrap();

        let lane = broker.run_checkout_retirement_lane_process(host.path(), calm_host);

        assert_eq!(lane.end_reason, "error", "{lane:#?}");
        assert_eq!(lane.slices, 1, "{lane:#?}");
        assert!(worktree.exists());
        let record = broker.checkout_retirement_lane_record();
        assert_eq!(record.runs_without_retirement, 1);
    }

    /// The archive phase's steps are told apart.
    #[test]
    #[ignore = "exercises the archive or plan path that retirement no longer takes; phase 5 deletes or rewrites it"]
    fn an_archived_retirement_records_each_step() {
        let (_owner, _storage, mut broker) = fixture();
        let (session, _) = closed_needing_archive(&mut broker, "archive spans");
        let host = tempfile::tempdir().unwrap();
        let mut run = lane_run(&broker, host.path(), Duration::from_secs(300));
        let recorder = crate::phase_telemetry::Recorder::default();

        let outcome = {
            let _installed = crate::phase_telemetry::install(recorder.clone());
            broker.retire_closed_checkout(session.id, &mut run).unwrap()
        };

        assert!(outcome.retired(), "{outcome:?}");
        let (_, counts) = recorder.totals();
        for name in [
            "checkout_retirement_volume_turn_wait",
            "checkout_retirement_volume_turn_held",
            "recovery_archive_apply_plan",
            "recovery_archive_apply_copy",
            "recovery_archive_apply_read_back",
            "recovery_archive_apply_sync",
            "recovery_archive_apply_replan_under_claim",
            "recovery_archive_apply_verify_under_claim",
        ] {
            assert!(counts.contains_key(name), "{name}: {counts:#?}");
        }
    }

    /// Implicit (diff-derived) leases left on a closed session do not keep
    /// its checkout: they are released and the checkout retires.
    #[test]
    fn a_closed_sessions_implicit_leases_do_not_keep_its_checkout() {
        let (_owner, _storage, mut broker) = fixture();
        let (session, worktree) = closed(&mut broker, "stale implicit lease", |_| {});
        broker
            .store()
            .set_implicit_leases(session.id, &["base.txt".to_string()])
            .unwrap();
        assert!(
            !broker
                .store_ref()
                .unreleased_unexpired_leases_for_sessions_at(
                    &[session.id],
                    crate::clock::epoch_ms()
                )
                .unwrap()
                .is_empty()
        );

        let report = run(&mut broker);

        assert_eq!(report.retired_clean, 1, "{report:#?}");
        assert!(retired_away(&worktree));
        assert!(
            broker
                .store_ref()
                .unreleased_unexpired_leases_for_sessions_at(
                    &[session.id],
                    crate::clock::epoch_ms()
                )
                .unwrap()
                .is_empty()
        );
    }

    /// An orphaned checkout (its Git registration gone) with no recorded
    /// interrupted finish-cleanup proof is never removed: it is kept as
    /// `orphan_cleanup_refused`, remembered, and not judged again next run.
    #[test]
    #[ignore = "exercises the archive or plan path that retirement no longer takes; phase 5 deletes or rewrites it"]
    fn an_unproven_orphan_is_kept_remembered_and_not_judged_every_run() {
        let (_owner, _storage, mut broker) = fixture();
        let (session, worktree) = closed(&mut broker, "orphaned checkout", |worktree| {
            std::fs::write(worktree.join("base.txt"), "uncommitted change\n").unwrap();
            std::fs::write(worktree.join("untracked.txt"), b"untracked bytes \x00\x01").unwrap();
        });
        remove_admin_directory(&worktree);
        let intact = |worktree: &Path| {
            assert_eq!(
                std::fs::read(worktree.join("base.txt")).unwrap(),
                b"uncommitted change\n",
                "nothing was removed or changed"
            );
            assert_eq!(
                std::fs::read(worktree.join("untracked.txt")).unwrap(),
                b"untracked bytes \x00\x01"
            );
        };

        let first = run(&mut broker);

        assert_eq!(
            first.kept.get("orphan_cleanup_refused"),
            Some(&1),
            "{first:#?}"
        );
        intact(&worktree);
        assert_eq!(
            broker
                .checkout_retirement_keeps()
                .get(&session.id)
                .map(|keep| keep.reason.clone()),
            Some("orphan_cleanup_refused".to_string())
        );
        let second = run(&mut broker);
        assert_eq!(
            second.kept.get("orphan_cleanup_refused"),
            None,
            "{second:#?}"
        );
        intact(&worktree);
    }

    /// The checkout's Git registration removed, as an interrupted removal
    /// leaves it.
    fn remove_admin_directory(worktree: &Path) {
        let pointer = std::fs::read_to_string(worktree.join(".git")).unwrap();
        let admin = PathBuf::from(pointer.trim().strip_prefix("gitdir:").unwrap().trim());
        std::fs::remove_dir_all(&admin).unwrap();
    }

    /// A landed session whose `finish` recorded its interrupted-cleanup
    /// proof and then stopped after Git dropped the registration.
    fn proven_orphan(broker: &mut crate::Broker, label: &str) -> (crate::Session, PathBuf) {
        std::fs::write(
            broker.main_root().join(".aethyme/config.toml"),
            "[cleanup]\nstrict = false\n",
        )
        .unwrap();
        let session = broker.start_worktree(label, None).unwrap();
        let worktree = PathBuf::from(&session.worktree_path);
        std::fs::write(worktree.join("session-change.txt"), "landed\n").unwrap();
        git(&worktree, &["add", "session-change.txt"]);
        git(&worktree, &["commit", "-qm", "landed change"]);
        aethyme_testkit::land_as_pull_request(
            broker.main_root(),
            &session.branch,
            aethyme_testkit::MergeStyle::MergeCommit,
        );
        let branch_ref = format!("refs/heads/{}", session.branch);
        let mut proof = crate::git::GitRepo::discover(&worktree)
            .unwrap()
            .finish_cleanup_recovery_proof(&branch_ref)
            .expect("a landed linked checkout yields a recovery proof");
        proof.schema_version = 3;
        let policy = crate::AutoCleanupPolicy::load(broker.main_root()).unwrap();
        proof.disposable_ignored_root_prefixes =
            crate::auto_cleanup::disposable_ignored_directory_prefixes(&worktree, &policy).unwrap();
        let payload = crate::events::session_finish_cleanup_started_payload_with_proof(
            true,
            true,
            Some(&proof),
        );
        broker
            .store()
            .begin_finish_cleanup(session.id, &payload)
            .unwrap();
        remove_admin_directory(&worktree);
        (session, worktree)
    }

    /// An orphan whose checkout changed after its proof (a tracked file
    /// modified, a new file added) is kept, every byte intact: the lane only
    /// resumes through the content-verified removal.
    #[test]
    #[ignore = "exercises the archive or plan path that retirement no longer takes; phase 5 deletes or rewrites it"]
    fn a_proven_orphan_changed_after_its_proof_is_kept_intact() {
        let (_owner, _storage, mut broker) = fixture();
        let (session, worktree) = proven_orphan(&mut broker, "changed proven orphan");
        std::fs::write(worktree.join("base.txt"), "changed after the proof\n").unwrap();
        std::fs::write(worktree.join("late.txt"), "new after the proof\n").unwrap();
        let recorder = crate::phase_telemetry::Recorder::default();

        let report = {
            let _installed = crate::phase_telemetry::install(recorder.clone());
            run(&mut broker)
        };

        assert_eq!(
            report.kept.get("orphan_cleanup_refused"),
            Some(&1),
            "{report:#?}"
        );
        assert_eq!(
            std::fs::read(worktree.join("base.txt")).unwrap(),
            b"changed after the proof\n"
        );
        assert_eq!(
            std::fs::read(worktree.join("late.txt")).unwrap(),
            b"new after the proof\n"
        );
        assert_eq!(
            broker
                .store_ref()
                .session(session.id)
                .unwrap()
                .cleanup_state,
            crate::SessionCleanupState::Closed
        );
        assert_eq!(
            recorder
                .totals()
                .1
                .get("checkout_retirement_orphan_recursive_removal_refused")
                .copied(),
            None,
            "the recursive removal was never reached"
        );
    }

    /// Inside the lane's scope the recursive orphan removal is refused, so
    /// the lane can only reach the content-verified one.
    #[test]
    fn the_lane_scope_refuses_the_recursive_orphan_removal() {
        assert!(super::super::cleanup::orphan_tree_removal_allowed());
        {
            let _scope = super::super::cleanup::OrphanResumeOnlyScope::enter();
            assert!(!super::super::cleanup::orphan_tree_removal_allowed());
        }
        assert!(super::super::cleanup::orphan_tree_removal_allowed());
    }

    /// A folder with no usable Git registration still gets a keep key (its
    /// own modification time), so its keep can be remembered.
    #[test]
    fn an_unregistered_folder_has_a_keep_key() {
        let folder = tempfile::tempdir().unwrap();
        let key = super::checkout_keep_key(folder.path()).expect("a key");
        assert!(key.starts_with("unregistered:"), "{key}");
    }

    /// One judgement at a time per volume: a turn held elsewhere is waited
    /// for until the deadline, then given up.
    #[test]
    fn a_volume_turn_held_elsewhere_is_waited_for_then_given_up() {
        let host = tempfile::tempdir().unwrap();
        let path = host.path().join("checkout-retirement-volume-1.lock");
        let held = super::lane::take_volume_turn(&path, Instant::now() + Duration::from_secs(1))
            .unwrap()
            .expect("free turn");
        let started = Instant::now();
        assert!(
            super::lane::take_volume_turn(&path, Instant::now() + Duration::from_millis(600))
                .unwrap()
                .is_none()
        );
        assert!(started.elapsed() >= Duration::from_millis(300));
        drop(held);
        assert!(
            super::lane::take_volume_turn(&path, Instant::now() + Duration::from_secs(1))
                .unwrap()
                .is_some()
        );
    }

    /// `finish` moves the checkout it proved clean into the trash in one
    /// rename (no `git worktree remove`), and the deleter removes it later.
    #[test]
    fn finish_moves_a_proven_checkout_into_the_trash() {
        let (_owner, _storage, mut broker) = fixture();
        let session = broker.start_worktree("finish into trash", None).unwrap();
        let worktree = PathBuf::from(&session.worktree_path);
        let recorder = crate::phase_telemetry::Recorder::default();

        let report = {
            let _installed = crate::phase_telemetry::install(recorder.clone());
            broker.finish(session.id).unwrap()
        };

        assert!(report.cleanup.completed, "{report:#?}");
        assert!(!worktree.exists(), "the checkout left the pool");
        let counts = recorder.totals().1;
        assert_eq!(
            counts.get("finish_retire_trashed").copied(),
            Some(1),
            "{counts:#?}"
        );
        assert_eq!(
            counts.get("finish_retire_git_fallback"),
            None,
            "{counts:#?}"
        );
        assert_eq!(broker.finish_keep(session.id), None);
    }

    /// A checkout `finish` keeps records why on the session, with its
    /// counter.
    #[test]
    fn finish_records_why_it_kept_a_checkout() {
        let (_owner, _storage, mut broker) = fixture();
        let session = broker.start_worktree("finish keeps", None).unwrap();
        let recorder = crate::phase_telemetry::Recorder::default();

        let report = {
            let _installed = crate::phase_telemetry::install(recorder.clone());
            broker
                .finish_with_options(
                    session.id,
                    crate::FinishOptions {
                        keep_worktree: true,
                    },
                )
                .unwrap()
        };

        assert!(report.closed, "{report:#?}");
        assert!(PathBuf::from(&session.worktree_path).exists());
        assert_eq!(
            broker.finish_keep(session.id).map(|keep| keep.reason),
            Some("keep_worktree".to_string())
        );
        assert_eq!(
            recorder
                .totals()
                .1
                .get("finish_retire_kept_keep_worktree")
                .copied(),
            Some(1)
        );
    }

    /// Open paths may use the window less the closed lap's floor (never less
    /// than a third): 0.8.141 lost 80 s and 63 s resolutions to a fixed 60 s.
    #[test]
    fn open_paths_may_use_the_window_less_the_closed_lap_floor() {
        let window = Duration::from_secs(180);
        assert_eq!(
            super::open_paths_allowance(window, Duration::from_secs(45)),
            Duration::from_secs(135)
        );
        assert_eq!(
            super::open_paths_allowance(window, Duration::from_secs(150)),
            Duration::from_secs(60),
            "never less than a third"
        );
        assert_eq!(
            super::open_paths_allowance(Duration::from_secs(12), Duration::from_secs(45)),
            Duration::from_secs(4)
        );
    }

    /// The bound runs when never recorded, over the bound, 30 minutes on,
    /// or after the clock went back; otherwise it waits.
    #[test]
    fn the_archive_bound_is_due_every_thirty_minutes_unless_over() {
        let now = 10 * super::RETIRE_ARCHIVE_BOUND_INTERVAL_MS;
        let within = |observed_at_ms| super::super::archive_bound::LastArchiveBound {
            observed_at_ms,
            over_bound: false,
            partial: false,
            total_known: true,
            only_pool_absent: false,
            eviction_unfinished: false,
        };
        assert!(super::archive_bound_due(None, false, now));
        assert!(!super::archive_bound_due(
            Some(within(now - 60_000)),
            false,
            now
        ));
        assert!(super::archive_bound_due(
            Some(super::super::archive_bound::LastArchiveBound {
                over_bound: true,
                ..within(now - 60_000)
            }),
            false,
            now
        ));
        assert!(super::archive_bound_due(
            Some(within(now - super::RETIRE_ARCHIVE_BOUND_INTERVAL_MS)),
            false,
            now
        ));
        assert!(super::archive_bound_due(
            Some(within(now + 60_000)),
            false,
            now
        ));
    }

    /// A last pass that did not measure every archive may undercount: the
    /// next run measures again rather than trusting it for 30 minutes.
    #[test]
    fn a_partial_archive_bound_record_is_due_again() {
        let now = 10 * super::RETIRE_ARCHIVE_BOUND_INTERVAL_MS;
        let partial = super::super::archive_bound::LastArchiveBound {
            observed_at_ms: now - 60_000,
            over_bound: false,
            partial: true,
            total_known: false,
            only_pool_absent: false,
            eviction_unfinished: false,
        };
        assert!(super::archive_bound_due(Some(partial), false, now));
        assert!(!super::archive_bound_due(
            Some(super::super::archive_bound::LastArchiveBound {
                partial: false,
                total_known: true,
                ..partial
            }),
            false,
            now
        ));
    }

    /// A partial pass whose total is known from earlier sizes waits the
    /// normal interval, unless over the bound, archived since, or the clock
    /// went back.
    #[test]
    fn a_partial_archive_bound_record_with_a_known_total_waits() {
        let now = 10 * super::RETIRE_ARCHIVE_BOUND_INTERVAL_MS;
        let known = super::super::archive_bound::LastArchiveBound {
            observed_at_ms: now - 60_000,
            over_bound: false,
            partial: true,
            total_known: true,
            only_pool_absent: false,
            eviction_unfinished: false,
        };
        assert!(!super::archive_bound_due(Some(known), false, now));
        assert!(super::archive_bound_due(Some(known), true, now));
        // Not known for an absent pool alone waits too; over the bound and
        // at the interval it does not.
        let absent = super::super::archive_bound::LastArchiveBound {
            total_known: false,
            only_pool_absent: true,
            ..known
        };
        assert!(!super::archive_bound_due(Some(absent), false, now));
        for due in [
            super::super::archive_bound::LastArchiveBound {
                over_bound: true,
                ..absent
            },
            super::super::archive_bound::LastArchiveBound {
                observed_at_ms: now - super::RETIRE_ARCHIVE_BOUND_INTERVAL_MS,
                ..absent
            },
            super::super::archive_bound::LastArchiveBound {
                only_pool_absent: false,
                ..absent
            },
        ] {
            assert!(super::archive_bound_due(Some(due), false, now), "{due:?}");
        }
        for due in [
            super::super::archive_bound::LastArchiveBound {
                over_bound: true,
                ..known
            },
            super::super::archive_bound::LastArchiveBound {
                eviction_unfinished: true,
                ..known
            },
            super::super::archive_bound::LastArchiveBound {
                observed_at_ms: now - super::RETIRE_ARCHIVE_BOUND_INTERVAL_MS,
                ..known
            },
            super::super::archive_bound::LastArchiveBound {
                observed_at_ms: now + 60_000,
                ..known
            },
        ] {
            assert!(super::archive_bound_due(Some(due), false, now), "{due:?}");
        }
    }

    /// A run whose laps wrote a recovery archive runs the bound, however
    /// recent and complete the last record is.
    #[test]
    fn a_run_that_archived_runs_the_archive_bound() {
        let now = 10 * super::RETIRE_ARCHIVE_BOUND_INTERVAL_MS;
        let recent = super::super::archive_bound::LastArchiveBound {
            observed_at_ms: now - 60_000,
            over_bound: false,
            partial: false,
            total_known: true,
            only_pool_absent: false,
            eviction_unfinished: false,
        };
        assert!(super::archive_bound_due(Some(recent), true, now));
        assert!(!super::archive_bound_due(Some(recent), false, now));
    }

    /// A run whose open paths cannot be resolved in time says the closed
    /// lap was not reached, instead of leaving `closed_stop` empty.
    #[test]
    fn unresolved_open_paths_report_the_closed_lap_not_reached() {
        let (_owner, _storage, mut broker) = fixture();
        let _open = broker.start_worktree("open unresolved", None).unwrap();
        let (_session, worktree) = closed(&mut broker, "not reached", |_| {});

        let report = broker.run_checkout_retirement(Instant::now()).unwrap();

        assert_eq!(report.closed_stop, "not_reached_open_paths", "{report:#?}");
        assert_eq!(report.closed_examined, 0, "{report:#?}");
        assert_eq!(report.open_path_resolutions, 0, "{report:#?}");
        assert!(worktree.exists(), "nothing judged without the open paths");
    }

    /// With 50 or more closed checkouts waiting, the closed lap runs before
    /// the strip passes; below that the strip passes go first.
    #[test]
    fn a_large_closed_backlog_runs_the_closed_lap_first() {
        assert!(!super::closed_lap_first(49));
        assert!(super::closed_lap_first(50));
        let (_owner, _storage, mut broker) = fixture();
        let mut progress = CheckoutRetirementProgress::default();
        progress.strip.backlog.closed_folders = 60;
        broker
            .store_ref()
            .meta_set(
                CHECKOUT_RETIREMENT_PROGRESS_KEY,
                &serde_json::to_string(&progress).unwrap(),
            )
            .unwrap();
        let (session, worktree) = closed(&mut broker, "closed first", |_| {});
        let recorder = crate::phase_telemetry::Recorder::default();

        let report = {
            let _installed = crate::phase_telemetry::install(recorder.clone());
            run(&mut broker)
        };

        assert!(report.closed_lap_first, "{report:#?}");
        assert_eq!(report.closed_examined, 1, "{report:#?}");
        assert_eq!(report.retired_clean, 1, "{report:#?}");
        assert!(retired_away(&worktree));
        assert!(is_cleaned(&broker, session.id));
        assert_eq!(
            recorder
                .totals()
                .1
                .get("checkout_retirement_closed_lap_first")
                .copied(),
            Some(1)
        );
    }

    /// The strip pass goes on from where the last one stopped: a checkout
    /// kept every pass (a process uses it) does not take the cap from the
    /// ones after it.
    #[test]
    fn the_strip_pass_resumes_from_its_cursor() {
        let (_owner, _storage, mut broker) = fixture();
        let (_used, used_worktree) = closed_with_dependencies(&mut broker, "cursor used");
        let (_next, next_worktree) = closed_with_dependencies(&mut broker, "cursor next");
        crate::session_holder::set_process_use_snapshot_for_tests(Some(
            crate::reclaim::OpenFileSnapshot::Complete(vec![crate::reclaim::OpenFileUse {
                pid: std::process::id(),
                command: "node".into(),
                descriptor: "cwd".into(),
                file_type: Some("DIR".into()),
                path: std::fs::canonicalize(&used_worktree).unwrap(),
            }]),
        ));
        let far = Instant::now() + Duration::from_secs(600);
        let pass = |broker: &crate::Broker| {
            let mut run = broker
                .begin_checkout_retirement_run(far)
                .unwrap()
                .expect("open paths resolve");
            broker.strip_closed_checkouts(&mut run, far, 1)
        };

        let first = pass(&broker);
        let second = pass(&broker);

        assert_eq!(
            first.refused.get("process_using_checkout"),
            Some(&1),
            "{first:#?}"
        );
        assert_eq!(second.checkouts_stripped, 1, "{second:#?}");
        assert!(!next_worktree.join("node_modules").exists());
        assert!(used_worktree.join("node_modules").exists());
    }

    /// At `finish`, the session's recorded holder is the agent finishing
    /// it: that agent does not keep the checkout it is leaving (0.8.122
    /// refused 3 of 3 as `holder_alive`). Any other live holder still does.
    #[test]
    fn the_finishing_agent_is_not_a_holder_that_keeps_its_checkout() {
        let Some(table) = crate::session_holder::ProcessTable::snapshot() else {
            return;
        };
        let Some(me) = table.process(i64::from(std::process::id())) else {
            return;
        };
        let (_owner, _storage, mut broker) = fixture();
        let (session, worktree) = closed_with_dependencies(&mut broker, "finishing holder");
        broker
            .store()
            .append_event(
                crate::events::SESSION_HOLDER_BOUND,
                Some(session.id),
                Some(&crate::events::session_holder_bound_payload(
                    &me, "fixture", None,
                )),
            )
            .unwrap();

        let other = crate::session_holder::AgentProcess {
            pid: me.pid,
            started: format!("{} (another start)", me.started),
            command: me.command.clone(),
        };
        let kept = broker.strip_checkout_at_finish_as(session.id, Some(&other));
        assert!(
            kept.as_ref()
                .is_err_and(|error| error.contains("holder_alive")),
            "{kept:?}"
        );
        assert!(worktree.join("node_modules").exists());

        let stripped = broker.strip_checkout_at_finish_as(session.id, Some(&me));

        assert_eq!(stripped, Ok(2));
        assert!(!worktree.join("node_modules").exists());
    }

    /// A folder is remembered as absent only on ENOENT with its pool
    /// listable: in a pool that cannot be listed (an unmounted or
    /// unreachable volume reads the same) an absent folder is not
    /// remembered, and an unreadable one is `checkout_unreadable`. A
    /// remembered folder seen again in its pool's listing is judged again
    /// and the memory dropped.
    #[test]
    fn only_a_proven_absent_folder_is_remembered_and_seeing_it_again_drops_it() {
        use std::os::unix::fs::PermissionsExt;
        let (owner, _storage, mut broker) = fixture();
        let (gone, gone_worktree) = closed(&mut broker, "absent folder", |_| {});
        let (hidden, _) = closed(&mut broker, "pool not listable", |_| {});
        let (unreadable, _) = closed(&mut broker, "pool not searchable", |_| {});
        // Search but no read permission: the folder's absence is ENOENT, but
        // the pool cannot be listed.
        let search_only = owner.path().join("search-only-pool");
        std::fs::create_dir_all(&search_only).unwrap();
        // Neither: nothing in it can be read.
        let locked = owner.path().join("locked-pool");
        std::fs::create_dir_all(&locked).unwrap();
        for (session, path) in [
            (&hidden, search_only.join("checkout")),
            (&unreadable, locked.join("checkout")),
        ] {
            broker
                .store()
                .connection()
                .execute(
                    "UPDATE sessions SET worktree_path = ?1 WHERE id = ?2",
                    rusqlite::params![path.to_string_lossy(), session.id],
                )
                .unwrap();
        }
        std::fs::set_permissions(&search_only, std::fs::Permissions::from_mode(0o100)).unwrap();
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o000)).unwrap();

        let first = strip_pass(&broker);
        std::fs::set_permissions(&search_only, std::fs::Permissions::from_mode(0o755)).unwrap();
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o755)).unwrap();

        assert_eq!(
            first.refused.get("checkout_missing"),
            Some(&1),
            "{first:#?}"
        );
        assert_eq!(
            first.refused.get("checkout_unreadable"),
            Some(&1),
            "{first:#?}"
        );
        let absent: std::collections::BTreeMap<i64, i64> =
            broker.meta_json(super::super::strip::CHECKOUT_STRIP_ABSENT_KEY);
        assert!(absent.is_empty(), "{absent:?}");

        // Remembered as absent, then the folder shows up again.
        let closed_at = broker
            .store_ref()
            .session(gone.id)
            .unwrap()
            .closed_at
            .unwrap_or(0);
        broker
            .update_meta_json(
                super::super::strip::CHECKOUT_STRIP_ABSENT_KEY,
                |stored: &mut std::collections::BTreeMap<i64, i64>| {
                    stored.insert(gone.id, closed_at);
                },
            )
            .unwrap();
        broker
            .update_meta_json(
                super::super::strip::CHECKOUT_STRIP_DONE_KEY,
                |stored: &mut std::collections::BTreeMap<i64, i64>| {
                    stored.remove(&gone.id);
                },
            )
            .unwrap();
        assert!(gone_worktree.is_dir());

        let again = strip_pass(&broker);

        assert!(again.checkouts_examined >= 1, "{again:#?}");
        let absent: std::collections::BTreeMap<i64, i64> =
            broker.meta_json(super::super::strip::CHECKOUT_STRIP_ABSENT_KEY);
        assert!(!absent.contains_key(&gone.id), "{absent:?}");
    }

    /// A live holder (same pid and start time) keeps a closed checkout only
    /// while it has not moved on: once the same process is bound to a newer
    /// session after this one closed, the strip pass strips it. A process in
    /// the checkout still keeps it.
    #[test]
    fn a_holder_that_moved_on_to_a_newer_session_does_not_keep_a_closed_checkout() {
        let Some(table) = crate::session_holder::ProcessTable::snapshot() else {
            return;
        };
        let Some(me) = table.process(i64::from(std::process::id())) else {
            return;
        };
        let (_owner, _storage, mut broker) = fixture();
        let (older, older_worktree) = closed_with_dependencies(&mut broker, "older task");
        let bind = |broker: &mut crate::Broker, session_id: i64| {
            broker
                .store()
                .append_event(
                    crate::events::SESSION_HOLDER_BOUND,
                    Some(session_id),
                    Some(&crate::events::session_holder_bound_payload(
                        &me, "fixture", None,
                    )),
                )
                .unwrap();
        };
        bind(&mut broker, older.id);

        let kept = strip_pass(&broker);
        assert_eq!(kept.refused.get("holder_alive"), Some(&1), "{kept:#?}");
        assert!(older_worktree.join("node_modules").exists());

        std::thread::sleep(Duration::from_millis(20));
        let newer = broker.start_worktree("newer task", None).unwrap();
        bind(&mut broker, newer.id);
        crate::session_holder::set_process_use_snapshot_for_tests(Some(
            crate::reclaim::OpenFileSnapshot::Complete(vec![crate::reclaim::OpenFileUse {
                pid: std::process::id(),
                command: "node".into(),
                descriptor: "cwd".into(),
                file_type: Some("DIR".into()),
                path: std::fs::canonicalize(&older_worktree).unwrap(),
            }]),
        ));
        let in_use = strip_pass(&broker);
        assert_eq!(
            in_use.refused.get("process_using_checkout"),
            Some(&1),
            "{in_use:#?}"
        );
        crate::session_holder::set_process_use_snapshot_for_tests(Some(
            crate::reclaim::OpenFileSnapshot::Complete(Vec::new()),
        ));

        let stripped = strip_pass(&broker);

        assert_eq!(stripped.checkouts_stripped, 1, "{stripped:#?}");
        assert!(!older_worktree.join("node_modules").exists());
    }

    /// The retirement run sweeps stale reclaim-plan review snapshots from
    /// the pool root, as the plan writer does, and keeps fresh ones.
    #[test]
    fn the_retirement_run_prunes_stale_reclaim_plan_snapshots() {
        let (_owner, _storage, mut broker) = fixture();
        // A first session creates and binds the worktree root.
        let (_session, _worktree) = closed(&mut broker, "binds the root", |_| {});
        let root = broker
            .require_bound_repository_worktree_root("test")
            .unwrap();
        std::fs::create_dir_all(&root).unwrap();
        let snapshot = |fill: char, age_days: u64| {
            let path = root.join(format!(
                ".aethyme-reclaim-plan-{}.json",
                fill.to_string().repeat(64)
            ));
            std::fs::write(&path, "{}").unwrap();
            std::fs::File::options()
                .write(true)
                .open(&path)
                .unwrap()
                .set_modified(std::time::SystemTime::now() - Duration::from_secs(age_days * 86_400))
                .unwrap();
            path
        };
        let old = snapshot('a', 8);
        let fresh = snapshot('b', 0);

        run(&mut broker);

        assert!(!old.exists());
        assert!(fresh.exists());
    }

    /// End to end: a checkout holding an unpushed commit, a staged change,
    /// an unstaged change, an untracked file and an ignored local file is
    /// archived and removed, and reusing it brings back the same tree from
    /// the archive; the archive stays.
    #[test]
    fn a_retired_archived_checkout_is_restored_for_reuse() {
        let (_owner, _storage, mut broker) = fixture();
        let (session, worktree) = closed(&mut broker, "restore me", |worktree| {
            std::fs::write(worktree.join("work.txt"), "committed, not pushed\n").unwrap();
            git(worktree, &["add", "work.txt"]);
            git(
                worktree,
                &[
                    "-c",
                    "user.name=t",
                    "-c",
                    "user.email=t@example.invalid",
                    "commit",
                    "-qm",
                    "unpushed work",
                ],
            );
            std::fs::write(worktree.join("work.txt"), "staged change\n").unwrap();
            git(worktree, &["add", "work.txt"]);
            std::fs::write(worktree.join("base.txt"), "unstaged change\n").unwrap();
            std::fs::write(worktree.join("notes.txt"), "untracked notes\n").unwrap();
            std::fs::write(worktree.join("secrets.local"), "local only\n").unwrap();
        });
        let head = git(&worktree, &["rev-parse", "HEAD"]).trim().to_string();

        let report = archive_run(&mut broker);

        assert_eq!(report.retired_archived, 1, "{report:#?}");
        // The path does not vanish: a tombstone says what happened and how
        // to bring it back, and every lane recognises it.
        assert!(super::super::tombstone::is_checkout_tombstone(&worktree));
        let note = std::fs::read_to_string(worktree.join(super::super::tombstone::TOMBSTONE_FILE))
            .unwrap();
        assert!(note.contains("--reuse"), "{note}");
        assert!(note.contains("archive: "), "{note}");
        // Asked afresh (the earlier pass remembered the session as handled),
        // the strip pass keeps the tombstone as such.
        broker
            .update_meta_json(
                super::super::strip::CHECKOUT_STRIP_DONE_KEY,
                |stored: &mut std::collections::BTreeMap<i64, i64>| {
                    stored.remove(&session.id);
                },
            )
            .unwrap();
        let strip = strip_pass(&broker);
        assert_eq!(strip.refused.get("tombstone"), Some(&1), "{strip:#?}");
        let again = archive_run(&mut broker);
        assert_eq!(again.examined, 0, "{again:#?}");
        assert!(again.kept.is_empty(), "{again:#?}");
        assert!(super::super::tombstone::is_checkout_tombstone(&worktree));
        // A command naming the archived session answers with the restore
        // action and its command.
        let refusal =
            crate::session_auto_close::closed_session_refusal(broker.store_ref(), session.id);
        assert!(refusal.contains("restore_required"), "{refusal}");
        // ... and as data for `--json` callers.
        let action = crate::session_auto_close::take_refusal_action()
            .expect("the refusal leaves its structured action");
        assert_eq!(action["code"], "restore_required");
        assert_eq!(action["session_id"], session.id);
        assert_eq!(
            action["command"],
            crate::broker::restore_command(&worktree).as_str()
        );
        assert!(refusal.contains("--reuse"), "{refusal}");
        // A new session with the same task never gets the tombstone's path.
        let fresh = broker.start_worktree("restore me", None).unwrap();
        assert_ne!(PathBuf::from(&fresh.worktree_path), worktree);
        // The session record says it has something to restore.
        assert_eq!(broker.session_archive_recorded(session.id), Some(true));
        // Its local branch was deleted meanwhile: the restore recreates it
        // from the tip the archive recorded.
        if git_status(
            broker.main_root(),
            &["rev-parse", "--verify", "--quiet", &session.branch],
        ) {
            git(broker.main_root(), &["branch", "-D", &session.branch]);
        }
        assert!(broker.recreate_retired_checkout(&worktree).unwrap());

        assert_eq!(git(&worktree, &["rev-parse", "HEAD"]).trim(), head);
        assert_eq!(
            git(&worktree, &["symbolic-ref", "--short", "HEAD"]).trim(),
            session.branch
        );
        assert_eq!(
            git(&worktree, &["show", ":work.txt"]),
            "staged change\n",
            "the staged change is staged again"
        );
        assert_eq!(
            std::fs::read_to_string(worktree.join("base.txt")).unwrap(),
            "unstaged change\n"
        );
        assert_eq!(
            git(&worktree, &["diff", "--cached", "--name-only"]).trim(),
            "work.txt"
        );
        assert_eq!(git(&worktree, &["diff", "--name-only"]).trim(), "base.txt");
        assert_eq!(
            std::fs::read_to_string(worktree.join("notes.txt")).unwrap(),
            "untracked notes\n"
        );
        assert_eq!(
            std::fs::read_to_string(worktree.join("secrets.local")).unwrap(),
            "local only\n"
        );
        assert!(
            !archives(&broker, session.id).is_empty(),
            "the archive stays"
        );
    }

    /// A checkout holding an unpushed commit and an untracked file, retired
    /// through an archive; returns the session, its path and archived HEAD.
    fn retired_with_archive(
        broker: &mut crate::Broker,
        label: &str,
    ) -> (crate::Session, PathBuf, String) {
        let (session, worktree) = closed(broker, label, |worktree| {
            std::fs::write(worktree.join("work.txt"), "committed, not pushed\n").unwrap();
            git(worktree, &["add", "work.txt"]);
            git(
                worktree,
                &[
                    "-c",
                    "user.name=t",
                    "-c",
                    "user.email=t@example.invalid",
                    "commit",
                    "-qm",
                    "unpushed work",
                ],
            );
            std::fs::write(worktree.join("notes.txt"), "untracked notes\n").unwrap();
        });
        let head = git(&worktree, &["rev-parse", "HEAD"]).trim().to_string();
        let report = archive_run(broker);
        assert_eq!(report.retired_archived, 1, "{report:#?}");
        (session, worktree, head)
    }

    fn note_at(worktree: &Path) -> String {
        super::super::tombstone::read_checkout_tombstone(worktree)
            .unwrap()
            .expect("the tombstone is there")
    }

    /// Reuse of the retired checkout refuses, counted, with its tombstone
    /// exactly as it was.
    fn assert_refused_as_unknown(broker: &crate::Broker, worktree: &Path) -> String {
        let note = note_at(worktree);
        let recorder = crate::phase_telemetry::Recorder::default();
        let error = {
            let _installed = crate::phase_telemetry::install(recorder.clone());
            broker
                .recreate_retired_checkout(worktree)
                .expect_err("an archive that cannot be looked at refuses")
                .to_string()
        };
        assert!(error.contains("cannot tell"), "{error}");
        assert!(error.contains("--reuse"), "{error}");
        assert_eq!(note_at(worktree), note);
        let (_, counts) = recorder.totals();
        assert_eq!(
            counts.get("checkout_restore_refused_archive_unknown"),
            Some(&1),
            "{counts:?}"
        );
        assert_eq!(
            counts.get("checkout_restore_archive_lookup"),
            Some(&1),
            "{counts:?}"
        );
        error
    }

    /// Retiring through an archive deletes the branch: put it back where it
    /// was, for what a branch without the uncommitted work must not replace.
    fn recreate_branch(broker: &crate::Broker, session: &crate::Session, head: &str) {
        git(broker.main_root(), &["branch", &session.branch, head]);
    }

    /// Forget which archive was recorded with the sessions.
    fn forget_recorded_archives(broker: &crate::Broker) {
        broker
            .store_ref()
            .meta_set(ARCHIVED_SESSIONS_KEY, "{}")
            .unwrap();
    }

    /// A tombstone that names no archive, as an older broker could leave when
    /// it did not find the one it had just written.
    fn write_branch_tombstone(worktree: &Path, session_id: i64) -> String {
        let note = format!(
            "{}\n\nAll of its work is saved: it was all committed.\n\nsession: {session_id}\n",
            super::super::tombstone::TOMBSTONE_HEADER
        );
        super::super::tombstone::write_tombstone_note(worktree, &note).unwrap();
        note
    }

    /// The archive directory is out of reach: whether the tombstone, the
    /// record or neither names the archive, nothing is recreated from the
    /// branch and the tombstone stays. Mutations caught: removing the
    /// tombstone before the lookup, reading a missing directory as no
    /// archive, ignoring the name in the tombstone, ignoring the record,
    /// offering the branch when it is gone, offering it without `--detach`.
    #[test]
    fn an_archive_out_of_reach_refuses_the_restore_and_keeps_the_tombstone() {
        let (_owner, _storage, mut broker) = fixture();
        let (session, worktree, head) = retired_with_archive(&mut broker, "out of reach");
        let recorded = broker
            .store_ref()
            .meta_get(ARCHIVED_SESSIONS_KEY)
            .unwrap()
            .unwrap();
        let note = note_at(&worktree);
        let archives = broker
            .pool_recovery_archive_root(false)
            .unwrap()
            .parent()
            .unwrap()
            .to_path_buf();
        let away = archives.with_file_name(".archives-away");
        std::fs::rename(&archives, &away).unwrap();
        // Named by the tombstone only.
        forget_recorded_archives(&broker);
        // The branch is gone: no command that needs it is offered.
        let error = assert_refused_as_unknown(&broker, &worktree);
        assert!(error.contains("proven gone"), "{error}");
        assert!(error.contains("available and readable"), "{error}");
        assert!(error.contains("may be in that archive too"), "{error}");
        assert!(!error.contains("git worktree add"), "{error}");
        // The branch is there, and must not stand in for the archive. The
        // offered command leaves it free for the later restore.
        recreate_branch(&broker, &session, &head);
        let error = assert_refused_as_unknown(&broker, &worktree);
        assert!(
            error.contains(&format!(
                "git worktree add --detach <new path> {}",
                session.branch
            )),
            "{error}"
        );
        let root = broker.main_root().to_path_buf();
        let meanwhile = root.with_file_name("meanwhile");
        git(
            &root,
            &[
                "worktree",
                "add",
                "--detach",
                &meanwhile.to_string_lossy(),
                &session.branch,
            ],
        );
        // Named by the record only.
        broker
            .store_ref()
            .meta_set(ARCHIVED_SESSIONS_KEY, &recorded)
            .unwrap();
        assert!(super::super::tombstone::remove_checkout_tombstone(
            &worktree
        ));
        write_branch_tombstone(&worktree, session.id);
        assert_refused_as_unknown(&broker, &worktree);
        // Reachable again: restored, uncommitted content included.
        std::fs::rename(&away, &archives).unwrap();
        assert!(note.contains("archive: "), "{note}");
        assert!(broker.recreate_retired_checkout(&worktree).unwrap());
        assert!(worktree.join("notes.txt").is_file());
    }

    /// Named nowhere, with an archive directory whose marker cannot be read:
    /// unknown, then found by the listing. Mutation caught: skipping a root
    /// that cannot be resolved.
    #[test]
    fn an_unresolved_archive_directory_refuses_a_branch_tombstone() {
        let (_owner, _storage, mut broker) = fixture();
        let (session, worktree, _) = retired_with_archive(&mut broker, "unresolved root");
        forget_recorded_archives(&broker);
        assert!(super::super::tombstone::remove_checkout_tombstone(
            &worktree
        ));
        write_branch_tombstone(&worktree, session.id);
        let marker = broker
            .pool_recovery_archive_root(false)
            .unwrap()
            .with_file_name(".aethyme-recovery-archives-root.json");
        let readable = std::fs::read(&marker).unwrap();
        std::fs::write(&marker, "not json").unwrap();
        let error = assert_refused_as_unknown(&broker, &worktree);
        assert!(error.contains("available and readable"), "{error}");
        // An incomplete binding has its own way out.
        use crate::store::repository_binding::RepositoryWorktreeBindingState as State;
        for (state, recoverable) in [
            (Some(State::RecoveryRequired), true),
            (Some(State::FreshReserved), true),
            (Some(State::Bound), false),
            (None, false),
        ] {
            let next = archive_lookup::UnknownArchive::unresolved_roots(state).next;
            assert_eq!(
                next.contains("aethyme broker advanced worktree-root recovery plan"),
                recoverable,
                "{next}"
            );
        }
        std::fs::write(&marker, readable).unwrap();
        // The record cannot be read: unknown too. What the refusal prints
        // only reads the database.
        broker
            .store_ref()
            .meta_set(ARCHIVED_SESSIONS_KEY, "not json")
            .unwrap();
        let error = assert_refused_as_unknown(&broker, &worktree);
        assert!(error.contains("sqlite3 -readonly"), "{error}");
        assert!(error.contains("README.md"), "{error}");
        for write in ["UPDATE", "DELETE", "INSERT", "REPLACE"] {
            assert!(!error.to_uppercase().contains(write), "{error}");
        }
        forget_recorded_archives(&broker);
        assert!(broker.recreate_retired_checkout(&worktree).unwrap());
        assert!(worktree.join("notes.txt").is_file());
    }

    /// An archive with content but no readable manifest is neither there nor
    /// gone, named or only listed. Mutation caught: reading a manifest that
    /// is not a file, or not there, as no archive.
    #[test]
    fn an_archive_without_a_readable_manifest_refuses_the_restore() {
        let (_owner, _storage, mut broker) = fixture();
        let (session, worktree, _) = retired_with_archive(&mut broker, "no manifest");
        let archive = broker.newest_recovery_archive(session.id).unwrap();
        let manifest = archive.join(crate::cleanup_resolve::MANIFEST_FILE);
        let aside = archive.join("manifest-aside");
        std::fs::rename(&manifest, &aside).unwrap();
        let error = assert_refused_as_unknown(&broker, &worktree);
        assert!(error.contains("copy out what you need"), "{error}");
        std::fs::create_dir(&manifest).unwrap();
        assert_refused_as_unknown(&broker, &worktree);
        forget_recorded_archives(&broker);
        assert!(super::super::tombstone::remove_checkout_tombstone(
            &worktree
        ));
        write_branch_tombstone(&worktree, session.id);
        assert_refused_as_unknown(&broker, &worktree);
        std::fs::remove_dir(&manifest).unwrap();
        std::fs::rename(&aside, &manifest).unwrap();
        assert!(broker.recreate_retired_checkout(&worktree).unwrap());
        assert!(worktree.join("notes.txt").is_file());
    }

    /// The tombstone names another session's archive: never restored here,
    /// and never read as none. Mutation caught: dropping the name check.
    #[test]
    fn a_tombstone_naming_another_sessions_archive_refuses_the_restore() {
        let (_owner, _storage, mut broker) = fixture();
        let (_session, worktree, _) = retired_with_archive(&mut broker, "mine");
        let (other, _, _) = retired_with_archive(&mut broker, "other");
        let archive = broker.newest_recovery_archive(other.id).unwrap();
        assert!(super::super::tombstone::remove_checkout_tombstone(
            &worktree
        ));
        super::super::tombstone::write_tombstone_note(
            &worktree,
            &format!(
                "{}\narchive: {}\n",
                super::super::tombstone::TOMBSTONE_HEADER,
                archive.display()
            ),
        )
        .unwrap();
        let error = assert_refused_as_unknown(&broker, &worktree);
        assert!(error.contains("Correct the `archive:` line"), "{error}");
        // The other way it names: the tombstone moved aside.
        std::fs::rename(&worktree, worktree.with_file_name("tombstone-aside")).unwrap();
        assert!(broker.recreate_retired_checkout(&worktree).unwrap());
        assert!(worktree.join("notes.txt").is_file());
    }

    /// An archive proven gone (removed from a directory that is still there)
    /// leaves the branch, as documented. A failed recreation puts the
    /// tombstone back as it was, and a missing branch never takes it.
    /// Mutations caught: refusing a proven-gone archive, not putting the
    /// tombstone back, asking for the branch after the tombstone is gone.
    #[test]
    fn a_proven_gone_archive_comes_back_from_the_branch_or_keeps_the_tombstone() {
        let (_owner, _storage, mut broker) = fixture();
        let (session, worktree, head) = retired_with_archive(&mut broker, "archive gone");
        std::fs::remove_dir_all(broker.newest_recovery_archive(session.id).unwrap()).unwrap();
        let note = note_at(&worktree);
        let root = broker.main_root().to_path_buf();
        recreate_branch(&broker, &session, &head);
        // Checked out elsewhere: Git refuses a second checkout of it.
        let elsewhere = root.with_file_name("elsewhere");
        let at = elsewhere.to_string_lossy().into_owned();
        git(&root, &["worktree", "add", &at, &session.branch]);
        let error = broker
            .recreate_retired_checkout(&worktree)
            .unwrap_err()
            .to_string();
        assert!(error.contains("cannot recreate"), "{error}");
        assert_eq!(note_at(&worktree), note);
        git(&root, &["worktree", "remove", "--force", &at]);
        // Missing.
        git(&root, &["branch", "-m", &session.branch, "aside"]);
        let error = broker
            .recreate_retired_checkout(&worktree)
            .unwrap_err()
            .to_string();
        assert!(error.contains("no longer exists"), "{error}");
        assert_eq!(note_at(&worktree), note);
        git(&root, &["branch", "-m", "aside", &session.branch]);
        assert!(broker.recreate_retired_checkout(&worktree).unwrap());
        assert_eq!(git(&worktree, &["rev-parse", "HEAD"]).trim(), head);
        assert!(!worktree.join("notes.txt").exists());
    }

    /// A branch-saved tombstone still restores, and a repository with no pool
    /// proves there is no archive. Mutation caught: an unbound pool, or an
    /// archive directory not made yet, read as unknown.
    #[test]
    fn a_branch_tombstone_and_a_repository_without_a_pool_are_not_refused() {
        let (_owner, _storage, mut broker) = fixture();
        assert_eq!(
            broker.lookup_recovery_archive(1, None),
            ArchiveLookup::NoneProven
        );
        let (session, worktree) = closed(&mut broker, "branch saved", |_| {});
        assert_eq!(run(&mut broker).retired_clean, 1);
        write_branch_tombstone(&worktree, session.id);
        assert!(broker.recreate_retired_checkout(&worktree).unwrap());
        assert!(worktree.join("base.txt").is_file());
    }

    /// Past the artifact max age a tombstone goes when the restore does not
    /// need it: it names no archive, or the one this repository's record
    /// names. One naming an archive the record does not stays. Mutations
    /// caught: removing a tombstone whose archive only it names, ignoring the
    /// age.
    #[test]
    fn a_tombstone_past_the_max_age_goes_unless_only_it_names_the_archive() {
        let (_owner, _storage, mut broker) = fixture();
        let (session, worktree, _) = retired_with_archive(&mut broker, "max age");
        assert!(broker.tombstone_older_than_without_need(session.id, &worktree, 0));
        assert!(!broker.tombstone_older_than_without_need(session.id, &worktree, 3_600_000));
        // A record that names another archive: the note is the only link.
        let note = note_at(&worktree);
        let named = super::super::tombstone::note_archive(&note).unwrap();
        let elsewhere = named.with_file_name("not-the-recorded-one");
        let rewritten = note.replace(
            &named.display().to_string(),
            &elsewhere.display().to_string(),
        );
        assert_ne!(rewritten, note);
        std::fs::write(
            worktree.join(super::super::tombstone::TOMBSTONE_FILE),
            rewritten,
        )
        .unwrap();
        assert!(!broker.tombstone_older_than_without_need(session.id, &worktree, 0));
    }

    /// A tombstone expires only when its archive is proven gone. Mutation
    /// caught: reading a directory that is gone with its volume as a removed
    /// archive.
    #[test]
    fn a_tombstone_stays_while_its_archive_cannot_be_looked_at() {
        let (_owner, _storage, mut broker) = fixture();
        let (session, worktree, _) = retired_with_archive(&mut broker, "not expired");
        let archive = broker.newest_recovery_archive(session.id).unwrap();
        assert!(!broker.tombstone_expired(&worktree));
        let root = archive.parent().unwrap().to_path_buf();
        let away = root.with_file_name("away");
        std::fs::rename(&root, &away).unwrap();
        assert!(!broker.tombstone_expired(&worktree));
        std::fs::rename(&away, &root).unwrap();
        std::fs::remove_dir_all(&archive).unwrap();
        assert!(broker.tombstone_expired(&worktree));
    }

    /// The tombstone names the archive the retirement wrote, not one a
    /// listing finds. An unreadable record is preserved, counted and started
    /// afresh. Mutations caught: looking the archive up again, dropping the
    /// unreadable text, never replacing the record.
    #[test]
    fn the_tombstone_names_the_archive_the_retirement_wrote() {
        let (_owner, _storage, mut broker) = fixture();
        broker
            .store_ref()
            .meta_set(ARCHIVED_SESSIONS_KEY, "not json")
            .unwrap();
        let (session, worktree) = closed(&mut broker, "exact archive", |worktree| {
            std::fs::write(worktree.join("notes.txt"), "untracked notes\n").unwrap();
        });
        let decoy = broker
            .recovery_archive_root()
            .unwrap()
            .join(format!("{}-decoy", session.id));
        std::fs::create_dir_all(&decoy).unwrap();
        let manifest = decoy.join(crate::cleanup_resolve::MANIFEST_FILE);
        std::fs::write(&manifest, "{}").unwrap();
        std::fs::File::options()
            .write(true)
            .open(&manifest)
            .unwrap()
            .set_modified(std::time::SystemTime::now() + Duration::from_secs(86_400))
            .unwrap();
        assert_eq!(archive_run(&mut broker).retired_archived, 1);
        let named = super::super::tombstone::note_archive(&note_at(&worktree)).unwrap();
        assert_ne!(named, decoy);
        assert!(
            named.join(crate::cleanup_resolve::MANIFEST_FILE).is_file(),
            "{}",
            named.display()
        );
        let record = broker
            .store_ref()
            .meta_get(ARCHIVED_SESSIONS_KEY)
            .unwrap()
            .unwrap();
        assert_eq!(
            serde_json::from_str::<std::collections::BTreeMap<i64, PathBuf>>(&record).unwrap(),
            std::collections::BTreeMap::from([(session.id, named)])
        );
        assert_eq!(preserved_texts(&broker), ["not json"]);
        // The tombstone alone is enough to restore from.
        assert!(broker.recreate_retired_checkout(&worktree).unwrap());
        assert!(worktree.join("notes.txt").is_file());
    }

    fn preserved_texts(broker: &crate::Broker) -> Vec<String> {
        let Some(text) = broker
            .store_ref()
            .meta_get(archive_lookup::UNREADABLE_RECORDS_KEY)
            .unwrap()
        else {
            return Vec::new();
        };
        serde_json::from_str::<Vec<archive_lookup::UnreadableRecord>>(&text)
            .unwrap()
            .into_iter()
            .map(|record| record.text)
            .collect()
    }

    /// Every different unreadable text is kept, one more than the bound
    /// leaves the record as it is, and entries that can be read carry over.
    /// Mutations caught: replacing a preserved copy, keeping one twice,
    /// dropping the bound, dropping readable entries.
    #[test]
    fn an_unreadable_archive_record_is_preserved_and_started_afresh() {
        let (_owner, _storage, broker) = fixture();
        let set = |text: &str| {
            broker
                .store_ref()
                .meta_set(ARCHIVED_SESSIONS_KEY, text)
                .unwrap();
        };
        let record = || {
            broker
                .record_session_archive(7, Path::new("/archives/7-a"))
                .map(|()| {
                    broker
                        .store_ref()
                        .meta_get(ARCHIVED_SESSIONS_KEY)
                        .unwrap()
                        .unwrap()
                })
        };
        let partly = r#"{"5":"/archives/5-a","6":{"path":"/archives/6-a"}}"#;
        set(partly);
        let recorder = crate::phase_telemetry::Recorder::default();
        {
            let _installed = crate::phase_telemetry::install(recorder.clone());
            assert_eq!(
                record().unwrap(),
                r#"{"5":"/archives/5-a","7":"/archives/7-a"}"#
            );
        }
        let (_, counts) = recorder.totals();
        assert_eq!(
            counts.get("checkout_retirement_archive_record_restarted"),
            Some(&1),
            "{counts:?}"
        );
        for text in ["two", "three", partly, "four"] {
            set(text);
            record().unwrap();
        }
        assert_eq!(preserved_texts(&broker), ["two", "three", partly, "four"]);
        set("five");
        assert!(record().is_err());
        assert_eq!(
            broker
                .store_ref()
                .meta_get(ARCHIVED_SESSIONS_KEY)
                .unwrap()
                .as_deref(),
            Some("five")
        );
        assert_eq!(preserved_texts(&broker), ["two", "three", partly, "four"]);
        assert_eq!(archive_lookup::UNREADABLE_RECORDS_MAX, 4);
    }

    /// While the record cannot be read, and after it started afresh, a
    /// session that may have been in it stays unknown, one that cannot have
    /// been does not, and one it names is found. Mutations caught: reading
    /// unreadable as none, not asking the preserved text, asking it for a
    /// session closed later, reading an odd value as none.
    #[test]
    fn a_session_the_unreadable_record_may_name_stays_unknown() {
        let (_owner, _storage, mut broker) = fixture();
        let (before, _) = closed(&mut broker, "before", |_| {});
        let set = |broker: &crate::Broker, key: &str, text: &str| {
            broker.store_ref().meta_set(key, text).unwrap();
        };
        let unknown = |broker: &crate::Broker, session_id: i64| {
            matches!(
                broker.lookup_recovery_archive(session_id, None),
                ArchiveLookup::Unknown(_)
            )
        };
        set(&broker, ARCHIVED_SESSIONS_KEY, "{\"1\":\"/arch");
        assert!(unknown(&broker, before.id));
        // An object of session ids tells who it does not name.
        let odd = format!("{{\"{}\":null}}", before.id + 1_000);
        set(&broker, ARCHIVED_SESSIONS_KEY, &odd);
        assert_eq!(
            broker.lookup_recovery_archive(before.id, None),
            ArchiveLookup::NoneProven
        );
        assert!(unknown(&broker, before.id + 1_000));
        // Another format may name anyone.
        set(&broker, ARCHIVED_SESSIONS_KEY, "{\"sessions\":{}}");
        assert!(unknown(&broker, before.id));
        // Started afresh: the preserved text still may name it.
        broker
            .record_session_archive(990_003, Path::new("/archives/990003-a"))
            .unwrap();
        assert!(unknown(&broker, before.id));
        // One closed later cannot be in it.
        std::thread::sleep(Duration::from_millis(20));
        let (after, _) = closed(&mut broker, "after", |_| {});
        assert_eq!(
            broker.lookup_recovery_archive(after.id, None),
            ArchiveLookup::NoneProven
        );
        // A preserved text that names an archive out of reach is asked.
        set(
            &broker,
            archive_lookup::UNREADABLE_RECORDS_KEY,
            &serde_json::json!([{
                "at_ms": crate::clock::epoch_ms(),
                "text": format!("{{\"{}\":\"/no/such/place/{}-a\",\"1000000\":null}}", before.id, before.id),
            }])
            .to_string(),
        );
        assert_eq!(
            broker.recorded_archive(before.id).unwrap(),
            Some(PathBuf::from(format!("/no/such/place/{}-a", before.id)))
        );
        assert!(unknown(&broker, before.id));
    }

    /// What a killed command left of a tombstone (an empty directory, or an
    /// empty note in it) comes back like any retired checkout; content is
    /// never touched. Mutations caught: adopting the empty directory,
    /// removing it before the lookup, taking content for a leftover.
    #[test]
    fn an_empty_directory_where_the_tombstone_was_is_restored() {
        let (_owner, _storage, mut broker) = fixture();
        let (_session, worktree, _) = retired_with_archive(&mut broker, "killed");
        let file = worktree.join(super::super::tombstone::TOMBSTONE_FILE);
        std::fs::remove_file(&file).unwrap();
        let archives = broker
            .pool_recovery_archive_root(false)
            .unwrap()
            .parent()
            .unwrap()
            .to_path_buf();
        let away = archives.with_file_name(".archives-away");
        std::fs::rename(&archives, &away).unwrap();
        assert!(broker.recreate_retired_checkout(&worktree).is_err());
        assert!(worktree.is_dir());
        std::fs::rename(&away, &archives).unwrap();
        std::fs::write(worktree.join("work.txt"), "content\n").unwrap();
        assert!(!broker.recreate_retired_checkout(&worktree).unwrap());
        assert!(worktree.join("work.txt").is_file());
        std::fs::remove_file(worktree.join("work.txt")).unwrap();
        std::fs::write(&file, "").unwrap();
        assert!(broker.recreate_retired_checkout(&worktree).unwrap());
        assert!(worktree.join("notes.txt").is_file());
    }

    /// New archives go to the pool's volume, in the marked broker-owned
    /// directory beside the checkouts; an archive left in host state stays
    /// found; an operation archive is never picked for a restore.
    #[test]
    fn retirement_archives_on_the_pool_and_still_finds_host_state_ones() {
        let (_owner, _storage, mut broker) = fixture();
        let (session, worktree, _) = retired_with_archive(&mut broker, "pool archive");
        let pool_root = broker
            .pool_recovery_archive_root(false)
            .expect("the pool-side archive root exists, identified by its marker");
        let archive = broker
            .newest_recovery_archive(session.id)
            .expect("the archive is found");
        assert!(archive.starts_with(&pool_root), "{}", archive.display());
        assert!(
            pool_root
                .parent()
                .unwrap()
                .join(".aethyme-recovery-archives-root.json")
                .is_file()
        );
        assert_eq!(
            std::fs::canonicalize(pool_root.parent().unwrap().parent().unwrap()).unwrap(),
            std::fs::canonicalize(worktree.parent().unwrap()).unwrap(),
            "beside the checkouts, on the pool's volume"
        );
        // An older archive in host state, and an operation archive.
        let host = broker.recovery_archive_root().unwrap();
        let legacy = host.join(format!("{}-legacy", 990_001));
        std::fs::create_dir_all(&legacy).unwrap();
        std::fs::write(legacy.join(crate::cleanup_resolve::MANIFEST_FILE), "{}").unwrap();
        assert_eq!(broker.newest_recovery_archive(990_001), Some(legacy));
        let operation = pool_root.join(format!("{}-operation-0123456789ab-1", 990_002));
        std::fs::create_dir_all(&operation).unwrap();
        std::fs::write(operation.join(crate::cleanup_resolve::MANIFEST_FILE), "{}").unwrap();
        assert_eq!(broker.newest_recovery_archive(990_002), None);
        assert_eq!(broker.newest_operation_archive(990_002), Some(operation));
    }

    /// The archive bound never removes an archive its owner kept with
    /// `storage keep-archive`.
    #[test]
    fn the_archive_bound_never_removes_an_archive_its_owner_kept() {
        let (_owner, _storage, mut broker) = fixture();
        let (session, _, _) = retired_with_archive(&mut broker, "kept archive");
        let archive = broker
            .newest_recovery_archive(session.id)
            .expect("the archive");
        std::fs::write(crate::storage_ledger::keep_marker(&archive), "kept\n").unwrap();
        let owned = broker.owned_recovery_archive(&archive).unwrap();
        let refused = broker
            .evict_landed_archive(&owned, Instant::now() + Duration::from_secs(60))
            .unwrap_err();
        assert!(refused.contains("kept by the owner's marker"), "{refused}");
        assert!(
            archive
                .join(crate::cleanup_resolve::MANIFEST_FILE)
                .is_file()
        );
    }

    /// The bound pass lists, sizes and classifies archives from metadata
    /// alone: archives it does not remove are never fully verified, and the
    /// archive roots are inspected once per pass, not once per archive.
    #[test]
    fn the_archive_bound_never_fully_verifies_archives_it_does_not_remove() {
        let (_owner, _storage, mut broker) = fixture();
        for label in ["bound one", "bound two", "bound three"] {
            retired_with_archive(&mut broker, label);
        }
        let recorder = crate::phase_telemetry::Recorder::default();
        let verified_before =
            crate::cleanup_resolve::FULL_ARCHIVE_VERIFICATIONS.with(std::cell::Cell::get);
        let usage = {
            let _installed = crate::phase_telemetry::install(recorder.clone());
            broker.enforce_recovery_archive_bound(Instant::now() + Duration::from_secs(60))
        };
        let verified_after =
            crate::cleanup_resolve::FULL_ARCHIVE_VERIFICATIONS.with(std::cell::Cell::get);
        assert_eq!(
            verified_after, verified_before,
            "no archive the pass keeps is fully verified"
        );
        let pass = &recorder.attachments()["recovery_archive_bound_pass"];
        assert_eq!(pass["listed"], 3, "{pass}");
        assert_eq!(pass["listing_skipped_by_budget"], 0, "{pass}");
        assert_eq!(pass["budget_stops"], 0, "{pass}");
        assert!(!usage.partial, "{usage:?}");
        assert_eq!(usage.pool.archives + usage.host_state.archives, 3);
        let (_, counts) = recorder.totals();
        assert_eq!(
            counts.get("recovery_archive_roots_inspect").copied(),
            Some(1),
            "{counts:?}"
        );
    }

    /// A pass out of budget stops, says so, and leaves the rest for later;
    /// sizes measured by an earlier pass are the cursor the next pass
    /// resumes from, so a backlog is measured once, not every run.
    #[test]
    fn the_archive_bound_respects_its_budget_and_resumes_from_measured_sizes() {
        let (_owner, _storage, mut broker) = fixture();
        for label in ["budget one", "budget two"] {
            retired_with_archive(&mut broker, label);
        }
        // Forget what the worker's own passes measured.
        let host_state = broker.storage_context().host_state_dir.clone().unwrap();
        let repository = broker.main_root().to_string_lossy().into_owned();
        crate::storage_ledger::record_archive_bound_state(
            &host_state,
            &repository,
            &crate::storage_ledger::ArchiveBoundState::default(),
        )
        .unwrap();

        // Out of budget before it starts: nothing listed, nothing walked.
        let recorder = crate::phase_telemetry::Recorder::default();
        let usage = {
            let _installed = crate::phase_telemetry::install(recorder.clone());
            broker.enforce_recovery_archive_bound(Instant::now())
        };
        assert!(usage.partial, "{usage:?}");
        let pass = &recorder.attachments()["recovery_archive_bound_pass"];
        assert_eq!(pass["listed"], 0, "{pass}");
        assert_eq!(pass["listing_skipped_by_budget"], 2, "{pass}");
        assert_eq!(pass["size_measured"], 0, "{pass}");
        assert_eq!(pass["budget_stops"], 1, "{pass}");

        // With budget: both measured and recorded.
        let recorder = crate::phase_telemetry::Recorder::default();
        let usage = {
            let _installed = crate::phase_telemetry::install(recorder.clone());
            broker.enforce_recovery_archive_bound(Instant::now() + Duration::from_secs(60))
        };
        assert!(!usage.partial, "{usage:?}");
        let pass = &recorder.attachments()["recovery_archive_bound_pass"];
        assert_eq!(pass["size_measured"], 2, "{pass}");
        assert_eq!(
            crate::storage_ledger::archive_bound_state(&host_state, &repository)
                .sizes
                .len(),
            2
        );

        // The next pass resumes from them: nothing is walked again.
        let recorder = crate::phase_telemetry::Recorder::default();
        let again = {
            let _installed = crate::phase_telemetry::install(recorder.clone());
            broker.enforce_recovery_archive_bound(Instant::now() + Duration::from_secs(60))
        };
        let pass = &recorder.attachments()["recovery_archive_bound_pass"];
        assert_eq!(pass["size_measured"], 0, "{pass}");
        assert_eq!(pass["size_cached"], 2, "{pass}");
        assert_eq!(
            again.pool.bytes + again.host_state.bytes,
            usage.pool.bytes + usage.host_state.bytes
        );
    }

    /// A checkout holding only a commit not yet on the default branch,
    /// retired through an archive, whose commit then lands on the primary
    /// checkout: the archive holds nothing that exists nowhere else.
    /// Returns the archive.
    fn retired_then_landed(broker: &mut crate::Broker, label: &str) -> PathBuf {
        let (session, worktree) = closed(broker, label, |worktree| {
            let name = format!("{}.txt", label.replace(' ', "-"));
            std::fs::write(worktree.join(&name), "landed later\n").unwrap();
            git(worktree, &["add", &name]);
            git(
                worktree,
                &[
                    "-c",
                    "user.name=t",
                    "-c",
                    "user.email=t@example.invalid",
                    "commit",
                    "-qm",
                    "work that lands",
                ],
            );
        });
        let head = git(&worktree, &["rev-parse", "HEAD"]).trim().to_string();
        let report = archive_run(broker);
        assert_eq!(report.retired_archived, 1, "{report:#?}");
        let root = broker.main_root().to_path_buf();
        git(&root, &["merge", "-q", "--no-ff", "-m", "land", &head]);
        broker
            .newest_recovery_archive(session.id)
            .expect("the archive")
    }

    /// One bound pass with the test hooks set, returning its usage and the
    /// pass telemetry.
    fn bound_pass(
        broker: &crate::Broker,
        skew_days: i64,
        extra_skew_ms: i64,
    ) -> (
        crate::storage_ledger::RecoveryArchiveUsage,
        serde_json::Value,
    ) {
        super::super::archive_bound::CLOCK_SKEW_MS_FOR_TEST
            .with(|skew| skew.set(skew_days * 86_400_000 + extra_skew_ms));
        super::super::archive_bound::BOUND_BYTES_FOR_TEST.with(|bound| bound.set(Some(1)));
        let recorder = crate::phase_telemetry::Recorder::default();
        let usage = {
            let _installed = crate::phase_telemetry::install(recorder.clone());
            broker.enforce_recovery_archive_bound(Instant::now() + Duration::from_secs(120))
        };
        super::super::archive_bound::CLOCK_SKEW_MS_FOR_TEST.with(|skew| skew.set(0));
        super::super::archive_bound::BOUND_BYTES_FOR_TEST.with(|bound| bound.set(None));
        let pass = recorder.attachments()["recovery_archive_bound_pass"].clone();
        (usage, pass)
    }

    fn full_proofs() -> usize {
        crate::cleanup_resolve::FULL_ARCHIVE_VERIFICATIONS.with(std::cell::Cell::get)
    }

    /// Over the bound, the pass removes landed archives, fully proving
    /// exactly the archives it removes and no other.
    #[test]
    fn an_over_bound_pass_fully_proves_exactly_the_archives_it_removes() {
        let (_owner, _storage, mut broker) = fixture();
        let first = retired_then_landed(&mut broker, "evict one");
        let second = retired_then_landed(&mut broker, "evict two");
        retired_with_archive(&mut broker, "keeps unique work");
        let before = full_proofs();
        let (usage, pass) = bound_pass(&broker, 30, 0);
        assert_eq!(usage.evicted, 2, "{usage:?} {pass}");
        assert_eq!(full_proofs() - before, usage.evicted, "{pass}");
        assert_eq!(pass["proofs"], 2, "{pass}");
        assert!(!first.exists() && !second.exists());
        // The archive holding unique work stays, and is named.
        assert!(usage.over_bound, "{usage:?}");
        assert_eq!(usage.unique_kept_over_bound, 1, "{usage:?}");
    }

    /// An archive whose manifest says landed but whose content changed is
    /// never removed by the bound: the full proof refuses it, and later
    /// passes rotate past it instead of proving it again every run.
    #[test]
    fn the_bound_never_removes_an_archive_whose_content_was_altered() {
        let (_owner, _storage, mut broker) = fixture();
        let archive = retired_then_landed(&mut broker, "altered");
        std::fs::write(archive.join("added-after.txt"), "not in the manifest\n").unwrap();
        let before = full_proofs();
        let (usage, pass) = bound_pass(&broker, 30, 0);
        assert_eq!(usage.evicted, 0, "{usage:?} {pass}");
        assert_eq!(pass["proof_failures"], 1, "{pass}");
        assert_eq!(full_proofs() - before, 1);
        assert!(
            archive
                .join(crate::cleanup_resolve::MANIFEST_FILE)
                .is_file()
        );
        assert!(archive.join("added-after.txt").is_file());
        // The next pass passes over it until its retry is due.
        let (again, pass) = bound_pass(&broker, 30, 0);
        assert_eq!(again.evicted, 0, "{pass}");
        assert_eq!(pass["proofs"], 0, "{pass}");
        assert_eq!(pass["proof_deferred_skipped"], 1, "{pass}");
        assert!(archive.join("added-after.txt").is_file());
    }

    /// A removal proof that runs out of budget leaves its archive intact,
    /// does not hold back the archives behind it, is passed over by the
    /// next pass, and is retried first with a fresh budget once due.
    #[test]
    fn a_proof_out_of_budget_is_rotated_past_and_retried_later() {
        let (_owner, _storage, mut broker) = fixture();
        let older = retired_then_landed(&mut broker, "proof times out");
        let newer = retired_then_landed(&mut broker, "proof behind it");
        super::super::archive_bound::EXPIRED_PROOFS_FOR_TEST.with(|left| left.set(1));
        let (usage, pass) = bound_pass(&broker, 30, 0);
        super::super::archive_bound::EXPIRED_PROOFS_FOR_TEST.with(|left| left.set(0));
        assert_eq!(pass["proof_timeouts"], 1, "{pass}");
        assert_eq!(usage.evicted, 1, "{usage:?} {pass}");
        assert!(
            older.join(crate::cleanup_resolve::MANIFEST_FILE).is_file(),
            "the archive whose proof timed out is intact"
        );
        assert!(!newer.exists(), "the archive behind it was still removed");
        // Not due yet: passed over.
        let (again, pass) = bound_pass(&broker, 30, 0);
        assert_eq!(again.evicted, 0, "{pass}");
        assert_eq!(pass["proof_deferred_skipped"], 1, "{pass}");
        assert!(older.join(crate::cleanup_resolve::MANIFEST_FILE).is_file());
        // Due: retried first, with a fresh budget, and removed.
        let (later, pass) = bound_pass(&broker, 30, 2 * 60 * 60 * 1_000);
        assert_eq!(pass["proof_retries"], 1, "{pass}");
        assert_eq!(later.evicted, 1, "{later:?} {pass}");
        assert!(!older.exists());
    }

    /// One bound pass, within the bound, whose rotation stops after
    /// `stop` archives and which starts `walks` size walks at most.
    fn interrupted_pass(
        broker: &crate::Broker,
        stop: Option<usize>,
        walks: Option<usize>,
    ) -> (
        crate::storage_ledger::RecoveryArchiveUsage,
        serde_json::Value,
    ) {
        crate::cleanup_resolve::LISTING_STOPS_AFTER_FOR_TEST.with(|cell| cell.set(stop));
        super::super::archive_bound::WALKS_LEFT_FOR_TEST.with(|cell| cell.set(walks));
        let recorder = crate::phase_telemetry::Recorder::default();
        let usage = {
            let _installed = crate::phase_telemetry::install(recorder.clone());
            broker.enforce_recovery_archive_bound(Instant::now() + Duration::from_secs(60))
        };
        crate::cleanup_resolve::LISTING_STOPS_AFTER_FOR_TEST.with(|cell| cell.set(None));
        super::super::archive_bound::WALKS_LEFT_FOR_TEST.with(|cell| cell.set(None));
        let pass = recorder.attachments()["recovery_archive_bound_pass"].clone();
        (usage, pass)
    }

    fn archive_bytes(usage: &crate::storage_ledger::RecoveryArchiveUsage) -> (usize, u64) {
        (
            usage.pool.archives + usage.host_state.archives,
            usage.pool.bytes + usage.host_state.bytes,
        )
    }

    fn forget_archive_bound_state(broker: &crate::Broker) -> (PathBuf, String) {
        let host_state = broker.storage_context().host_state_dir.clone().unwrap();
        let repository = broker.main_root().to_string_lossy().into_owned();
        crate::storage_ledger::record_archive_bound_state(
            &host_state,
            &repository,
            &crate::storage_ledger::ArchiveBoundState::default(),
        )
        .unwrap();
        (host_state, repository)
    }

    /// An archive the broker cannot vouch for, in host state (listed first).
    fn unowned_archive(broker: &crate::Broker) -> PathBuf {
        let archive = broker
            .recovery_archive_root()
            .unwrap()
            .join("990010-unowned");
        std::fs::create_dir_all(&archive).unwrap();
        std::fs::write(archive.join("content"), vec![0_u8; 1000]).unwrap();
        archive
    }

    /// A partial pass counts an archive it cannot vouch for, and did not
    /// reach or could not walk, with its last measured size: the total is
    /// whole and known. Reached with budget, it is walked afresh. Mutations
    /// caught: not carrying its size, taking it instead of a new walk.
    #[test]
    fn an_unwalked_unowned_archive_counts_with_its_last_size() {
        let (_owner, _storage, mut broker) = fixture();
        for label in ["carry one", "carry two"] {
            retired_with_archive(&mut broker, label);
        }
        let unowned = unowned_archive(&broker);
        let (host_state, repository) = forget_archive_bound_state(&broker);
        let (complete, pass) = interrupted_pass(&broker, None, None);
        assert!(!complete.partial && complete.total_known, "{pass}");
        assert_eq!(pass["total_from_earlier_sizes"], false, "{pass}");
        assert_eq!(archive_bytes(&complete).0, 3);

        // It grew, but its walk runs out of budget: the last size counts.
        std::fs::write(unowned.join("more"), vec![0_u8; 500]).unwrap();
        let (fell_back, pass) = interrupted_pass(&broker, None, Some(0));
        assert!(fell_back.partial && fell_back.total_known, "{pass}");
        assert_eq!(pass["walk_fell_back"], 1, "{pass}");
        assert_eq!(pass["size_unknown"], 0, "{pass}");
        assert_eq!(archive_bytes(&fell_back), archive_bytes(&complete));

        // Reached with budget (the first listed): walked afresh, and the
        // two not reached count from their sizes.
        let (walked, pass) = interrupted_pass(&broker, Some(1), None);
        assert!(walked.partial && walked.total_known, "{pass}");
        assert_eq!(pass["size_measured"], 1, "{pass}");
        assert_eq!(pass["counted_from_earlier_size"], 2, "{pass}");
        assert_eq!(pass["total_from_earlier_sizes"], true, "{pass}");
        assert_eq!(
            archive_bytes(&walked),
            (3, archive_bytes(&complete).1 + 500)
        );

        // The listing resumes after it: not reached, its new size counts,
        // and the cursor moves on every pass.
        let cursor =
            || crate::storage_ledger::archive_bound_state(&host_state, &repository).listing_cursor;
        let before = cursor();
        let (resumed, pass) = interrupted_pass(&broker, Some(1), None);
        assert!(resumed.partial && resumed.total_known, "{pass}");
        assert_eq!(pass["counted_from_earlier_size"], 2, "{pass}");
        assert_eq!(archive_bytes(&resumed), archive_bytes(&walked));
        assert_ne!(cursor(), before);

        // Gone: no longer counted, from any size.
        std::fs::remove_dir_all(&unowned).unwrap();
        let (gone, pass) = interrupted_pass(&broker, Some(1), None);
        assert!(gone.total_known, "{pass}");
        assert_eq!(archive_bytes(&gone).0, 2, "{pass}");
        assert!(
            crate::storage_ledger::archive_bound_state(&host_state, &repository)
                .unowned_sizes
                .is_empty()
        );
    }

    /// An archive no pass measured leaves the total unknown (the next run
    /// is due), whether the listing reached it or not.
    #[test]
    fn an_unmeasured_new_archive_leaves_the_total_unknown() {
        let (_owner, _storage, mut broker) = fixture();
        retired_with_archive(&mut broker, "measured before");
        forget_archive_bound_state(&broker);
        let (known, pass) = interrupted_pass(&broker, None, None);
        assert!(known.total_known, "{pass}");
        retired_with_archive(&mut broker, "measured never");
        // The run that archived it measured it too: forget that size alone.
        let host_state = broker.storage_context().host_state_dir.clone().unwrap();
        let repository = broker.main_root().to_string_lossy().into_owned();
        let mut state = crate::storage_ledger::archive_bound_state(&host_state, &repository);
        assert_eq!(state.sizes.len(), 2);
        let newest = state
            .sizes
            .iter()
            .max_by_key(|(_, size)| size.created_at_ms)
            .map(|(path, _)| path.clone());
        state.sizes.remove(&newest.unwrap());
        state.listing_cursor = None;
        crate::storage_ledger::record_archive_bound_state(&host_state, &repository, &state)
            .unwrap();
        let (unwalked, pass) = interrupted_pass(&broker, None, Some(0));
        assert!(!unwalked.total_known, "{pass}");
        assert_eq!(pass["size_unknown"], 1, "{pass}");
        let (measured, pass) = interrupted_pass(&broker, None, None);
        assert!(measured.total_known, "{pass}");
        // A rotation that lists nothing is no progress: not known either.
        let (stalled, pass) = interrupted_pass(&broker, Some(0), None);
        assert_eq!(pass["size_unknown"], 0, "{pass}");
        assert!(!stalled.total_known, "{pass}");
    }

    /// The bound state, changed in place by `change`.
    fn change_archive_bound_state(
        broker: &crate::Broker,
        change: impl FnOnce(&mut crate::storage_ledger::ArchiveBoundState),
    ) -> crate::storage_ledger::ArchiveBoundState {
        let host_state = broker.storage_context().host_state_dir.clone().unwrap();
        let repository = broker.main_root().to_string_lossy().into_owned();
        let mut state = crate::storage_ledger::archive_bound_state(&host_state, &repository);
        change(&mut state);
        crate::storage_ledger::record_archive_bound_state(&host_state, &repository, &state)
            .unwrap();
        state
    }

    fn read_archive_bound_state(
        broker: &crate::Broker,
    ) -> crate::storage_ledger::ArchiveBoundState {
        change_archive_bound_state(broker, |_| {})
    }

    /// A new archive far behind the cursor costs one pass: it is listed and
    /// walked first, once, and the cursor moves over the rotation alone.
    #[test]
    fn a_new_archive_is_listed_first_and_leaves_the_cursor_alone() {
        let (_owner, _storage, mut broker) = fixture();
        for label in ["first one", "first two", "first three"] {
            retired_with_archive(&mut broker, label);
        }
        forget_archive_bound_state(&broker);
        let (complete, _) = interrupted_pass(&broker, None, None);
        let mut order = read_archive_bound_state(&broker)
            .sizes
            .into_keys()
            .collect::<Vec<_>>();
        order.sort();
        interrupted_pass(&broker, Some(1), None);
        let state = change_archive_bound_state(&broker, |state| {
            state.sizes.remove(&order[2]);
        });
        assert_eq!(state.listing_cursor.as_ref(), Some(&order[0]));
        let (usage, pass) = interrupted_pass(&broker, Some(1), None);
        assert!(usage.partial && usage.total_known, "{pass}");
        assert_eq!(pass["listed_first"], 1, "{pass}");
        assert_eq!(pass["listed"], 2, "{pass}");
        assert_eq!(pass["size_measured"], 1, "{pass}");
        assert_eq!(archive_bytes(&usage), archive_bytes(&complete));
        let state = read_archive_bound_state(&broker);
        assert_eq!(state.listing_cursor.as_ref(), Some(&order[1]));
        // Listed first is not progress of the rotation.
        change_archive_bound_state(&broker, |state| {
            state.sizes.remove(&order[0]);
        });
        let (stalled, pass) = interrupted_pass(&broker, Some(0), None);
        assert_eq!(pass["listed_first"], 1, "{pass}");
        assert!(!stalled.total_known, "{pass}");
        let state = read_archive_bound_state(&broker);
        assert_eq!(state.listing_cursor.as_ref(), Some(&order[1]));
    }

    /// An earlier unowned size older than a day still counts, but no longer
    /// makes the total known; nor does one whose walk failed since.
    #[test]
    fn an_old_or_failed_unowned_size_leaves_the_total_unknown() {
        let (_owner, _storage, broker) = fixture();
        let unowned = unowned_archive(&broker);
        forget_archive_bound_state(&broker);
        let (complete, _) = interrupted_pass(&broker, None, None);
        assert_eq!(archive_bytes(&complete), (1, 1000));
        let skewed = |ms: i64| {
            super::super::archive_bound::CLOCK_SKEW_MS_FOR_TEST.with(|skew| skew.set(ms));
            let result = interrupted_pass(&broker, None, Some(0));
            super::super::archive_bound::CLOCK_SKEW_MS_FOR_TEST.with(|skew| skew.set(0));
            result
        };
        let (recent, pass) = skewed(23 * 60 * 60 * 1_000);
        assert!(recent.total_known, "{pass}");
        let (old, pass) = skewed(25 * 60 * 60 * 1_000);
        assert!(!old.total_known, "{pass}");
        assert_eq!(pass["size_stale"], 1, "{pass}");
        assert_eq!(pass["listed_first"], 1, "{pass}");
        assert_eq!(archive_bytes(&old), (1, 1000));

        super::super::archive_bound::FAILED_WALKS_FOR_TEST.with(|fail| fail.set(true));
        let (failed, pass) = interrupted_pass(&broker, None, None);
        super::super::archive_bound::FAILED_WALKS_FOR_TEST.with(|fail| fail.set(false));
        assert!(!failed.total_known, "{pass}");
        assert_eq!(archive_bytes(&failed), (1, 1000));
        // Still so until a walk completes.
        let (unwalked, pass) = interrupted_pass(&broker, None, Some(0));
        assert!(!unwalked.total_known, "{pass}");
        let (walked, pass) = interrupted_pass(&broker, None, None);
        assert!(walked.total_known, "{pass}");
        std::fs::remove_dir_all(&unowned).unwrap();
    }

    /// With time for one walk a pass, unowned archives take turns, and an
    /// owned one whose walk ran out of budget before waits behind them.
    #[test]
    fn walks_take_turns_and_deferred_owned_archives_go_last() {
        let (_owner, _storage, mut broker) = fixture();
        retired_with_archive(&mut broker, "too large");
        forget_archive_bound_state(&broker);
        interrupted_pass(&broker, None, None);
        let first = unowned_archive(&broker);
        let second = first.with_file_name("990011-unowned");
        std::fs::create_dir_all(&second).unwrap();
        let mut owned = String::new();
        change_archive_bound_state(&broker, |state| {
            owned = state.sizes.keys().next().unwrap().clone();
            state.sizes.clear();
            state.size_deferred_at_ms.insert(owned.clone(), 1);
        });
        let one_walk = || {
            interrupted_pass(&broker, None, Some(1));
            read_archive_bound_state(&broker)
        };
        let state = one_walk();
        let measured = |state: &crate::storage_ledger::ArchiveBoundState, path: &Path| {
            state.unowned_sizes[&path.to_string_lossy().into_owned()]
                .bytes
                .is_some()
        };
        assert!(state.sizes.is_empty(), "{state:?}");
        assert!(measured(&state, &first) && !measured(&state, &second));
        assert!(
            state.size_deferred_at_ms.contains_key(&owned),
            "kept while not tried"
        );
        let state = one_walk();
        assert!(measured(&state, &first) && measured(&state, &second));
        // Not deferred, it goes first.
        change_archive_bound_state(&broker, |state| state.size_deferred_at_ms.clear());
        assert!(one_walk().sizes.contains_key(&owned));
    }

    /// What a path no longer holds is not counted: an archive's size goes
    /// when another replaced it, an unowned size when the archive is owned.
    #[test]
    fn sizes_of_what_a_path_held_before_are_dropped() {
        let (_owner, _storage, mut broker) = fixture();
        retired_with_archive(&mut broker, "replaced");
        forget_archive_bound_state(&broker);
        let (complete, _) = interrupted_pass(&broker, None, None);
        let mut path = String::new();
        change_archive_bound_state(&broker, |state| {
            path = state.sizes.keys().next().unwrap().clone();
            state.unowned_sizes.insert(
                path.clone(),
                crate::storage_ledger::UnownedArchiveSize {
                    bytes: Some(999_999_999),
                    measured_at_ms: crate::clock::epoch_ms(),
                    tried_at_ms: crate::clock::epoch_ms(),
                },
            );
        });
        let (owned, pass) = interrupted_pass(&broker, None, None);
        assert_eq!(archive_bytes(&owned), archive_bytes(&complete), "{pass}");
        assert!(read_archive_bound_state(&broker).unowned_sizes.is_empty());

        change_archive_bound_state(&broker, |state| {
            state.sizes.get_mut(&path).unwrap().created_at_ms -= 1;
        });
        let (replaced, pass) = interrupted_pass(&broker, None, Some(0));
        assert!(!replaced.total_known, "{pass}");
        assert!(read_archive_bound_state(&broker).sizes.is_empty());
    }

    /// An archive directory that cannot be listed, or a pool that is gone,
    /// makes the total unknown and keeps what was measured in it.
    #[test]
    fn an_unlistable_root_or_absent_pool_leaves_the_total_unknown() {
        let (_owner, _storage, mut broker) = fixture();
        retired_with_archive(&mut broker, "on the pool");
        unowned_archive(&broker);
        forget_archive_bound_state(&broker);
        let (complete, _) = interrupted_pass(&broker, None, None);
        assert!(complete.total_known);
        let before = read_archive_bound_state(&broker);

        let host = broker.recovery_archive_root().unwrap();
        let aside = host.with_file_name("aside");
        std::fs::rename(&host, &aside).unwrap();
        std::fs::write(&host, "not a directory").unwrap();
        let (failed, pass) = interrupted_pass(&broker, None, None);
        assert!(!failed.total_known, "{pass}");
        assert_eq!(pass["root_failures"], 1, "{pass}");
        assert_eq!(
            read_archive_bound_state(&broker).unowned_sizes,
            before.unowned_sizes
        );
        std::fs::remove_file(&host).unwrap();
        std::fs::rename(&aside, &host).unwrap();

        let parent = broker
            .pool_recovery_archive_root(false)
            .unwrap()
            .parent()
            .unwrap()
            .to_path_buf();
        let away = parent.with_file_name(".archives-unmounted");
        std::fs::rename(&parent, &away).unwrap();
        for _ in 0..2 {
            let (absent, pass) = interrupted_pass(&broker, None, None);
            assert!(!absent.total_known && absent.only_pool_absent, "{pass}");
            assert_eq!(pass["pool_absent"], true, "{pass}");
            assert_eq!(read_archive_bound_state(&broker).sizes, before.sizes);
        }
        // With something else unknown too, it is not the only reason.
        let (stale, pass) = {
            change_archive_bound_state(&broker, |state| state.unowned_sizes.clear());
            interrupted_pass(&broker, None, Some(0))
        };
        assert!(!stale.total_known && !stale.only_pool_absent, "{pass}");
        std::fs::rename(&away, &parent).unwrap();
        let (back, pass) = interrupted_pass(&broker, None, None);
        assert!(back.total_known, "{pass}");
        assert_eq!(pass["size_cached"], 1, "{pass}");

        // Gone, with nothing recorded in it: forgotten, the total is known.
        std::fs::rename(&parent, &away).unwrap();
        change_archive_bound_state(&broker, |state| state.sizes.clear());
        let (gone, pass) = interrupted_pass(&broker, None, None);
        assert!(gone.total_known && !gone.only_pool_absent, "{pass}");
        assert_eq!(read_archive_bound_state(&broker).pool_root, None);
        std::fs::rename(&away, &parent).unwrap();
    }

    /// A size carried for an unowned archive puts the total over the bound
    /// but removes nothing by itself; walked afresh, it counts for removal.
    #[test]
    fn a_carried_unowned_size_removes_no_archive() {
        let (_owner, _storage, mut broker) = fixture();
        let archive = retired_then_landed(&mut broker, "landed beside unowned");
        unowned_archive(&broker);
        forget_archive_bound_state(&broker);
        let (complete, _) = interrupted_pass(&broker, None, None);
        let bound = archive_bytes(&complete).1 - 500;
        let pass = |walks| {
            super::super::archive_bound::CLOCK_SKEW_MS_FOR_TEST
                .with(|skew| skew.set(30 * 86_400_000));
            super::super::archive_bound::BOUND_BYTES_FOR_TEST.with(|cell| cell.set(Some(bound)));
            let result = interrupted_pass(&broker, None, walks);
            super::super::archive_bound::BOUND_BYTES_FOR_TEST.with(|cell| cell.set(None));
            super::super::archive_bound::CLOCK_SKEW_MS_FOR_TEST.with(|skew| skew.set(0));
            result
        };
        let (carried, telemetry) = pass(Some(0));
        assert!(carried.over_bound, "{telemetry}");
        assert_eq!(carried.evicted, 0, "{telemetry}");
        assert!(archive.exists());
        let (walked, telemetry) = pass(None);
        assert_eq!(walked.evicted, 1, "{telemetry}");
        assert!(!archive.exists());
    }

    /// Removals that made some and stop on their budget with an aged-out
    /// archive left say so, which keeps the next pass due; a pass that
    /// removed nothing does not (those left may never land).
    #[test]
    fn an_unfinished_expiry_is_recorded() {
        let (_owner, _storage, mut broker) = fixture();
        let first = retired_then_landed(&mut broker, "aged out first");
        let second = retired_then_landed(&mut broker, "aged out second");
        let pass = |removals| {
            super::super::archive_bound::REMOVALS_LEFT_FOR_TEST.with(|cell| cell.set(removals));
            super::super::archive_bound::CLOCK_SKEW_MS_FOR_TEST
                .with(|skew| skew.set(100 * 86_400_000));
            let result = interrupted_pass(&broker, None, None);
            super::super::archive_bound::CLOCK_SKEW_MS_FOR_TEST.with(|skew| skew.set(0));
            super::super::archive_bound::REMOVALS_LEFT_FOR_TEST.with(|cell| cell.set(None));
            result.0
        };
        let none = pass(Some(0));
        assert_eq!(none.evicted, 0, "{none:?}");
        assert!(!none.eviction_unfinished, "{none:?}");
        assert!(first.exists() && second.exists());
        let stopped = pass(Some(1));
        assert_eq!(stopped.evicted, 1, "{stopped:?}");
        assert!(stopped.eviction_unfinished, "{stopped:?}");
        assert!(!first.exists() && second.exists());
        let finished = pass(None);
        assert!(!finished.eviction_unfinished, "{finished:?}");
        assert!(!second.exists());
    }

    /// Over the bound by earlier sizes alone is over the bound, and due.
    #[test]
    fn a_partial_pass_over_the_bound_by_earlier_sizes_stays_due() {
        let (_owner, _storage, mut broker) = fixture();
        for label in ["over one", "over two"] {
            retired_with_archive(&mut broker, label);
        }
        forget_archive_bound_state(&broker);
        interrupted_pass(&broker, None, None);
        super::super::archive_bound::BOUND_BYTES_FOR_TEST.with(|bound| bound.set(Some(1)));
        let (usage, pass) = interrupted_pass(&broker, Some(1), None);
        super::super::archive_bound::BOUND_BYTES_FOR_TEST.with(|bound| bound.set(None));
        assert!(usage.over_bound && usage.total_known, "{usage:?} {pass}");
        assert!(super::archive_bound_due(
            Some(super::super::archive_bound::LastArchiveBound {
                observed_at_ms: usage.observed_at_ms,
                over_bound: usage.over_bound,
                partial: usage.partial,
                total_known: usage.total_known,
                only_pool_absent: usage.only_pool_absent,
                eviction_unfinished: usage.eviction_unfinished,
            }),
            false,
            usage.observed_at_ms + 1,
        ));
    }

    /// A listing resumes after the archive an interrupted listing reached
    /// last, and wraps, so every archive is reached over several runs.
    #[test]
    fn an_interrupted_listing_resumes_after_its_cursor() {
        let (_owner, _storage, mut broker) = fixture();
        for label in ["cursor one", "cursor two", "cursor three"] {
            retired_with_archive(&mut broker, label);
        }
        let deadline = Instant::now() + Duration::from_secs(60);
        let full = broker
            .recovery_archive_listing(deadline, None, &|_| true)
            .unwrap();
        let order = full
            .owned
            .iter()
            .map(|archive| archive.path.clone())
            .collect::<Vec<_>>();
        assert_eq!(order.len(), 3);
        assert_eq!(full.last_listed.as_ref(), Some(&order[2]));
        assert!(full.not_listed.is_empty());
        let resumed = broker
            .recovery_archive_listing(deadline, Some(&order[0]), &|_| true)
            .unwrap();
        let resumed_order = resumed
            .owned
            .iter()
            .map(|archive| archive.path.clone())
            .collect::<Vec<_>>();
        assert_eq!(
            resumed_order,
            vec![order[1].clone(), order[2].clone(), order[0].clone()]
        );
        // Out of budget: nothing listed, everything left for the next run.
        let stopped = broker
            .recovery_archive_listing(Instant::now(), Some(&order[1]), &|_| true)
            .unwrap();
        assert!(stopped.owned.is_empty());
        assert_eq!(
            stopped.not_listed,
            vec![order[2].clone(), order[0].clone(), order[1].clone()]
        );
    }

    /// A restore whose cleanup fails leaves nothing at the session's path
    /// (it was built at a sibling staging path) and a marker that refuses
    /// any reuse there until the leftovers are removed.
    #[test]
    fn a_failed_restore_whose_undo_fails_blocks_reuse_until_resolved() {
        let (_owner, _storage, mut broker) = fixture();
        let (_session, worktree, _) = retired_with_archive(&mut broker, "failed undo");
        crate::cleanup_resolve::FAIL_AFTER_ADD_FOR_TEST.with(|cell| cell.set(true));
        crate::cleanup_resolve::FAIL_UNDO_FOR_TEST.with(|cell| cell.set(true));
        let failed = broker.recreate_retired_checkout(&worktree);
        crate::cleanup_resolve::FAIL_AFTER_ADD_FOR_TEST.with(|cell| cell.set(false));
        crate::cleanup_resolve::FAIL_UNDO_FOR_TEST.with(|cell| cell.set(false));
        let error = failed
            .expect_err("the injected failure refuses")
            .to_string();
        assert!(error.contains("could not be removed"), "{error}");
        // The session's path holds no partial tree: the tombstone is back.
        assert!(super::super::tombstone::is_checkout_tombstone(&worktree));
        let staging = crate::cleanup_resolve::restore_staging_path(&worktree);
        assert!(
            staging.join(".git").exists(),
            "the partial checkout is aside"
        );
        assert!(crate::cleanup_resolve::restore_incomplete(&worktree));
        // Reuse is refused while the marker is there.
        let refused = broker
            .recreate_retired_checkout(&worktree)
            .expect_err("an incomplete restore blocks reuse")
            .to_string();
        assert!(refused.contains("did not complete"), "{refused}");
        // Resolved by hand: the next reuse restores.
        git(
            broker.main_root(),
            &["worktree", "remove", "--force", &staging.to_string_lossy()],
        );
        std::fs::remove_file(crate::cleanup_resolve::restore_incomplete_marker(&worktree)).unwrap();
        assert!(broker.recreate_retired_checkout(&worktree).unwrap());
        assert!(worktree.join("notes.txt").is_file());
        assert!(!crate::cleanup_resolve::restore_incomplete(&worktree));
    }

    /// After a restore the session's preparation reads stale, the session
    /// gets the same session-scoped blocker as an idle strip, and the
    /// command's output names the prepare command.
    #[test]
    fn a_restore_leaves_the_prepare_signal_and_next_action() {
        let (_owner, _storage, mut broker) = fixture();
        let (session, worktree) = closed(&mut broker, "restore prepares", |worktree| {
            std::fs::create_dir_all(worktree.join(".aethyme")).unwrap();
            std::fs::write(
                worktree.join(".aethyme/prepare.toml"),
                "schema_version = 1\n\n[[steps]]\nname = \"deps\"\ncommand = [\"sh\", \"-c\", \"true\"]\n\
                 inputs = [\"lock.file\"]\noutputs = [\"node_modules/\"]\ncache = \"repository_shared\"\n\
                 required_for_hooks = false\n",
            )
            .unwrap();
            git(worktree, &["add", "-f", ".aethyme/prepare.toml"]);
            git(
                worktree,
                &[
                    "-c",
                    "user.name=t",
                    "-c",
                    "user.email=t@example.invalid",
                    "commit",
                    "-qm",
                    "declare preparation",
                ],
            );
            std::fs::write(worktree.join("notes.txt"), "untracked notes\n").unwrap();
        });
        let report = archive_run(&mut broker);
        assert_eq!(report.retired_archived, 1, "{report:#?}");
        crate::broker::take_last_checkout_restore();
        assert!(broker.recreate_retired_checkout(&worktree).unwrap());
        let restored = crate::broker::take_last_checkout_restore().expect("a restore report");
        let command = format!("aethyme broker submit prepare --session {}", session.id);
        assert_eq!(restored.next_action.as_deref(), Some(command.as_str()));
        assert!(
            restored.lines().iter().any(|line| line.contains(&command)),
            "{:?}",
            restored.lines()
        );
        assert!(crate::preparation::stripped_since_prepared(
            broker.main_root(),
            session.id
        ));
    }

    /// When the branch moved after the archive was written, the restored
    /// checkout is detached at the archived HEAD and the command's output
    /// says so, with the branch tip and the commands to reconcile.
    #[test]
    fn a_restore_onto_a_moved_branch_reports_the_detached_checkout() {
        let (_owner, _storage, mut broker) = fixture();
        let (session, worktree, head) = retired_with_archive(&mut broker, "moved branch");
        let elsewhere = git(broker.main_root(), &["rev-parse", "HEAD"])
            .trim()
            .to_string();
        assert_ne!(elsewhere, head);
        git(
            broker.main_root(),
            &["branch", "-f", &session.branch, &elsewhere],
        );
        crate::broker::take_last_checkout_restore();
        assert!(broker.recreate_retired_checkout(&worktree).unwrap());
        assert_eq!(git(&worktree, &["rev-parse", "HEAD"]).trim(), head);
        let restored = crate::broker::take_last_checkout_restore().expect("a restore report");
        let detached = restored.detached.clone().expect("detached");
        assert_eq!(detached.branch_tip, elsewhere);
        assert_eq!(detached.archived_head, head);
        assert!(detached.reconcile_command.contains("switch -c"));
        let lines = restored.lines();
        assert!(lines[0].contains("DETACHED"), "{lines:?}");
        let value = serde_json::to_value(&restored).unwrap();
        assert_eq!(value["detached"]["branch_tip"], elsewhere.as_str());
    }

    /// An idle open session whose preparation declares the top-level
    /// `node_modules/` and a file inside a Python environment loses the
    /// proved environment root and the proved pnpm workspace members with
    /// the root; what the closed-checkout proofs refuse is kept with their
    /// reason; preparation then reads not current. With the top-level
    /// `node_modules` unprovable, members are kept as `member_root_kept`.
    #[test]
    fn the_idle_strip_takes_environment_roots_and_members_with_their_root() {
        let (_owner, _storage, mut broker) = fixture();
        exclude_node_modules(&broker);
        std::fs::write(
            broker.main_root().join(".git/info/exclude"),
            "node_modules/\n.venv/\n",
        )
        .unwrap();
        crate::session_holder::set_process_use_snapshot_for_tests(Some(
            crate::reclaim::OpenFileSnapshot::Complete(Vec::new()),
        ));
        let prepare = "schema_version = 1\n\n[[steps]]\nname = \"js\"\ncommand = [\"sh\", \"-c\", \"true\"]\n\
             inputs = [\"lock.file\"]\noutputs = [\"node_modules/\"]\ncache = \"repository_shared\"\n\
             required_for_hooks = false\n\n[[steps]]\nname = \"py\"\ncommand = [\"sh\", \"-c\", \"true\"]\n\
             inputs = [\"lock.file\"]\noutputs = [\"tools/.venv/bin/tool\", \"tools/.venv/bin/python\", \"bad/.venv/bin/tool\", \"bad/.venv/bin/python\", \"pip/.venv/bin/ruff\"]\n\
             cache = \"repository_shared\"\nrequired_for_hooks = false\n";
        let session_with = |broker: &mut crate::Broker, task: &str, root_marker: bool| {
            let open = broker.start_worktree(task, None).unwrap();
            let worktree = PathBuf::from(&open.worktree_path);
            std::fs::create_dir_all(worktree.join(".aethyme")).unwrap();
            std::fs::write(worktree.join(".aethyme/prepare.toml"), prepare).unwrap();
            // The top-level install, with pnpm's shim in its `.bin` (its
            // `.pnpm` store or `.modules.yaml` is what proves it).
            if root_marker {
                std::fs::create_dir_all(worktree.join("node_modules/.pnpm/dep@1/node_modules/dep"))
                    .unwrap();
            }
            std::fs::create_dir_all(worktree.join("node_modules/.bin")).unwrap();
            std::fs::write(worktree.join("node_modules/.bin/tsc"), "#!/bin/sh\n").unwrap();
            if root_marker {
                std::fs::write(
                    worktree.join("node_modules/.modules.yaml"),
                    "layoutVersion: 5\n",
                )
                .unwrap();
            }
            // A pnpm workspace member: links into the store and a shim.
            let member = worktree.join("apps/a/node_modules");
            std::fs::create_dir_all(member.join(".bin")).unwrap();
            std::os::unix::fs::symlink(
                "../../../node_modules/.pnpm/dep@1/node_modules/dep",
                member.join("dep"),
            )
            .unwrap();
            std::fs::write(
                member.join(".bin/tsc"),
                "#!/bin/sh\nexport NODE_PATH=\"/r/node_modules/.pnpm/dep@1/node_modules\"\n",
            )
            .unwrap();
            // A member holding a file of its own: not a proved member.
            std::fs::create_dir_all(worktree.join("apps/b/node_modules")).unwrap();
            std::fs::write(worktree.join("apps/b/node_modules/cache.js"), "x\n").unwrap();
            // A Python environment containing a declared output.
            std::fs::create_dir_all(worktree.join("tools/.venv/bin")).unwrap();
            std::fs::write(worktree.join("tools/.venv/pyvenv.cfg"), "home = /usr\n").unwrap();
            std::fs::write(worktree.join("tools/.venv/bin/tool"), "#!/bin/sh\n").unwrap();
            // One holding something besides the environment layout.
            std::fs::create_dir_all(worktree.join("bad/.venv/bin")).unwrap();
            std::fs::write(worktree.join("bad/.venv/pyvenv.cfg"), "home = /usr\n").unwrap();
            std::fs::write(worktree.join("bad/.venv/bin/tool"), "#!/bin/sh\n").unwrap();
            std::fs::write(worktree.join("bad/.venv/notes.txt"), "mine\n").unwrap();
            // An environment a step only installs into (its interpreter is
            // not a declared output): creation is not proved.
            std::fs::create_dir_all(worktree.join("pip/.venv/bin")).unwrap();
            std::fs::write(worktree.join("pip/.venv/pyvenv.cfg"), "home = /usr\n").unwrap();
            std::fs::write(worktree.join("pip/.venv/bin/ruff"), "#!/bin/sh\n").unwrap();
            broker
                .store()
                .connection()
                .execute(
                    "UPDATE sessions SET last_activity_at = ?1 WHERE id = ?2",
                    rusqlite::params![crate::clock::epoch_ms() - 5 * 3_600_000, open.id],
                )
                .unwrap();
            crate::worktree_status_activity::age_tree_for_test(
                &worktree,
                std::time::SystemTime::now() - Duration::from_secs(10 * 3_600),
            );
            let admin = PathBuf::from(git(&worktree, &["rev-parse", "--absolute-git-dir"]).trim());
            for name in ["index", "HEAD", "logs/HEAD"] {
                std::fs::File::options()
                    .write(true)
                    .open(admin.join(name))
                    .unwrap()
                    .set_modified(std::time::SystemTime::now() - Duration::from_secs(10 * 3_600))
                    .unwrap();
            }
            (open, worktree)
        };
        let pass = |broker: &mut crate::Broker| {
            let far = Instant::now() + Duration::from_secs(600);
            let mut run = broker
                .begin_checkout_retirement_run(far)
                .unwrap()
                .expect("open paths resolve");
            broker.strip_idle_open_checkouts(&mut run, far, 100)
        };

        let (open, worktree) = session_with(&mut broker, "venv and members", true);
        let report = pass(&mut broker);

        assert_eq!(report.strip.checkouts_stripped, 1, "{report:#?}");
        assert!(!worktree.join("node_modules").exists(), "{report:#?}");
        assert!(
            !worktree.join("apps/a/node_modules").exists(),
            "{report:#?}"
        );
        assert!(!worktree.join("tools/.venv").exists(), "{report:#?}");
        assert!(worktree.join("apps/b/node_modules/cache.js").exists());
        assert!(worktree.join("bad/.venv/notes.txt").exists());
        assert!(worktree.join("pip/.venv/bin/ruff").exists());
        assert_eq!(
            report
                .strip
                .refused
                .get("environment_root_creation_unproven"),
            Some(&1),
            "{report:#?}"
        );
        assert_eq!(
            report.strip.refused.get("witness_missing"),
            Some(&1),
            "{report:#?}"
        );
        assert_eq!(
            report.strip.refused.get("unexpected_content"),
            Some(&1),
            "{report:#?}"
        );
        let kinds = &report.by_kind;
        assert_eq!(kinds["node_modules"].removed, 1, "{kinds:?}");
        assert_eq!(kinds["node_modules_member"].removed, 1, "{kinds:?}");
        assert_eq!(kinds["node_modules_member"].kept, 1, "{kinds:?}");
        assert_eq!(kinds["venv"].removed, 1, "{kinds:?}");
        assert_eq!(kinds["venv"].kept, 2, "{kinds:?}");
        // `submit prepare` sees the work to do: the declared file inside
        // the environment is missing and the strip marker stands.
        assert!(crate::preparation::stripped_since_prepared(
            broker.main_root(),
            open.id
        ));
        assert_ne!(
            broker.preparation_status(open.id).unwrap().state,
            crate::PreparationState::Current
        );

        // The top-level `node_modules` cannot be proved: its members stay.
        let (_other, kept) = session_with(&mut broker, "root kept", false);
        let report = pass(&mut broker);
        assert!(kept.join("node_modules").exists(), "{report:#?}");
        assert!(
            std::fs::symlink_metadata(kept.join("apps/a/node_modules/dep")).is_ok(),
            "{report:#?}"
        );
        assert_eq!(
            report.strip.refused.get("member_root_kept"),
            Some(&2),
            "{report:#?}"
        );
        assert!(!kept.join("tools/.venv").exists(), "{report:#?}");

        // The top-level `node_modules` proves but its move fails: members
        // proved alongside it stay with it.
        let (_third, failed) = session_with(&mut broker, "root move fails", true);
        super::super::strip::FAIL_MOVE_FOR_TEST
            .with(|cell| *cell.borrow_mut() = Some("node_modules".into()));
        let report = pass(&mut broker);
        super::super::strip::FAIL_MOVE_FOR_TEST.with(|cell| *cell.borrow_mut() = None);
        assert!(failed.join("node_modules/.bin/tsc").exists(), "{report:#?}");
        assert!(
            std::fs::symlink_metadata(failed.join("apps/a/node_modules/dep")).is_ok(),
            "{report:#?}"
        );
        assert_eq!(
            report.strip.refused.get("move_failed"),
            Some(&1),
            "{report:#?}"
        );
        assert_eq!(
            report.strip.move_failed_causes.get("rename.denied"),
            Some(&1),
            "{report:#?}"
        );
        assert_eq!(
            report.strip.refused.get("member_root_kept"),
            Some(&2),
            "{report:#?}"
        );
        crate::session_holder::set_process_use_snapshot_for_tests(None);
    }

    /// A compare-and-set update that loses every try names itself
    /// `cas_exhausted`, and a refused write `store_error`; a free key
    /// updates.
    #[test]
    fn a_meta_update_names_why_it_failed() {
        let (_owner, _storage, broker) = fixture();
        let store = broker.store_ref();
        let key = "test.contended";
        store.meta_set(key, "0").unwrap();
        let mut tries = 0_u32;
        let lost = update_store_meta_json_classified(store, key, |value: &mut u32| {
            // Another writer gets in on every try, between read and write.
            tries += 1;
            store.meta_set(key, &(tries + 100).to_string()).unwrap();
            *value += 1;
        });
        assert_eq!(tries, 32);
        let lost = lost.unwrap_err();
        assert!(matches!(lost, MetaUpdateFailure::CasExhausted(_)), "{lost}");
        assert_eq!(lost.cause(), "cas_exhausted");
        assert_eq!(MetaUpdateFailure::Store("x".into()).cause(), "store_error");
        update_store_meta_json_classified(store, key, |value: &mut u32| *value += 1).unwrap();
        assert_eq!(store.meta_get(key).unwrap().as_deref(), Some("133"));
    }

    /// A member kept as `witness_missing` under the earlier rules is looked
    /// at again once the rules version moved, even though the session is
    /// recorded as handled and the root `node_modules` is gone by then.
    #[test]
    fn a_rules_bump_reexamines_members_kept_under_the_old_rule() {
        let (_owner, _storage, mut broker) = fixture();
        exclude_node_modules(&broker);
        crate::session_holder::set_process_use_snapshot_for_tests(Some(
            crate::reclaim::OpenFileSnapshot::Complete(Vec::new()),
        ));
        let open = broker.start_worktree("rules bump", None).unwrap();
        let worktree = PathBuf::from(&open.worktree_path);
        std::fs::create_dir_all(worktree.join(".aethyme")).unwrap();
        std::fs::write(
            worktree.join(".aethyme/prepare.toml"),
            "schema_version = 1\n\n[[steps]]\nname = \"js\"\ncommand = [\"sh\", \"-c\", \"true\"]\n\
             inputs = [\"lock.file\"]\noutputs = [\"node_modules/\"]\ncache = \"repository_shared\"\n\
             required_for_hooks = false\n",
        )
        .unwrap();
        std::fs::create_dir_all(worktree.join("node_modules/.pnpm/dep@1/node_modules/dep"))
            .unwrap();
        std::fs::write(
            worktree.join("node_modules/.modules.yaml"),
            "layoutVersion: 5\n",
        )
        .unwrap();
        let member = worktree.join("apps/a/node_modules");
        std::fs::create_dir_all(member.join(".bin")).unwrap();
        std::os::unix::fs::symlink(
            "../../../node_modules/.pnpm/dep@1/node_modules/dep",
            member.join("dep"),
        )
        .unwrap();
        std::fs::write(
            member.join(".bin/tsx"),
            "#!/bin/sh\nexport NODE_PATH=\"/r/node_modules/.pnpm/dep@1/node_modules\"\n",
        )
        .unwrap();
        // Something the proof does not allow keeps the member.
        std::fs::create_dir_all(member.join(".unknown")).unwrap();
        let activity = crate::clock::epoch_ms() - 5 * 3_600_000;
        let age = |broker: &mut crate::Broker| {
            broker
                .store()
                .connection()
                .execute(
                    "UPDATE sessions SET last_activity_at = ?1 WHERE id = ?2",
                    rusqlite::params![activity, open.id],
                )
                .unwrap();
            crate::worktree_status_activity::age_tree_for_test(
                &worktree,
                std::time::SystemTime::now() - Duration::from_secs(10 * 3_600),
            );
            let admin = PathBuf::from(git(&worktree, &["rev-parse", "--absolute-git-dir"]).trim());
            for name in ["index", "HEAD", "logs/HEAD"] {
                std::fs::File::options()
                    .write(true)
                    .open(admin.join(name))
                    .unwrap()
                    .set_modified(std::time::SystemTime::now() - Duration::from_secs(10 * 3_600))
                    .unwrap();
            }
        };
        let pass = |broker: &mut crate::Broker| {
            let far = Instant::now() + Duration::from_secs(600);
            let mut run = broker
                .begin_checkout_retirement_run(far)
                .unwrap()
                .expect("open paths resolve");
            broker.strip_idle_open_checkouts(&mut run, far, 100)
        };
        age(&mut broker);
        let report = pass(&mut broker);
        assert!(!worktree.join("node_modules").exists(), "{report:#?}");
        assert!(member.join("dep").symlink_metadata().is_ok(), "{report:#?}");

        // The member now fits the rules, but the session is handled.
        std::fs::remove_dir(member.join(".unknown")).unwrap();
        age(&mut broker);
        let report = pass(&mut broker);
        assert!(member.join("dep").symlink_metadata().is_ok(), "{report:#?}");

        // The rules version moved: the session is examined once more.
        broker
            .update_meta_json(
                super::super::strip_idle::IDLE_STRIP_RULES_KEY,
                |rules: &mut u32| {
                    *rules = 3;
                },
            )
            .unwrap();
        age(&mut broker);
        let report = pass(&mut broker);
        assert!(!member.exists(), "{report:#?}");
        crate::session_holder::set_process_use_snapshot_for_tests(None);
    }

    /// End to end with steps that really create their outputs: after an
    /// idle strip removed the top-level `node_modules`, a pnpm member and a
    /// Python environment whose interpreter a step declares,
    /// `submit prepare` recreates all three and reads current again.
    #[test]
    fn submit_prepare_after_an_idle_strip_recreates_what_was_removed() {
        let (_owner, storage, mut broker) = fixture();
        std::fs::write(
            broker.main_root().join(".git/info/exclude"),
            "node_modules/\n.venv/\n",
        )
        .unwrap();
        crate::session_holder::set_process_use_snapshot_for_tests(Some(
            crate::reclaim::OpenFileSnapshot::Complete(Vec::new()),
        ));
        let open = broker.start_worktree("prepare restores", None).unwrap();
        let worktree = PathBuf::from(&open.worktree_path);
        std::fs::create_dir_all(worktree.join(".aethyme")).unwrap();
        std::fs::write(
            worktree.join(".aethyme/prepare.toml"),
            "schema_version = 1\n\
             [[steps]]\nname = \"js\"\n\
             command = [\"/bin/sh\", \"-c\", \"mkdir -p node_modules/.pnpm/d@1/node_modules/d node_modules/.bin apps/a/node_modules && touch node_modules/.modules.yaml && ln -sfn ../../../node_modules/.pnpm/d@1/node_modules/d apps/a/node_modules/d\"]\n\
             outputs = [\"node_modules/\"]\nrequired_for_hooks = false\n\
             [[steps]]\nname = \"py\"\n\
             command = [\"/bin/sh\", \"-c\", \"mkdir -p tools/.venv/bin && echo 'home = /usr' > tools/.venv/pyvenv.cfg && touch tools/.venv/bin/python\"]\n\
             outputs = [\"tools/.venv/bin/python\"]\nrequired_for_hooks = false\n",
        )
        .unwrap();
        let config = crate::preparation::load_config(&worktree).unwrap().unwrap();
        let policy = crate::broker::gate_trust::GatePolicy::from_parts(&[], Some(&config));
        crate::broker::gate_trust::record_trust_for_host_state(
            broker.main_root(),
            &storage.options().host_state_dir.unwrap(),
            &[policy.policy_sha256.as_str()],
            "idle strip prepare fixture",
        )
        .unwrap();
        broker
            .prepare_session(open.id, false, Duration::ZERO)
            .expect("the first preparation runs");
        assert!(worktree.join("tools/.venv/bin/python").is_file());

        // Idle for hours, nobody in it.
        broker
            .store()
            .connection()
            .execute(
                "UPDATE sessions SET last_activity_at = ?1 WHERE id = ?2",
                rusqlite::params![crate::clock::epoch_ms() - 5 * 3_600_000, open.id],
            )
            .unwrap();
        let old = std::time::SystemTime::now() - Duration::from_secs(10 * 3_600);
        crate::worktree_status_activity::age_tree_for_test(&worktree, old);
        let admin = PathBuf::from(git(&worktree, &["rev-parse", "--absolute-git-dir"]).trim());
        for name in ["index", "HEAD", "logs/HEAD"] {
            std::fs::File::options()
                .write(true)
                .open(admin.join(name))
                .unwrap()
                .set_modified(old)
                .unwrap();
        }
        let far = Instant::now() + Duration::from_secs(600);
        let mut run = broker
            .begin_checkout_retirement_run(far)
            .unwrap()
            .expect("open paths resolve");
        let report = broker.strip_idle_open_checkouts(&mut run, far, 100);
        assert_eq!(report.strip.checkouts_stripped, 1, "{report:#?}");
        assert!(!worktree.join("node_modules").exists(), "{report:#?}");
        assert!(
            !worktree.join("apps/a/node_modules").exists(),
            "{report:#?}"
        );
        assert!(!worktree.join("tools/.venv").exists(), "{report:#?}");
        assert_ne!(
            broker.preparation_status(open.id).unwrap().state,
            crate::PreparationState::Current
        );

        broker
            .prepare_session(open.id, false, Duration::ZERO)
            .expect("one command prepares again");
        assert!(worktree.join("node_modules/.modules.yaml").is_file());
        assert!(
            std::fs::symlink_metadata(worktree.join("apps/a/node_modules/d")).is_ok(),
            "the member comes back with the root install"
        );
        assert!(worktree.join("tools/.venv/pyvenv.cfg").is_file());
        assert_eq!(
            broker.preparation_status(open.id).unwrap().state,
            crate::PreparationState::Current
        );
        crate::session_holder::set_process_use_snapshot_for_tests(None);
    }

    /// An open session idle past `idle_strip_after_hours` with no process in
    /// its checkout has its regenerable directories stripped once, its
    /// preparation marked stale and one note left; it is not stripped again
    /// until new activity, a process inside keeps it, and `0` turns it off.
    #[test]
    fn an_idle_open_session_is_stripped_once_per_stretch_of_inactivity() {
        let (_owner, _storage, mut broker) = fixture();
        exclude_node_modules(&broker);
        std::fs::write(
            broker.main_root().join(".git/info/exclude"),
            "node_modules/\ntarget/\n",
        )
        .unwrap();
        let open = broker.start_worktree("idle open session", None).unwrap();
        let worktree = PathBuf::from(&open.worktree_path);
        // A repository that declares its preparation (one command rebuilds).
        std::fs::create_dir_all(worktree.join(".aethyme")).unwrap();
        std::fs::write(
            worktree.join(".aethyme/prepare.toml"),
            "schema_version = 1\n\n[[steps]]\nname = \"deps\"\ncommand = [\"sh\", \"-c\", \"true\"]\n\
             inputs = [\"lock.file\"]\noutputs = [\"node_modules/\"]\ncache = \"repository_shared\"\n\
             required_for_hooks = false\n",
        )
        .unwrap();
        let populate = |worktree: &Path| {
            std::fs::create_dir_all(worktree.join("node_modules/dep")).unwrap();
            std::fs::write(worktree.join("node_modules/dep/index.js"), "x\n").unwrap();
            std::fs::write(
                worktree.join("node_modules/.modules.yaml"),
                "layoutVersion: 5\n",
            )
            .unwrap();
        };
        populate(&worktree);
        let idle_since = |broker: &mut crate::Broker, hours: i64, offset_ms: i64| {
            broker
                .store()
                .connection()
                .execute(
                    "UPDATE sessions SET last_activity_at = ?1 WHERE id = ?2",
                    rusqlite::params![
                        crate::clock::epoch_ms() - hours * 3_600_000 - offset_ms,
                        open.id
                    ],
                )
                .unwrap();
        };
        // Nobody touched the checkout's files for hours (the moves and the
        // notice themselves update the checkout directory's time).
        let age_files = |worktree: &Path| {
            let old = std::time::SystemTime::now() - Duration::from_secs(10 * 3_600);
            let admin = PathBuf::from(git(worktree, &["rev-parse", "--absolute-git-dir"]).trim());
            let mut paths = vec![
                admin.join("index"),
                admin.join("HEAD"),
                admin.join("logs/HEAD"),
                worktree.to_path_buf(),
                worktree.join("node_modules"),
                worktree.join("node_modules/.modules.yaml"),
            ];
            for name in git(worktree, &["ls-tree", "-d", "--name-only", "HEAD"]).lines() {
                paths.push(worktree.join(name));
            }
            for path in paths.iter().filter(|path| path.exists()) {
                std::fs::File::open(path)
                    .unwrap()
                    .set_modified(old)
                    .unwrap();
            }
        };
        let pass_with = |broker: &mut crate::Broker, age: bool, stale_snapshot: bool| {
            if age {
                age_files(&worktree);
            }
            let far = Instant::now() + Duration::from_secs(600);
            let mut run = broker
                .begin_checkout_retirement_run(far)
                .unwrap()
                .expect("open paths resolve");
            if stale_snapshot {
                run.process_use().unwrap();
                run.age_process_use_for_test(Duration::from_secs(600));
            }
            broker.strip_idle_open_checkouts(&mut run, far, 100)
        };
        let pass = |broker: &mut crate::Broker| pass_with(broker, true, false);

        // Not idle long enough.
        idle_since(&mut broker, 1, 0);
        assert_eq!(pass(&mut broker).strip.checkouts_stripped, 0);
        assert!(worktree.join("node_modules").exists());

        // A process inside keeps it.
        idle_since(&mut broker, 5, 0);
        crate::session_holder::set_process_use_snapshot_for_tests(Some(
            crate::reclaim::OpenFileSnapshot::Complete(vec![crate::reclaim::OpenFileUse {
                pid: std::process::id(),
                command: "node".into(),
                descriptor: "cwd".into(),
                file_type: Some("DIR".into()),
                path: std::fs::canonicalize(&worktree).unwrap(),
            }]),
        ));
        let kept = pass(&mut broker);
        assert_eq!(
            kept.strip.refused.get("process_using_checkout"),
            Some(&1),
            "{kept:#?}"
        );
        assert!(worktree.join("node_modules").exists());
        crate::session_holder::set_process_use_snapshot_for_tests(Some(
            crate::reclaim::OpenFileSnapshot::Complete(Vec::new()),
        ));

        // Idle by session activity, but `HEAD` was just rewritten (a
        // checkout by an agent working by absolute paths): not idle. A
        // commit's reflog is covered in strip_idle's own tests with real Git.
        let head =
            PathBuf::from(git(&worktree, &["rev-parse", "--absolute-git-dir"]).trim()).join("HEAD");
        age_files(&worktree);
        std::fs::File::open(&head)
            .unwrap()
            .set_modified(std::time::SystemTime::now())
            .unwrap();
        let recent = pass_with(&mut broker, false, false);
        assert_eq!(recent.kept_recent_files, 1, "{recent:#?}");
        assert_eq!(
            recent.strip.refused.get("recent_file_activity"),
            Some(&1),
            "{recent:#?}"
        );
        assert!(worktree.join("node_modules").exists());
        // The refusal is remembered for a while; new session activity
        // arms the next checks.
        idle_since(&mut broker, 5, 1);

        // A preparation running (its shared lock on the checkout): skipped,
        // not remembered as handled.
        {
            let crate::file_lock::artifact_use::ArtifactUseScopeAdmission::Admitted(_preparing) =
                crate::file_lock::artifact_use::begin_artifact_use_scope(
                    broker.main_root(),
                    &worktree,
                )
                .unwrap()
            else {
                panic!("artifact-use scope admitted");
            };
            let busy = pass(&mut broker);
            assert_eq!(
                busy.strip.refused.get("checkout_busy"),
                Some(&1),
                "{busy:#?}"
            );
            assert!(worktree.join("node_modules").exists());
        }

        // A marker whose producer still runs keeps the checkout as
        // `checkout_marker_live`; one left by a producer that is gone (a
        // killed guarded command) does not keep it: the strip below goes
        // through with it still in place.
        let mut running = {
            use std::os::unix::process::CommandExt;
            std::process::Command::new("sleep")
                .arg("30")
                .process_group(0)
                .spawn()
                .unwrap()
        };
        let running_pid = i32::try_from(running.id()).unwrap();
        let live = crate::file_lock::artifact_use::write_running_marker_for_test(
            broker.main_root(),
            &worktree,
            "live-producer",
            Some(
                crate::file_lock::artifact_use::ProcessStartIdentity::capture(
                    running_pid,
                    running_pid,
                )
                .unwrap(),
            ),
        )
        .unwrap();
        let kept = pass(&mut broker);
        running.kill().unwrap();
        running.wait().unwrap();
        assert_eq!(
            kept.strip.refused.get("checkout_marker_live"),
            Some(&1),
            "{kept:#?}"
        );
        assert!(worktree.join("node_modules").exists());
        std::fs::remove_file(&live).unwrap();
        {
            use std::os::unix::process::CommandExt;
            let mut child = std::process::Command::new("sleep")
                .arg("30")
                .process_group(0)
                .spawn()
                .unwrap();
            let pid = i32::try_from(child.id()).unwrap();
            let identity =
                crate::file_lock::artifact_use::ProcessStartIdentity::capture(pid, pid).unwrap();
            child.kill().unwrap();
            child.wait().unwrap();
            let deadline = Instant::now() + Duration::from_secs(5);
            while !crate::gates::gate_process_group_absent(pid) && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(20));
            }
            crate::file_lock::artifact_use::write_running_marker_for_test(
                broker.main_root(),
                &worktree,
                "exited-producer",
                Some(identity),
            )
            .unwrap();
        }

        // The run's observation is minutes old: a fresh one is taken under
        // the claim, and a process it sees keeps the checkout.
        crate::session_holder::queue_process_use_snapshots_for_tests(
            vec![
                crate::reclaim::OpenFileSnapshot::Complete(Vec::new()),
                crate::reclaim::OpenFileSnapshot::Complete(vec![crate::reclaim::OpenFileUse {
                    pid: std::process::id(),
                    command: "node".into(),
                    descriptor: "cwd".into(),
                    file_type: Some("DIR".into()),
                    path: std::fs::canonicalize(&worktree).unwrap(),
                }]),
            ],
            false,
        );
        let fresh = pass_with(&mut broker, true, true);
        assert_eq!(
            fresh.strip.refused.get("process_using_checkout"),
            Some(&1),
            "{fresh:#?}"
        );
        assert!(worktree.join("node_modules").exists());

        // A catalogued directory no step declares (`target`) is kept.
        std::fs::create_dir_all(worktree.join("target/debug")).unwrap();
        std::fs::write(
            worktree.join("target/CACHEDIR.TAG"),
            "Signature: 8a477f597d28d172789f06886806bc55\n",
        )
        .unwrap();

        let stripped = pass(&mut broker);

        assert_eq!(stripped.strip.checkouts_stripped, 1, "{stripped:#?}");
        assert_eq!(stripped.noted, 1, "{stripped:#?}");
        assert!(!worktree.join("node_modules").exists());
        assert_eq!(stripped.kept_not_declared, 1, "{stripped:#?}");
        assert!(
            worktree.join("target/CACHEDIR.TAG").exists(),
            "not a declared output: kept"
        );
        assert!(worktree.join("base.txt").exists(), "tracked content stays");
        assert!(
            broker
                .main_root()
                .join(format!(
                    ".aethyme/run/preparation/session-{}.stripped",
                    open.id
                ))
                .exists(),
            "its preparation reads stale"
        );
        let notes = broker.store_ref().unread_automation_notes(open.id).unwrap();
        assert!(
            notes
                .iter()
                .any(|note| note.message.contains("submit prepare")),
            "{notes:?}"
        );
        // The loud signal: the notice agents read first, outside Git's view,
        // and the same next action from the broker.
        let notice = worktree.join(crate::merge::ACTION_REQUIRED_RELPATH);
        let text = std::fs::read_to_string(&notice).unwrap();
        assert!(text.contains("node_modules"), "{text}");
        assert!(
            text.contains(&format!(
                "aethyme broker submit prepare --session {}",
                open.id
            )),
            "{text}"
        );
        assert!(
            git(&worktree, &["status", "--porcelain"]).trim().is_empty(),
            "the notice never shows in git status"
        );
        let blocker = broker
            .session_action_required_blocker(open.id)
            .unwrap()
            .expect("the notice is a blocker");
        assert_eq!(
            blocker.clear,
            format!("aethyme broker submit prepare --session {}", open.id)
        );
        assert_eq!(blocker.scope, crate::BlockerScope::Session);
        // Without the notice (it could not be written: another notice, a
        // tracked or unignored path) the session still gets the blocker and
        // the status advice, both naming the command.
        let saved = std::fs::read(&notice).unwrap();
        std::fs::remove_file(&notice).unwrap();
        let blocker = broker
            .session_action_required_blocker(open.id)
            .unwrap()
            .expect("stripped and not prepared is a blocker without the notice");
        assert_eq!(blocker.scope, crate::BlockerScope::Session);
        assert_eq!(
            blocker.clear,
            format!("aethyme broker submit prepare --session {}", open.id)
        );
        let advice = broker
            .session_status_advice(open.id, crate::clock::epoch_ms())
            .unwrap();
        assert!(
            advice.iter().any(|row| row.id == "idle_strip_prepare"
                && row.commands
                    == vec![format!(
                        "aethyme broker submit prepare --session {}",
                        open.id
                    )]),
            "{advice:?}"
        );
        std::fs::write(&notice, saved).unwrap();
        // Prepared again (a newer preparation record): the notice clears.
        let record = broker
            .main_root()
            .join(format!(".aethyme/run/preparation/session-{}.json", open.id));
        std::fs::write(&record, "{}").unwrap();
        std::fs::File::options()
            .write(true)
            .open(&record)
            .unwrap()
            .set_modified(std::time::SystemTime::now() + Duration::from_secs(5))
            .unwrap();
        assert!(
            broker
                .session_action_required_blocker(open.id)
                .unwrap()
                .is_none()
        );
        assert!(!notice.exists(), "the notice clears once prepared again");

        // Re-prepared while still idle, with no new activity: not again.
        populate(&worktree);
        let again = pass(&mut broker);
        assert_eq!(again.strip.checkouts_stripped, 0, "{again:#?}");
        assert_eq!(again.skipped_handled, 1, "{again:#?}");
        assert!(worktree.join("node_modules").exists());

        // A memo written under older coverage rules is set aside: the
        // session is examined once more (and stripped again), then
        // remembered under the current rules.
        broker
            .update_meta_json(
                super::super::strip_idle::IDLE_STRIP_RULES_KEY,
                |stored: &mut u32| *stored = super::super::strip_idle::IDLE_STRIP_RULES - 1,
            )
            .unwrap();
        let reexamined = pass(&mut broker);
        assert_eq!(reexamined.skipped_handled, 0, "{reexamined:#?}");
        assert_eq!(reexamined.strip.checkouts_stripped, 1, "{reexamined:#?}");
        assert_eq!(
            broker.meta_json::<u32>(super::super::strip_idle::IDLE_STRIP_RULES_KEY),
            super::super::strip_idle::IDLE_STRIP_RULES
        );
        populate(&worktree);
        let remembered = pass(&mut broker);
        assert_eq!(remembered.skipped_handled, 1, "{remembered:#?}");

        // New activity, then idle again: armed again.
        idle_since(&mut broker, 5, 1_000);
        assert_eq!(pass(&mut broker).strip.checkouts_stripped, 1);

        // `0` turns it off.
        populate(&worktree);
        idle_since(&mut broker, 5, 2_000);
        std::fs::write(
            broker.main_root().join(".aethyme/config.toml"),
            "[cleanup]\nidle_strip_after_hours = 0\n",
        )
        .unwrap();
        assert_eq!(pass(&mut broker).strip.checkouts_examined, 0);
        assert!(worktree.join("node_modules").exists());
    }

    /// Destination denials back off per repository: the first is retried
    /// by the next run, then archives wait 10 minutes, doubling to 6 hours;
    /// the keep is never remembered and `archive_failed` still is.
    #[test]
    fn archive_destination_denials_back_off_and_are_not_remembered() {
        let now = 1_800_000_000_000_i64;
        let first = super::ArchiveDenialBackoff::default().after_denial(now);
        assert_eq!(first.consecutive, 1);
        assert!(!first.waiting(now), "the first denial is retried next run");
        let second = first.after_denial(now);
        assert!(second.waiting(now + 9 * 60_000));
        assert!(!second.waiting(now + 10 * 60_000));
        let third = second.after_denial(now);
        assert_eq!(third.until_ms, now + 20 * 60_000);
        let mut many = third;
        for _ in 0..40 {
            many = many.after_denial(now);
        }
        assert_eq!(many.until_ms, now + 6 * 3_600_000, "capped");
        assert!(!remembered_keep("archive_environment_denied"));
        assert!(remembered_keep("archive_failed"));
        assert_eq!(
            kept_counter("archive_environment_denied"),
            "checkout_retirement_kept_archive_environment_denied"
        );
    }

    /// A file of the checkout the archive cannot read is the checkout's
    /// fault: its archive fails as a remembered keep, never as an
    /// environment denial, and the next checkout that needs an archive is
    /// still archived in the same run.
    #[test]
    #[ignore = "exercises the archive or plan path that retirement no longer takes; phase 5 deletes or rewrites it"]
    fn an_unreadable_checkout_file_is_an_archive_failure_not_a_denial() {
        use std::os::unix::fs::PermissionsExt;
        let (_owner, _storage, mut broker) = fixture();
        let mut unreadable = PathBuf::new();
        let (first, first_worktree) = closed(&mut broker, "unreadable", |worktree| {
            unreadable = worktree.join("locked-notes.txt");
            std::fs::write(&unreadable, "untracked, unreadable\n").unwrap();
            std::fs::set_permissions(&unreadable, std::fs::Permissions::from_mode(0o000)).unwrap();
        });
        if std::fs::read(&unreadable).is_ok() {
            // A privileged runner reads it regardless; nothing to show.
            return;
        }
        let (second, second_worktree) = closed(&mut broker, "readable", |worktree| {
            std::fs::write(worktree.join("notes.txt"), "untracked notes\n").unwrap();
        });

        let report = run(&mut broker);
        std::fs::set_permissions(&unreadable, std::fs::Permissions::from_mode(0o600)).ok();

        assert!(
            !report.kept.contains_key("archive_environment_denied"),
            "{report:#?}"
        );
        assert_eq!(broker.archive_denial_backoff().consecutive, 0);
        let keeps: std::collections::BTreeMap<String, RetireKeep> =
            broker.meta_json("checkout_retirement.keeps");
        let keep = keeps
            .get(&first.id.to_string())
            .unwrap_or_else(|| panic!("the failure is remembered: {report:#?}"));
        assert!(
            matches!(keep.reason.as_str(), "archive_failed" | "plan_refused"),
            "{keep:?}"
        );
        assert!(first_worktree.exists());
        assert_eq!(report.retired_archived, 1, "{report:#?}");
        assert!(retired_away(&second_worktree));
        assert!(is_cleaned(&broker, second.id));
    }

    /// Expiring retired-commit pins runs at most every half hour (it used
    /// its whole 20 s budget on every run), and a closed backlog of 50 or
    /// more checkouts gives the closed lap a 45 s floor instead of 20 s.
    #[test]
    fn pin_expiry_is_paced_and_a_closed_backlog_widens_the_lap() {
        let now = 1_800_000_000_000_i64;
        assert!(super::retire_pin_prune_due(None, now));
        assert!(!super::retire_pin_prune_due(Some(now - 60_000), now));
        assert!(super::retire_pin_prune_due(
            Some(now - super::RETIRE_PIN_PRUNE_INTERVAL_MS),
            now
        ));
        assert!(
            super::retire_pin_prune_due(Some(now + 60_000), now),
            "clock went back"
        );
        assert_eq!(super::closed_lap_floor(0), super::RETIRE_LAP_MIN_SHARE);
        assert_eq!(super::closed_lap_floor(49), super::RETIRE_LAP_MIN_SHARE);
        assert_eq!(
            super::closed_lap_floor(313),
            super::RETIRE_LAP_BACKLOG_MIN_SHARE
        );
    }

    /// A second retirement run within the interval does not expire pins
    /// again.
    #[test]
    fn a_second_run_within_the_interval_skips_pin_expiry() {
        let (_owner, _storage, mut broker) = fixture();
        let _first = run(&mut broker);
        let stamped = broker
            .store_ref()
            .meta_get(super::CHECKOUT_RETIREMENT_PINS_PRUNED_AT_KEY)
            .unwrap()
            .expect("the first run expired pins and stamped it");
        let _second = run(&mut broker);
        assert_eq!(
            broker
                .store_ref()
                .meta_get(super::CHECKOUT_RETIREMENT_PINS_PRUNED_AT_KEY)
                .unwrap()
                .as_deref(),
            Some(stamped.as_str()),
            "not expired again within the interval"
        );
    }

    /// A refusal that lasts (here: the checkout is gone) is remembered with
    /// the session's activity, and the session is not examined again until
    /// the backoff ends or its activity moves, so it cannot hold the head of
    /// the oldest-first order. Mutations caught: not remembering the refusal,
    /// ignoring the activity, never expiring the backoff.
    #[test]
    fn a_lasting_idle_refusal_is_not_examined_again_until_its_backoff_ends() {
        use super::super::strip_idle::{IDLE_STRIP_REFUSED_KEY, IdleStripReport};
        let (_owner, _storage, mut broker) = fixture();
        let open = broker
            .start_worktree("vanished idle session", None)
            .unwrap();
        let set_activity = |broker: &mut crate::Broker, hours: i64| {
            broker
                .store()
                .connection()
                .execute(
                    "UPDATE sessions SET last_activity_at = ?1 WHERE id = ?2",
                    rusqlite::params![crate::clock::epoch_ms() - hours * 3_600_000, open.id],
                )
                .unwrap();
        };
        set_activity(&mut broker, 5);
        std::fs::remove_dir_all(&open.worktree_path).unwrap();
        let pass = |broker: &mut crate::Broker| -> IdleStripReport {
            let far = Instant::now() + Duration::from_secs(600);
            let mut run = broker
                .begin_checkout_retirement_run(far)
                .unwrap()
                .expect("open paths resolve");
            broker.strip_idle_open_checkouts(&mut run, far, 100)
        };

        let first = pass(&mut broker);
        assert_eq!(
            first.strip.refused.get("checkout_missing"),
            Some(&1),
            "{first:#?}"
        );
        assert_eq!(first.skipped_backoff, 0);
        let second = pass(&mut broker);
        assert_eq!(second.skipped_backoff, 1, "{second:#?}");
        assert!(second.strip.refused.is_empty(), "{second:#?}");
        assert_eq!(second.idle_backlog, 0, "{second:#?}");

        // New activity (still idle for the threshold) arms it again.
        set_activity(&mut broker, 6);
        let moved = pass(&mut broker);
        assert_eq!(
            moved.strip.refused.get("checkout_missing"),
            Some(&1),
            "{moved:#?}"
        );

        // The backoff ends after its interval.
        broker
            .update_meta_json(
                IDLE_STRIP_REFUSED_KEY,
                |stored: &mut std::collections::BTreeMap<i64, (i64, i64)>| {
                    for (_, at) in stored.values_mut() {
                        *at -= 3 * 3_600_000;
                    }
                },
            )
            .unwrap();
        let later = pass(&mut broker);
        assert_eq!(
            later.strip.refused.get("checkout_missing"),
            Some(&1),
            "{later:#?}"
        );
    }

    /// An idle session with a declared `node_modules`, every file aged
    /// beyond the idle window.
    fn aged_idle_session_with_node_modules(
        broker: &mut crate::Broker,
        task: &str,
    ) -> (i64, PathBuf, PathBuf) {
        let open = broker.start_worktree(task, None).unwrap();
        let worktree = PathBuf::from(&open.worktree_path);
        std::fs::create_dir_all(worktree.join(".aethyme")).unwrap();
        std::fs::write(
            worktree.join(".aethyme/prepare.toml"),
            "schema_version = 1\n\n[[steps]]\nname = \"deps\"\ncommand = [\"sh\", \"-c\", \"true\"]\n\
             inputs = [\"lock.file\"]\noutputs = [\"node_modules/\"]\ncache = \"repository_shared\"\n\
             required_for_hooks = false\n",
        )
        .unwrap();
        std::fs::create_dir_all(worktree.join("node_modules/dep")).unwrap();
        std::fs::write(worktree.join("node_modules/dep/index.js"), "x\n").unwrap();
        std::fs::write(
            worktree.join("node_modules/.modules.yaml"),
            "layoutVersion: 5\n",
        )
        .unwrap();
        broker
            .store()
            .connection()
            .execute(
                "UPDATE sessions SET last_activity_at = ?1 WHERE id = ?2",
                rusqlite::params![crate::clock::epoch_ms() - 5 * 3_600_000, open.id],
            )
            .unwrap();
        let old = std::time::SystemTime::now() - Duration::from_secs(10 * 3_600);
        crate::worktree_status_activity::age_tree_for_test(&worktree, old);
        let admin = PathBuf::from(git(&worktree, &["rev-parse", "--absolute-git-dir"]).trim());
        for name in ["index", "HEAD", "logs/HEAD"] {
            std::fs::File::options()
                .write(true)
                .open(admin.join(name))
                .unwrap()
                .set_modified(old)
                .unwrap();
        }
        (open.id, worktree, admin)
    }

    /// A fresh Git index alone (a plain `git status` by an editor refreshes
    /// it) is not activity: the session is stripped. With a freshly modified
    /// tracked file it is kept as `recent_file_activity`, backs off for 30
    /// minutes (not the 2 hours of the lasting refusals), lapses when the
    /// backoff ends or the session's activity moves, and the kept checkout's
    /// bytes are measured for the estimate. Mutations caught: the index
    /// counting as activity, no backoff for the refusal, the 2-hour backoff,
    /// ignoring the activity key, not measuring a kept checkout.
    #[test]
    fn a_fresh_index_alone_does_not_keep_an_idle_session_and_file_activity_backs_off() {
        use super::super::strip_idle::{IDLE_STRIP_REFUSED_KEY, IdleStripReport};
        let (_owner, _storage, mut broker) = fixture();
        exclude_node_modules(&broker);
        crate::session_holder::set_process_use_snapshot_for_tests(Some(
            crate::reclaim::OpenFileSnapshot::Complete(Vec::new()),
        ));
        let pass = |broker: &mut crate::Broker| -> IdleStripReport {
            let far = Instant::now() + Duration::from_secs(600);
            let mut run = broker
                .begin_checkout_retirement_run(far)
                .unwrap()
                .expect("open paths resolve");
            broker.strip_idle_open_checkouts(&mut run, far, 100)
        };

        // Only the index is fresh.
        let (_id, stat_refreshed, admin) =
            aged_idle_session_with_node_modules(&mut broker, "index stat refresh");
        std::fs::File::options()
            .write(true)
            .open(admin.join("index"))
            .unwrap()
            .set_modified(std::time::SystemTime::now())
            .unwrap();
        let report = pass(&mut broker);
        assert_eq!(report.strip.checkouts_stripped, 1, "{report:#?}");
        assert_eq!(report.kept_recent_files, 0, "{report:#?}");
        assert!(!stat_refreshed.join("node_modules").exists());

        // A tracked file modified a minute ago.
        let (id, edited, _admin) = aethyme_edited_session(&mut broker);
        let report = pass(&mut broker);
        assert_eq!(report.kept_recent_files, 1, "{report:#?}");
        assert_eq!(
            report.strip.refused.get("recent_file_activity"),
            Some(&1),
            "{report:#?}"
        );
        assert!(edited.join("node_modules/dep/index.js").exists());
        assert_eq!(report.kept_sampled, 1, "{report:#?}");
        assert!(
            report.samples.get(&id).is_some_and(|bytes| *bytes > 0),
            "{report:#?}"
        );

        // Within its 30 minutes it is not examined again.
        let again = pass(&mut broker);
        assert_eq!(again.skipped_backoff, 1, "{again:#?}");
        assert_eq!(again.kept_recent_files, 0, "{again:#?}");
        let shift = |broker: &mut crate::Broker, minutes: i64| {
            broker
                .update_meta_json(
                    IDLE_STRIP_REFUSED_KEY,
                    |stored: &mut std::collections::BTreeMap<i64, (i64, i64)>| {
                        for (_, at) in stored.values_mut() {
                            *at -= minutes * 60_000;
                        }
                    },
                )
                .unwrap();
        };
        shift(&mut broker, 20);
        assert_eq!(pass(&mut broker).skipped_backoff, 1);
        // It lapses after 30 minutes in all.
        shift(&mut broker, 15);
        let lapsed = pass(&mut broker);
        assert_eq!(lapsed.skipped_backoff, 0, "{lapsed:#?}");
        assert_eq!(lapsed.kept_recent_files, 1, "{lapsed:#?}");

        // And when the session's activity moves, at once.
        assert_eq!(pass(&mut broker).skipped_backoff, 1);
        broker
            .store()
            .connection()
            .execute(
                "UPDATE sessions SET last_activity_at = ?1 WHERE id = ?2",
                rusqlite::params![crate::clock::epoch_ms() - 6 * 3_600_000, id],
            )
            .unwrap();
        let moved = pass(&mut broker);
        assert_eq!(moved.skipped_backoff, 0, "{moved:#?}");
        assert_eq!(moved.kept_recent_files, 1, "{moved:#?}");

        // A dependency directory installed just now (gitignored, so the
        // changed-file probe never sees it) keeps the session even though
        // everything else is old; an old one with a fresh index (above) did
        // not.
        let (_id, installing, _admin) =
            aged_idle_session_with_node_modules(&mut broker, "fresh install");
        set_file_mtime(
            &installing.join("node_modules/.modules.yaml"),
            std::time::SystemTime::now(),
        );
        let installed = pass(&mut broker);
        assert_eq!(
            installed.strip.refused.get("recent_file_activity"),
            Some(&1),
            "{installed:#?}"
        );
        assert!(installing.join("node_modules/dep/index.js").exists());
        crate::session_holder::set_process_use_snapshot_for_tests(None);
    }

    fn set_file_mtime(path: &Path, when: std::time::SystemTime) {
        std::fs::File::open(path)
            .unwrap()
            .set_modified(when)
            .unwrap();
    }

    /// An aged idle session whose first tracked file was modified just now.
    fn aethyme_edited_session(broker: &mut crate::Broker) -> (i64, PathBuf, PathBuf) {
        let (id, worktree, admin) =
            aged_idle_session_with_node_modules(broker, "tracked file edited");
        let tracked = git(&worktree, &["ls-files"]);
        let tracked = tracked.lines().next().expect("a tracked file").to_owned();
        std::fs::write(worktree.join(&tracked), "edited just now\n").unwrap();
        (id, worktree, admin)
    }

    /// A session idle past the artifact max age ignores a guarded command's
    /// stale receipt, but a command that is in fact running still holds the
    /// checkout's artifact-use lock: the strip refuses as `checkout_busy`
    /// and removes nothing. Mutation caught: letting the ignored receipt
    /// skip the lock.
    #[test]
    fn a_live_guarded_command_with_an_old_receipt_still_refuses_as_checkout_busy() {
        let (_owner, _storage, mut broker) = fixture();
        exclude_node_modules(&broker);
        crate::session_holder::set_process_use_snapshot_for_tests(Some(
            crate::reclaim::OpenFileSnapshot::Complete(Vec::new()),
        ));
        let open = broker
            .start_worktree("old receipt, live command", None)
            .unwrap();
        let worktree = PathBuf::from(&open.worktree_path);
        std::fs::create_dir_all(worktree.join(".aethyme")).unwrap();
        std::fs::write(
            worktree.join(".aethyme/prepare.toml"),
            "schema_version = 1\n\n[[steps]]\nname = \"deps\"\ncommand = [\"sh\", \"-c\", \"true\"]\n\
             inputs = [\"lock.file\"]\noutputs = [\"node_modules/\"]\ncache = \"repository_shared\"\n\
             required_for_hooks = false\n",
        )
        .unwrap();
        std::fs::create_dir_all(worktree.join("node_modules/dep")).unwrap();
        std::fs::write(worktree.join("node_modules/dep/index.js"), "x\n").unwrap();
        std::fs::write(
            worktree.join("node_modules/.modules.yaml"),
            "layoutVersion: 5\n",
        )
        .unwrap();
        let receipt = broker.store().begin_guarded_exec_receipt(open.id).unwrap();
        broker
            .store()
            .mark_guarded_exec_running(open.id, &receipt)
            .unwrap();
        let now = crate::clock::epoch_ms();
        let long_ago = now - 48 * 3_600_000;
        broker
            .store()
            .connection()
            .execute(
                "UPDATE guarded_exec_receipts SET created_at_ms = ?1, updated_at_ms = ?1 \
                 WHERE receipt_id = ?2",
                rusqlite::params![long_ago, receipt],
            )
            .unwrap();
        broker
            .store()
            .connection()
            .execute(
                "UPDATE sessions SET last_activity_at = ?1 WHERE id = ?2",
                rusqlite::params![long_ago, open.id],
            )
            .unwrap();
        let old = std::time::SystemTime::now() - Duration::from_secs(40 * 3_600);
        crate::worktree_status_activity::age_tree_for_test(&worktree, old);
        let admin = PathBuf::from(git(&worktree, &["rev-parse", "--absolute-git-dir"]).trim());
        for name in ["index", "HEAD", "logs/HEAD"] {
            std::fs::File::options()
                .write(true)
                .open(admin.join(name))
                .unwrap()
                .set_modified(old)
                .unwrap();
        }
        let crate::file_lock::artifact_use::ArtifactUseScopeAdmission::Admitted(_running) =
            crate::file_lock::artifact_use::begin_artifact_use_scope(broker.main_root(), &worktree)
                .unwrap()
        else {
            panic!("artifact-use scope admitted");
        };
        let far = Instant::now() + Duration::from_secs(600);
        let mut run = broker
            .begin_checkout_retirement_run(far)
            .unwrap()
            .expect("open paths resolve");
        let report = broker.strip_idle_open_checkouts(&mut run, far, 100);
        assert_eq!(
            report.strip.refused.get("checkout_busy"),
            Some(&1),
            "{report:#?}"
        );
        assert_eq!(
            report.strip.refused.get("operation_unresolved"),
            None,
            "{report:#?}"
        );
        assert!(worktree.join("node_modules").exists());
        crate::session_holder::set_process_use_snapshot_for_tests(None);
    }

    /// Overwrite the remembered keep of `session` as an earlier binary (or
    /// the current one) would have recorded it for its checkout as it is.
    fn plant_keep(
        broker: &crate::Broker,
        session: &crate::Session,
        reason: &str,
        version: u32,
        at_ms: i64,
        attempts: u32,
    ) {
        let key = super::checkout_keep_key(Path::new(&session.worktree_path)).unwrap();
        let reason = reason.to_string();
        broker
            .update_meta_json(
                super::CHECKOUT_RETIREMENT_KEEPS_KEY,
                |keeps: &mut std::collections::BTreeMap<i64, super::RetireKeep>| {
                    keeps.insert(
                        session.id,
                        super::RetireKeep {
                            key: key.clone(),
                            reason: reason.clone(),
                            at_ms,
                            attempts,
                            out_of_time: false,
                            detail: Some(
                                "artifact-use markers are unresolved (--force does not override this)"
                                    .into(),
                            ),
                            version,
                        },
                    );
                },
            )
            .unwrap();
    }

    /// A keep recorded before phase 2 (no version) or for a reason the
    /// decision no longer produces is discarded, not replayed: the checkout
    /// is judged afresh by the current decision and goes, whatever its
    /// attempts and however fresh the record.
    #[test]
    fn a_keep_of_an_older_decision_is_discarded_and_the_checkout_judged_afresh() {
        let (_owner, _storage, mut broker) = fixture();
        let (old, old_worktree) = closed(&mut broker, "old version", |_| {});
        let (obsolete, obsolete_worktree) = closed(&mut broker, "obsolete reason", |_| {});
        let now = crate::clock::epoch_ms();
        // No version at all (a record of 0.8.216 and before), and the exact
        // text the owner saw on Mockup.
        plant_keep(&broker, &old, "archive_cleanup_failed", 0, now, 7);
        // The current version cannot rescue an obsolete reason.
        plant_keep(
            &broker,
            &obsolete,
            "plan_refused",
            super::KEEP_DECISION_VERSION,
            now,
            3,
        );
        assert!(
            broker.checkout_retirement_keeps().is_empty(),
            "neither shows in `gc plan` nor owns the checkout"
        );
        assert!(broker.checkout_retirement_keep_report().is_empty());
        assert!(!broker.checkout_retirement_owns(old.id));
        let recorder = crate::phase_telemetry::Recorder::default();

        let report = {
            let _installed = crate::phase_telemetry::install(recorder.clone());
            run(&mut broker)
        };

        assert_eq!(report.keep_memo_skips, 0, "{report:#?}");
        assert_eq!(report.retired_clean, 2, "{report:#?}");
        assert!(retired_away(&old_worktree) && retired_away(&obsolete_worktree));
        let counts = recorder.totals().1;
        assert_eq!(
            counts
                .get("checkout_retirement_keep_discarded_obsolete")
                .copied(),
            Some(2),
            "{counts:?}"
        );
        // The stored record is gone too, not merely hidden.
        let stored: std::collections::BTreeMap<i64, super::RetireKeep> =
            broker.meta_json(super::CHECKOUT_RETIREMENT_KEEPS_KEY);
        assert!(stored.is_empty(), "{stored:?}");
    }

    /// A keep of the current decision still holds its checkout until the
    /// back-off ends, and is judged again after it.
    #[test]
    fn a_current_keep_is_honoured_with_its_backoff() {
        let (_owner, _storage, mut broker) = fixture();
        let (session, worktree) = closed(&mut broker, "current keep", |_| {});
        let now = crate::clock::epoch_ms();
        plant_keep(
            &broker,
            &session,
            "snapshot_failed",
            super::KEEP_DECISION_VERSION,
            now,
            1,
        );
        let recorder = crate::phase_telemetry::Recorder::default();

        let held = {
            let _installed = crate::phase_telemetry::install(recorder.clone());
            run(&mut broker)
        };

        assert_eq!(held.keep_memo_skips, 1, "{held:#?}");
        assert_eq!(held.examined, 0, "{held:#?}");
        assert!(worktree.exists());
        assert!(broker.checkout_retirement_keeps().contains_key(&session.id));
        assert_eq!(
            recorder
                .totals()
                .1
                .get("checkout_retirement_keep_discarded_obsolete"),
            None
        );

        // The first back-off (an hour) has passed: judged again, and gone.
        plant_keep(
            &broker,
            &session,
            "snapshot_failed",
            super::KEEP_DECISION_VERSION,
            now - 2 * 3_600_000,
            1,
        );
        let again = run(&mut broker);
        assert_eq!(again.keep_memo_skips, 0, "{again:#?}");
        assert_eq!(again.retired_clean, 1, "{again:#?}");
        assert!(retired_away(&worktree));
    }

    /// Every keep the lane records carries the decision version; a record
    /// without the field reads as version 0, and an orphan keep (still
    /// produced by the live path) stands.
    #[test]
    fn a_recorded_keep_carries_the_version_and_a_record_without_one_reads_as_old() {
        let (_owner, _storage, mut broker) = fixture();
        let (session, _worktree) = closed(&mut broker, "versioned", |_| {});
        broker.remember_keep(&session, "snapshot_failed", None);
        assert_eq!(
            broker.checkout_retirement_keeps()[&session.id].version,
            super::KEEP_DECISION_VERSION
        );
        let unversioned: super::RetireKeep =
            serde_json::from_str(r#"{"key":"k","reason":"changed_stash","at_ms":1,"attempts":2}"#)
                .unwrap();
        assert_eq!(unversioned.version, 0);
        assert!(!super::keep_is_current(&unversioned));
        let orphan = super::RetireKeep {
            reason: "orphan_cleanup_refused".into(),
            version: super::KEEP_DECISION_VERSION,
            ..unversioned
        };
        assert!(super::keep_is_current(&orphan));
    }
}
