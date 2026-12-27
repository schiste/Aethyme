//! Cache-lane, throttle and retry delays of the worker.

use super::*;

/// One cache pass of the detached worker holds the GC lock at most this
/// long. Paced removal made a single pass run for minutes, and every other
/// GC-lock user (checkout removal, a post-close wake, `start` at the checkout
/// limit) was locked out for all of it.
pub(in super::super) const ARTIFACT_WORKER_CACHE_PASS_SLICE: Duration = Duration::from_secs(30);

/// Between cache passes the worker sleeps this long with the GC lock
/// released, longer than the poll interval of a waiter such as `start` at
/// the checkout limit, so the waiter can take the lock.
pub(in super::super) const ARTIFACT_WORKER_GC_LOCK_YIELD: Duration = Duration::from_millis(500);

/// Under checkout capacity pressure the worker gives closed-checkout removal
/// a slice of up to this length, pacer waits included, before its cache work
/// and between cache passes, within the run's capacity allowance. A slice
/// ends as soon as a pass selects nothing, so only a slice that keeps
/// removing uses it all. It was 20 seconds, which one removal's pacer wait
/// (about 22 s for a 22,000-entry checkout) used up, so every slice removed
/// exactly one checkout.
pub(in super::super) const ARTIFACT_WORKER_CAPACITY_REMOVAL_SLICE: Duration =
    Duration::from_secs(120);

/// The budget of one removal pass inside a slice. Selection honors it and
/// revalidation checks it between its steps (a checkout that cannot be
/// revalidated in time is deferred). Not bounded by it: a revalidation step
/// already running (lease and gate checks, the cleanliness walk) and Git's
/// removal of the one checkout the pass started. Between passes the lock is
/// free.
pub(in super::super) const ARTIFACT_WORKER_CAPACITY_REMOVAL_PASS_BUDGET: Duration =
    Duration::from_secs(20);

/// Passes that remove nothing (the selected checkout was kept or deferred
/// at the last step) one slice may run before it stops.
pub(in super::super) const ARTIFACT_WORKER_CAPACITY_KEPT_ONLY_PASSES: usize = 4;

/// After a slice the pacer stopped because memory pressure outlasted its
/// pause budget: no capacity slice for the rest of this worker run or the
/// next ten minutes. Load never forces this back-off.
pub(in super::super) const ARTIFACT_WORKER_CAPACITY_REMOVAL_PRESSURE_RETRY_MS: i64 = 10 * 60_000;

/// Removals one slice makes once a pre-pass check found load (or Linux I/O
/// pressure) still elevated after its bounded wait: the slice proceeds,
/// throttled, and the next one runs at the normal cadence, no sooner than
/// [`ARTIFACT_WORKER_LOAD_THROTTLE_GAP_MS`].
pub(in super::super) const ARTIFACT_WORKER_LOAD_THROTTLED_REMOVALS: usize = 1;

/// After a slice that ran no pass because its bounded load wait left too
/// little of its budget: load alone never backs off longer than this.
pub(in super::super) const ARTIFACT_WORKER_LOAD_BLOCKED_RETRY_MS: i64 = 60_000;

/// The shortest wait before the next slice after one that stopped
/// `load_throttled`. Under capacity pressure a slice that removed one
/// checkout otherwise clears its retry, and broker opens start the next
/// worker run as soon as the last exits, so on a machine whose load stays
/// above the threshold removal ran with no gap for as long as the
/// repository stayed at its limit. Thirty seconds is one cache pass
/// (`ARTIFACT_WORKER_CACHE_PASS_SLICE`), the gap a slice between full cache
/// passes already gets, and half the steady minute, so pressure still
/// removes about twice as fast as steady removal under the same load. A
/// steady slice keeps its minute; without load nothing changes.
pub(in super::super) const ARTIFACT_WORKER_LOAD_THROTTLE_GAP_MS: i64 = 30_000;

/// The shortest wait before the next slice after one that stopped
/// `memory_warning_throttled`: memory at the warning level allows one
/// checkout removal per slice and then a long gap, four times the load gap.
/// Critical memory pressure is the hard stop
/// ([`ARTIFACT_WORKER_CAPACITY_REMOVAL_PRESSURE_RETRY_MS`]).
pub(in super::super) const ARTIFACT_WORKER_MEMORY_WARNING_THROTTLE_GAP_MS: i64 = 120_000;

/// When the cache lane is due, capacity slices leave it at least this much
/// of every worker run: three 30-second cache passes.
pub(in super::super) const ARTIFACT_WORKER_CACHE_LANE_MIN: Duration = Duration::from_secs(90);

/// A removal slice shorter than this would only select; skip it.
pub(in super::super) const ARTIFACT_WORKER_CAPACITY_REMOVAL_MIN_SLICE: Duration =
    Duration::from_secs(5);

/// After a removal slice that removed nothing, capacity pressure alone does
/// not wake or occupy the worker again for this long.
pub(in super::super) const ARTIFACT_WORKER_CAPACITY_REMOVAL_RETRY_MS: i64 = 10 * 60_000;

/// After a slice that found the GC lock held before removing anything.
pub(in super::super) const ARTIFACT_WORKER_CAPACITY_REMOVAL_LOCK_BUSY_RETRY_MS: i64 = 60_000;

/// After a slice that made progress (the path index or the closed-checkout
/// cursor moved) but ran out of time before the lap ended: the rest of the
/// lap has not been judged, so it is not "nothing removable" yet.
pub(in super::super) const ARTIFACT_WORKER_CAPACITY_REMOVAL_LAP_RETRY_MS: i64 = 60_000;

/// After a slice that removed nothing but moved the lap forward without
/// ending it. The next cache-pass slice of the same worker run (about 30 s
/// later) continues the lap instead of skipping it for a minute.
pub(in super::super) const ARTIFACT_WORKER_CAPACITY_REMOVAL_LAP_PROGRESS_RETRY_MS: i64 = 20_000;
