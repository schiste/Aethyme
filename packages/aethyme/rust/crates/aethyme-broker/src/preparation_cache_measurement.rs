//! Background full measurement of a repository's shared preparation cache.
//!
//! `submit prepare` measures the shared store against `[shared_cache]
//! max_bytes` while it holds the cache lease, and that inventory stops at a
//! time or entry limit. When it stops with the bytes it saw still within
//! budget it is inconclusive and the store is kept. A store too large to
//! inventory within those limits, whose first part happens to be under
//! budget, was therefore never measured at all: it stayed inconclusive for
//! ever and could grow past its budget without rotating, with a status notice
//! as the only signal.
//!
//! This module closes that gap without touching the foreground limits:
//!
//! - **Queue.** The first inconclusive check queues a full measurement of that
//!   cache root (one durable request per repository, coalesced). The first,
//!   not the third: the foreground check repeats at most hourly, so waiting
//!   for the notice threshold would leave an unknown store growing for hours,
//!   and the measurement costs nothing on the `submit prepare` path. The
//!   notice keeps its threshold as the escalation for when the background
//!   measurement itself cannot finish.
//! - **Measure.** The detached `gc` artifact worker runs it after its own
//!   lanes and after releasing the repository worker lock, at background CPU
//!   and I/O priority, one at a time per host (a host-wide advisory lock
//!   beside the deleter lock; without a host state directory the walk is
//!   skipped, never run unserialised), paced by the unattended pacer: a scan
//!   rate limit, memory pressure stops it, load throttles it. The request is
//!   marked running for the walk's duration (with the walker's pid), so no
//!   second worker starts it and nothing overwrites it; a marker older than
//!   the walk deadline plus slack, or whose process is gone, is taken over.
//!   The walk is the same streaming, descriptor-relative, no-follow walk the
//!   foreground uses (memory bounded by the directory depth), with no entry
//!   limit, a deadline, and an early stop once the bytes it has seen pass the
//!   budget plus [`BACKGROUND_MARGIN_PERCENT`].
//! - **No lease.** The cache lease makes the foreground inventory exact and
//!   keeps rotation and recovery away from running steps. The measurement
//!   holds no lease, so it never makes a `prepare` wait. Entries that vanish
//!   or are replaced while it walks are skipped and counted (a running step
//!   may be writing the store), and a step that unpacks into the store can
//!   make it count transient or renamed bytes, so its total is an estimate.
//!   Three guards keep an estimate from rotating a healthy store: over budget
//!   means over the budget plus a margin; a rotation needs two consecutive
//!   over-budget walks of the same store (the second queued after a short
//!   delay; a within-budget, in-margin or interrupted walk in between resets
//!   the count); and a rotation or root change during a walk is caught by
//!   comparing the root's and the store's identity before and after, which
//!   discards the walk. A walk that skipped entries or overlapped a running
//!   `prepare` is marked `concurrent_activity`. The rotation itself still
//!   runs in the foreground, under the lease, through the existing journalled
//!   path and its identity proofs.
//! - **Use.** The next foreground budget check that finds a result bound to
//!   the same root and store identity, within the trust the result was given,
//!   decides from it instead of running its own inventory: a confirmed over
//!   budget rotates, within budget is conclusive. Trust scales with headroom:
//!   the time until the budget at the growth rate between the last two
//!   results, clamped to 1 to 24 hours, or by the share of the budget used
//!   when there is one result. A used result queues its refresh only in the
//!   last quarter of that trust.
//! - **Restart, not resume.** An interrupted walk is restarted from scratch
//!   after a back-off (doubling for repeated refused walks of the same store,
//!   up to a day). A walk that reached its deadline found no answer in 30
//!   minutes and a second one rarely does: the store then waits 6 hours, and
//!   a day after each further deadline. That wait is kept in a record of its
//!   own per cache root, bound to the store's identity, so nothing that drops,
//!   replaces or coalesces the request shortens it. Directory order is not stable across
//!   opens and the tree changes between runs, so a resumed partial sum would
//!   add up two different snapshots.
//!
//! The walk holds open directory descriptors on the cache volume while it
//! runs, so an external volume cannot be ejected until it ends (at most the
//! deadline). Killing the worker is safe: the request stays durable and the
//! running marker is taken over once its process is gone. No broker signal
//! asks gc workers to stop, and nothing waits for them to exit.
//!
//! The records live in the repository's broker metadata (never under
//! `.aethyme/`, which the cleanliness gates watch) and carry no path: the
//! cache root is named by a digest, its identity by a digest of the
//! volume-aware directory identity.

use super::{
    PreparationError, SHARED_CACHE_BUDGET_CHECK_INTERVAL_MS, SharedCacheInventory,
    SharedCacheInventoryInconclusive, now_ms, rotation_debt,
};
use crate::gc::unattended_pacing;
use crate::{Broker, BrokerOpError};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::path::Path;
use std::time::{Duration, Instant};

#[path = "preparation_cache_measurement/budget_check.rs"]
mod budget_check;
#[path = "preparation_cache_measurement/deadline_wait.rs"]
mod deadline_wait;
#[path = "preparation_cache_measurement/deadline_wait_store.rs"]
mod deadline_wait_store;
#[path = "preparation_cache_measurement/freshness.rs"]
mod freshness;
#[path = "preparation_cache_measurement/host_slot.rs"]
mod host_slot;
#[path = "preparation_cache_measurement/interruption_reason.rs"]
mod interruption_reason;
#[path = "preparation_cache_measurement/lane.rs"]
mod lane;
#[path = "preparation_cache_measurement/lane_pass.rs"]
mod lane_pass;
#[path = "preparation_cache_measurement/queries.rs"]
mod queries;
#[path = "preparation_cache_measurement/queue.rs"]
mod queue;
#[path = "preparation_cache_measurement/records.rs"]
mod records;
#[path = "preparation_cache_measurement/request_state.rs"]
mod request_state;
#[path = "preparation_cache_measurement/status.rs"]
mod status;
#[path = "preparation_cache_measurement/store_identity.rs"]
mod store_identity;
#[path = "preparation_cache_measurement/trust.rs"]
mod trust;
#[path = "preparation_cache_measurement/walk.rs"]
mod walk;

use deadline_wait::deadline_wait_key;
use deadline_wait::deadline_wait_ms;
use host_slot::acquire_host_measurement_slot;
use host_slot::prepare_holds_cache;
pub(crate) use host_slot::retry_delay_ms;
use request_state::still_waiting;
pub(crate) use store_identity::cache_root_key;
pub(crate) use store_identity::identity_digest;
pub(super) use store_identity::inventory_for_current_store;
use store_identity::parse;
pub(crate) use trust::over_budget_threshold;
use trust::trust_for;
#[cfg(any(target_os = "linux", target_os = "macos"))]
use walk::measure_store;
#[cfg(any(target_os = "linux", target_os = "macos"))]
use walk::thread_cpu_time;

/// Broker metadata key of the pending measurement request (JSON, or `null`).
pub(crate) const REQUEST_KEY: &str = "preparation.shared_cache_measurement.request";

/// Broker metadata key of the last completed measurement (JSON, or `null`).
pub(crate) const RESULT_KEY: &str = "preparation.shared_cache_measurement.result";

/// Broker metadata key prefix of the wait after a deadline (JSON, or `null`),
/// suffixed with the cache root's key like the budget-check stamp: a
/// repository can have a store under more than one root.
const DEADLINE_WAIT_KEY_PREFIX: &str = "preparation.shared_cache_measurement.deadline_wait.";

pub(crate) const REQUEST_SCHEMA: &str = "aethyme.preparation-cache-measurement-request/v1";

pub(crate) const RESULT_SCHEMA: &str = "aethyme.preparation-cache-measurement/v1";

/// Shortest and longest trust a result gets. The shortest is the
/// budget-check interval, the trust a foreground measurement gets.
pub(crate) const MIN_TRUST_MS: i64 = SHARED_CACHE_BUDGET_CHECK_INTERVAL_MS;

pub(crate) const MAX_TRUST_MS: i64 = 24 * 60 * 60 * 1000;

/// Trust by share of the budget when no growth rate is known yet.
const TRUST_AT_HALF_MS: i64 = MAX_TRUST_MS;

const TRUST_AT_80_PERCENT_MS: i64 = 6 * 60 * 60 * 1000;

/// Background over budget means over the budget plus this many percent. A
/// lease-free walk can count bytes a running step is unpacking or renaming;
/// "within budget" still means at or under the budget itself, and a result
/// between the two decides nothing.
pub(crate) const BACKGROUND_MARGIN_PERCENT: u64 = 5;

/// Consecutive over-budget walks of one store needed before a rotation.
pub(crate) const OVER_BUDGET_CONFIRMATIONS: u32 = 2;

/// Delay before the confirming walk: long enough for a running step's
/// download or unpack to finish, short enough to rotate the same hour.
pub(crate) const CONFIRMATION_DELAY_MS: i64 = 2 * 60_000;

/// Back-off after an interrupted walk before a worker restarts it; repeated
/// refused walks of one store double it up to a day.
pub(crate) const RETRY_AFTER_INTERRUPTION_MS: i64 = 10 * 60_000;

pub(crate) const MAX_RETRY_AFTER_MS: i64 = 24 * 60 * 60 * 1000;

/// How far the clock may step back before a fresh longest wait reads as one
/// written under a clock far ahead.
const CLOCK_STEP_SLACK_MS: i64 = 10 * 60 * 1000;

/// Wait after the first walk of a store that reached its deadline; after each
/// further one without an answer in between it is [`MAX_RETRY_AFTER_MS`].
pub(crate) const RETRY_AFTER_DEADLINE_MS: i64 = 6 * 60 * 60 * 1000;

/// Back-off when another repository's measurement holds the host slot.
pub(crate) const RETRY_AFTER_HOST_BUSY_MS: i64 = 60_000;

/// Wall-clock backstop for one walk. At the scan rate limit it covers
/// 18 million entries; a store that takes longer is reported, not guessed.
pub(crate) const MAX_WALK_DURATION: Duration = Duration::from_secs(30 * 60);

/// A running marker older than the deadline plus this slack is stale.
pub(crate) const RUNNING_STALE_SLACK_MS: i64 = 10 * 60_000;

/// Scan rate limit for the walk, in entries a second. Ten times the
/// unattended unlink default (1,000/s): a metadata read writes nothing, wakes
/// no file-event or indexing daemon and dirties no memory, but each entry
/// still pulls a vnode and inode into the kernel caches, which this bounds.
/// A 5-million-entry store takes about 8.5 minutes, inside the deadline.
pub(crate) const SCAN_ENTRIES_PER_SECOND: u32 = 10_000;

/// Entries between two pacer checks (rate, memory, load).
pub(crate) const PACING_BATCH_ENTRIES: u64 = 4096;

/// Host-wide advisory lock: one measurement per machine at a time.
pub(crate) const HOST_LOCK_FILE: &str = "preparation-cache-measurement.lock";

const ROTATION_PROBE_MAX_ENTRIES: usize = 4096;

const ROTATION_PROBE_BUDGET: Duration = Duration::from_secs(2);

const CAS_ATTEMPTS: usize = 8;

/// Why a background measurement stopped without an answer.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum MeasurementInterruptionReason {
    /// Memory pressure outlasted the pacer's pause budget.
    MemoryPressure,
    /// The walk reached [`MAX_WALK_DURATION`].
    Deadline,
    /// The cache root or the store was rotated, replaced or remounted.
    RootChanged,
    /// A rotation is unfinished: the next `prepare` recovers it first.
    RotationPending,
    /// The cache root could not be identified or validated.
    RootUnavailable,
    /// The walk refused the tree (special file, filesystem crossing, I/O).
    ScanRefused,
}

/// What an interrupted walk had seen when it stopped.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SharedCacheMeasurementInterruption {
    pub reason: MeasurementInterruptionReason,
    /// The walk's own refusal reason; never a path.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    pub at_ms: i64,
    pub attempt: u64,
    pub entries: u64,
    pub bytes: u64,
    pub duration_ms: u64,
    pub pacer_memory_pause_ms: u64,
    pub pacer_load_pause_ms: u64,
}

/// A queued background measurement of one repository's shared store.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SharedCacheMeasurementRequest {
    pub schema: String,
    /// Repository identity: the store's directory name under the cache root.
    pub repository: String,
    /// Digest naming the cache root, as in the budget-check stamp key.
    pub cache_root_key: String,
    /// Digest of the cache root's directory identity when queued.
    #[serde(default)]
    pub root_identity: Option<String>,
    pub budget_bytes: u64,
    /// The foreground outcome that queued it (`inconclusive_time_limit`,
    /// `inconclusive_entry_limit`), `refresh`, or `confirm_over_budget`.
    pub reason: String,
    pub queued_at_ms: i64,
    /// How many checks asked for it while it was pending.
    #[serde(default)]
    pub times_queued: u64,
    /// Walks started for it; more than one means it was restarted.
    #[serde(default)]
    pub attempts: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retry_after_ms: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_interruption: Option<SharedCacheMeasurementInterruption>,
    /// Set while a worker walks for this request: no other worker starts it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub running_since_ms: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub running_pid: Option<u32>,
    /// Consecutive deadline or refused walks of `failure_store_identity`.
    #[serde(default)]
    pub consecutive_failures: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failure_store_identity: Option<String>,
    /// Deadlines of the store before this request, which inherited their
    /// wait: no answer is expected soon. Kept out of `consecutive_failures`,
    /// which sets the back-off of this request's own interruptions.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub unanswered_deadlines: u32,
}

fn is_zero(count: &u32) -> bool {
    *count == 0
}

/// A request older than this is not expected to answer a budget check.
pub(crate) const PENDING_TRUST_MAX_AGE_MS: i64 = 3 * 60 * 60 * 1000;

/// A back-off ending later than this is not expected to answer one either.
pub(crate) const PENDING_TRUST_MAX_RETRY_MS: i64 = 15 * 60_000;

/// The wait after walks of one store reached their deadline. Kept apart from
/// the request, which a rotation recovery, a changed root or another root's
/// request drops or replaces: only another store identity, a completed
/// measurement of this store or a rotation of it by a `prepare` ends it. A
/// rotation that crash recovery finishes is seen as another store identity.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
struct DeadlineWait {
    repository: String,
    cache_root_key: String,
    store_identity: String,
    /// Deadlines of this store since its last completed measurement.
    consecutive: u32,
    until_ms: i64,
}

/// The answer a completed measurement gives.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum MeasurementOutcome {
    /// Complete, at or under the budget.
    WithinBudget,
    /// Over the budget plus the margin (`bytes` may be a lower bound).
    OverBudget,
    /// Over the budget but within the margin: decides nothing.
    WithinMargin,
}

fn default_trusted_for_ms() -> i64 {
    MIN_TRUST_MS
}

/// The last completed background measurement. Interrupted walks are kept in
/// the request's `last_interruption` and never replace this record.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SharedCacheMeasurement {
    pub schema: String,
    pub repository: String,
    pub cache_root_key: String,
    /// Digest of the cache root's directory identity while it was walked.
    #[serde(default)]
    pub root_identity: Option<String>,
    /// Digest of the store directory's identity; null when it was absent.
    #[serde(default)]
    pub store_identity: Option<String>,
    pub budget_bytes: u64,
    pub outcome: MeasurementOutcome,
    /// The walk reached the end of the store. False when it stopped early
    /// because the bytes it had seen passed the threshold (`bytes` is then a
    /// lower bound).
    pub complete: bool,
    pub bytes: u64,
    pub entries: u64,
    /// Entries skipped because they vanished or were replaced mid-walk.
    #[serde(default)]
    pub skipped_entries: u64,
    /// The walk skipped entries or overlapped a `prepare` holding the cache.
    #[serde(default)]
    pub concurrent_activity: bool,
    /// Consecutive over-budget walks of this store, this one included.
    #[serde(default)]
    pub over_budget_walks: u32,
    /// An over-budget result confirmed by enough consecutive walks: only
    /// then does a budget check rotate from it.
    #[serde(default)]
    pub over_budget_confirmed: bool,
    pub started_at_ms: i64,
    pub completed_at_ms: i64,
    pub duration_ms: u64,
    pub entries_per_second: u64,
    pub bytes_per_second: u64,
    pub pacer_memory_pause_ms: u64,
    pub pacer_load_pause_ms: u64,
    #[serde(default)]
    pub pacer_scan_limiter_sleep_ms: u64,
    pub attempt: u64,
    /// How long a budget check may decide from this record, and why.
    #[serde(default = "default_trusted_for_ms")]
    pub trusted_for_ms: i64,
    #[serde(default)]
    pub trust_reason: String,
    /// When a foreground budget check last decided from this record.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub used_at_ms: Option<i64>,
    #[serde(default)]
    pub times_used: u64,
}

/// `submit prepare status --json`: the repository's background measurement.
#[derive(Debug, Clone, Serialize)]
pub struct SharedCacheMeasurementStatus {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub request: Option<SharedCacheMeasurementRequest>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub result: Option<SharedCacheMeasurement>,
    /// Whether `result` is within its trust for the next budget check; root
    /// and store identity are checked then.
    pub result_fresh: bool,
    /// Whether a worker is walking for `request` now.
    pub running: bool,
}

/// The background measurement a budget check decided from.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct SharedCacheMeasurementUse {
    pub outcome: MeasurementOutcome,
    pub bytes: u64,
    pub entries: u64,
    pub complete: bool,
    pub completed_at_ms: i64,
    pub age_ms: i64,
}

/// The prepare report's `shared_cache_background_measurement`.
#[derive(Debug, Clone, Default, Serialize, PartialEq, Eq)]
pub struct SharedCacheBackgroundMeasurementReport {
    /// Present when this check's budget decision came from a background
    /// measurement instead of a foreground inventory.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub decided_by: Option<SharedCacheMeasurementUse>,
    /// Why this prepare queued a background measurement, if it did.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub queued: Option<String>,
}

/// What one worker pass of the measurement lane did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum MeasurementLaneOutcome {
    NotDue,
    /// Another worker is walking for the request; nothing was written.
    AlreadyRunning,
    HostBusy,
    /// No host state directory holds the measurement lock: skipped.
    HostLockUnavailable,
    Completed(SharedCacheMeasurement),
    Interrupted(SharedCacheMeasurementInterruption),
}

enum HostMeasurementSlot {
    Held(crate::file_lock::ExclusiveFileLock),
    /// No host state directory could hold the lock. The repository worker
    /// lock is already released when the walk would start, so nothing would
    /// serialise it: the lane skips the measurement instead.
    Unavailable,
    Busy,
}

#[derive(Debug)]
struct Interrupted {
    reason: MeasurementInterruptionReason,
    detail: Option<String>,
    entries: u64,
    bytes: u64,
    /// The store's identity when the walk began, for the failure back-off.
    store_identity: Option<String>,
}

#[derive(Debug)]
struct Measured {
    root_identity: Option<String>,
    store_identity: Option<String>,
    outcome: MeasurementOutcome,
    complete: bool,
    bytes: u64,
    entries: u64,
    skipped: u64,
    concurrent_activity: bool,
}

struct MeasureRequest<'a> {
    cache_root: &'a Path,
    binding_identity: Option<&'a [u8]>,
    expected_root_identity: Option<&'a str>,
    repository: &'a str,
    budget: u64,
    resource_db_path: Option<&'a Path>,
    max_elapsed: Duration,
    /// Called before each directory open; tests use it to change the tree.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    before_open: &'a mut dyn FnMut(super::SharedCacheScanOpenTarget),
}

#[cfg(all(test, any(target_os = "linux", target_os = "macos")))]
mod tests {
    use std::fs;
    use std::path::PathBuf;

    use super::*;
    use crate::broker::PreparationCacheRootBinding;
    use crate::gc::unattended_pacing::{
        FakeClock, PressureSample, Scripted, UnattendedPacer, UnattendedPacingScope, UnlinkRate,
    };
    use crate::preparation::{
        SHARED_CACHE_SCAN_MAX_DEPTH, SHARED_CACHE_SCAN_MAX_ENTRIES, SharedCacheBudget,
        SharedCacheBudgetRequest, SharedCacheRotationReason, SharedCacheScanConcurrency,
        SharedCacheScanLimits, SharedCacheScanOpenTarget, cache_activity,
        directory_inventory_fd_relative_walk, shared_cache_budget_checked_key,
        shared_cache_budget_with_background,
    };

    // Rotation recovery validates the store name as a repository digest.
    const REPOSITORY: &str = "abcdef0123456789abcdef0123456789abcdef0123456789abcdef0123456789";

    struct Fixture {
        repository: tempfile::TempDir,
        storage: crate::test_storage::TestStorage,
        broker: Broker,
        cache: tempfile::TempDir,
        cache_root: PathBuf,
        host: tempfile::TempDir,
    }

    impl Fixture {
        fn store(&self) -> PathBuf {
            self.cache_root.join(REPOSITORY)
        }

        fn bindings(&self) -> Vec<PreparationCacheRootBinding> {
            vec![PreparationCacheRootBinding {
                path: self.cache_root.clone(),
                identity: None,
                instance_nonce: None,
                root_guard: None,
            }]
        }

        fn db(&self) -> PathBuf {
            self.cache_root
                .with_file_name(".aethyme-test-host-resources.sqlite3")
        }

        /// A second broker handle on the same repository database, as
        /// another process (a prepare or a second worker) would have.
        fn other_broker(&self) -> Broker {
            self.storage.open(self.repository.path()).unwrap()
        }

        fn queue(&mut self, budget: u64) {
            let cache_root = self.cache_root.clone();
            let report = self
                .broker
                .follow_up_shared_cache_budget_check(
                    Some("inconclusive_time_limit"),
                    REPOSITORY,
                    &cache_root,
                    budget,
                    None,
                )
                .expect("an inconclusive check queues a measurement");
            assert_eq!(report.queued.as_deref(), Some("inconclusive_time_limit"));
        }

        fn run_lane(&mut self) -> MeasurementLaneOutcome {
            let bindings = self.bindings();
            let host = self.host.path().to_path_buf();
            self.broker
                .run_preparation_cache_measurement_lane_with(Some(&host), &bindings, None)
                .unwrap()
        }

        fn run_lane_hooked(
            &mut self,
            before_open: &mut dyn FnMut(SharedCacheScanOpenTarget),
        ) -> MeasurementLaneOutcome {
            let bindings = self.bindings();
            let host = self.host.path().to_path_buf();
            self.broker
                .run_preparation_cache_measurement_lane_hooked(
                    Some(&host),
                    &bindings,
                    None,
                    MAX_WALK_DURATION,
                    before_open,
                )
                .unwrap()
        }

        /// A walk with no time at all: it always reaches its deadline.
        fn reach_deadline(&mut self) -> SharedCacheMeasurementRequest {
            let bindings = self.bindings();
            let outcome = self.run_lane_on(&bindings, Duration::ZERO);
            assert_eq!(
                interrupted(outcome).reason,
                MeasurementInterruptionReason::Deadline
            );
            self.broker.shared_cache_measurement_request().unwrap()
        }

        fn run_lane_on(
            &mut self,
            bindings: &[PreparationCacheRootBinding],
            max_elapsed: Duration,
        ) -> MeasurementLaneOutcome {
            let host = self.host.path().to_path_buf();
            self.broker
                .run_preparation_cache_measurement_lane_hooked(
                    Some(&host),
                    bindings,
                    None,
                    max_elapsed,
                    &mut |_| {},
                )
                .unwrap()
        }

        fn deadline_wait(&self) -> Option<DeadlineWait> {
            self.broker
                .read_deadline_wait(&cache_root_key(&self.cache_root))
        }

        fn write_wait(&mut self, wait: &DeadlineWait) {
            self.broker
                .write_deadline_wait(&wait.cache_root_key, Some(wait));
        }

        fn pending(&self) -> bool {
            self.broker
                .shared_cache_measurement_pending(REPOSITORY, &self.cache_root, now_ms())
        }

        /// Let a deadline's wait elapse, as time passing would.
        fn expire_deadline_wait(&mut self) {
            let mut wait = self.deadline_wait().unwrap();
            wait.until_ms = 0;
            self.write_wait(&wait);
            self.expire_retry();
        }

        fn replace_store(&self) {
            fs::rename(self.store(), self.cache_root.join("retired")).unwrap();
            self.fill(3, 100);
        }

        fn write_request(&mut self, request: &SharedCacheMeasurementRequest) {
            let value = serde_json::to_string(&Some(request)).unwrap();
            self.broker.store().meta_set(REQUEST_KEY, &value).unwrap();
        }

        fn write_result(&mut self, result: &SharedCacheMeasurement) {
            let value = serde_json::to_string(result).unwrap();
            self.broker.store().meta_set(RESULT_KEY, &value).unwrap();
        }

        /// Let the request's back-off elapse, as time passing would.
        fn expire_retry(&mut self) {
            let mut request = self.broker.shared_cache_measurement_request().unwrap();
            request.retry_after_ms = Some(0);
            self.write_request(&request);
        }

        fn raw_request(&self) -> Option<String> {
            self.broker.store_ref().meta_get(REQUEST_KEY).unwrap()
        }

        fn budget_request<'a>(
            &'a self,
            budget: &'a SharedCacheBudget,
            resource_db_path: &'a Path,
        ) -> SharedCacheBudgetRequest<'a> {
            SharedCacheBudgetRequest {
                budget: Some(budget),
                cache_root: &self.cache_root,
                resource_db_path,
                repository: REPOSITORY,
                digest: "0123456789ab",
                expected_root_identity: None,
                root_binding: None,
            }
        }

        fn fill(&self, files: usize, file_bytes: usize) {
            let nested = self.store().join("nested");
            fs::create_dir_all(&nested).unwrap();
            for index in 0..files {
                fs::write(nested.join(format!("file-{index}")), vec![0_u8; file_bytes]).unwrap();
            }
        }

        fn empty_store(&self) {
            fs::remove_dir_all(self.store().join("nested")).unwrap();
            fs::create_dir(self.store().join("nested")).unwrap();
        }
    }

    fn fixture(files: usize, file_bytes: usize) -> Fixture {
        let repository = tempfile::tempdir().unwrap();
        for args in [
            vec!["init", "-q", "-b", "main"],
            vec!["config", "user.name", "Fixture"],
            vec!["config", "user.email", "fixture@example.invalid"],
            vec!["commit", "--allow-empty", "-qm", "fixture"],
        ] {
            assert!(
                std::process::Command::new("git")
                    .args(args)
                    .current_dir(repository.path())
                    .status()
                    .unwrap()
                    .success()
            );
        }
        let storage = crate::test_storage::TestStorage::new();
        let broker = storage.open(repository.path()).unwrap();
        let cache = tempfile::tempdir().unwrap();
        let cache_root = cache
            .path()
            .canonicalize()
            .unwrap()
            .join("preparation-cache");
        let fixture = Fixture {
            repository,
            storage,
            broker,
            cache,
            cache_root,
            host: tempfile::tempdir().unwrap(),
        };
        fixture.fill(files, file_bytes);
        fixture
    }

    fn pacer(samples: Vec<PressureSample>) -> UnattendedPacingScope {
        unattended_pacing::install(UnattendedPacer::new(
            UnlinkRate::Limited(1_000),
            Box::new(FakeClock::new()),
            Box::new(Scripted {
                samples,
                reads: Default::default(),
            }),
        ))
    }

    fn calm() -> PressureSample {
        PressureSample {
            memory_elevated: Some(false),
            memory_warning: None,
            load_elevated: Some(false),
        }
    }

    fn memory_pressure() -> PressureSample {
        PressureSample {
            memory_elevated: Some(true),
            memory_warning: None,
            load_elevated: Some(false),
        }
    }

    /// A foreground inventory with no time at all is always inconclusive, so
    /// any other outcome proves the decision came from the measurement.
    fn no_time() -> SharedCacheScanLimits {
        SharedCacheScanLimits {
            max_entries: SHARED_CACHE_SCAN_MAX_ENTRIES,
            max_depth: SHARED_CACHE_SCAN_MAX_DEPTH,
            max_elapsed: Duration::ZERO,
        }
    }

    fn inventory_summary(
        guard: cache_activity::ActivityGuard,
    ) -> cache_activity::PreparationCacheOperationSummary {
        guard
            .finish()
            .into_iter()
            .find(|operation| {
                operation.operation == cache_activity::PreparationCacheOperation::BudgetInventory
            })
            .expect("the budget check is summarized")
    }

    fn activity() -> cache_activity::ActivityGuard {
        cache_activity::install_with(
            None,
            "repository",
            1,
            Duration::from_secs(3600),
            Box::new(|_: &str| {}),
        )
    }

    fn completed(outcome: MeasurementLaneOutcome) -> SharedCacheMeasurement {
        match outcome {
            MeasurementLaneOutcome::Completed(result) => result,
            other => panic!("expected a completed measurement, got {other:?}"),
        }
    }

    fn interrupted(outcome: MeasurementLaneOutcome) -> SharedCacheMeasurementInterruption {
        match outcome {
            MeasurementLaneOutcome::Interrupted(interruption) => interruption,
            other => panic!("expected an interrupted measurement, got {other:?}"),
        }
    }

    fn make_fifo(path: &Path) {
        let path = std::ffi::CString::new(path.as_os_str().as_encoded_bytes()).unwrap();
        // SAFETY: the path is NUL-terminated and outlives the call; the mode
        // is a plain value.
        assert_eq!(unsafe { libc::mkfifo(path.as_ptr(), 0o600) }, 0);
    }

    fn budget(max_bytes: u64) -> SharedCacheBudget {
        SharedCacheBudget {
            max_bytes,
            ..SharedCacheBudget::default()
        }
    }

    #[test]
    fn an_inconclusive_check_queues_one_coalesced_background_measurement() {
        let mut fixture = fixture(1, 10);
        assert!(!fixture.broker.shared_cache_measurement_due(now_ms()));
        fixture.queue(1_000);
        let request = fixture.broker.shared_cache_measurement_request().unwrap();
        assert_eq!(request.schema, REQUEST_SCHEMA);
        assert_eq!(request.repository, REPOSITORY);
        assert_eq!(request.cache_root_key, cache_root_key(&fixture.cache_root));
        assert_eq!(request.root_identity, identity_digest(&fixture.cache_root));
        assert!(request.root_identity.is_some());
        assert_eq!((request.times_queued, request.attempts), (1, 0));
        assert!(fixture.broker.shared_cache_measurement_due(now_ms()));

        let cache_root = fixture.cache_root.clone();
        fixture.broker.follow_up_shared_cache_budget_check(
            Some("inconclusive_entry_limit"),
            REPOSITORY,
            &cache_root,
            2_000,
            None,
        );
        let request = fixture.broker.shared_cache_measurement_request().unwrap();
        assert_eq!(request.times_queued, 2);
        assert_eq!(request.reason, "inconclusive_entry_limit");
        assert_eq!(request.budget_bytes, 2_000);

        assert!(
            fixture
                .broker
                .follow_up_shared_cache_budget_check(
                    Some("within_budget"),
                    REPOSITORY,
                    &cache_root,
                    2_000,
                    None,
                )
                .is_none()
        );
        let status = fixture.broker.shared_cache_measurement_status().unwrap();
        assert!(status.request.is_some() && status.result.is_none());
        assert!(!status.result_fresh && !status.running);
    }

    /// A due budget check defers to a pending measurement of the same store
    /// only, and only one expected to answer soon.
    #[test]
    fn a_pending_measurement_is_matched_by_store_and_trusted_only_while_healthy() {
        let mut fixture = fixture(1, 10);
        let cache_root = fixture.cache_root.clone();
        let now = now_ms();
        let pending = |fixture: &Fixture, repository: &str, root: &Path, now: i64| {
            fixture
                .broker
                .shared_cache_measurement_pending(repository, root, now)
        };
        assert!(!pending(&fixture, REPOSITORY, &cache_root, now));
        fixture.queue(1_000);
        assert!(pending(&fixture, REPOSITORY, &cache_root, now));
        assert!(!pending(&fixture, &"0".repeat(64), &cache_root, now));
        let other_root = fixture.host.path().to_path_buf();
        assert!(!pending(&fixture, REPOSITORY, &other_root, now));
        // Queued hours ago: not expected to answer.
        assert!(!pending(
            &fixture,
            REPOSITORY,
            &cache_root,
            now + PENDING_TRUST_MAX_AGE_MS + 60_000
        ));

        let rewrite = |fixture: &mut Fixture,
                       change: &dyn Fn(&mut SharedCacheMeasurementRequest)| {
            let (raw, request) = fixture.broker.read_measurement_request();
            let mut request = request.unwrap();
            change(&mut request);
            assert!(
                fixture
                    .broker
                    .replace_measurement_request(raw.as_deref(), Some(&request))
                    .unwrap()
            );
        };
        // A back-off ending soon is still trusted; a long one is not.
        rewrite(&mut fixture, &|request| {
            request.retry_after_ms = Some(now + 60_000);
        });
        assert!(pending(&fixture, REPOSITORY, &cache_root, now));
        rewrite(&mut fixture, &|request| {
            request.retry_after_ms = Some(now + PENDING_TRUST_MAX_RETRY_MS + 60_000);
        });
        assert!(!pending(&fixture, REPOSITORY, &cache_root, now));
        // Failed walks: not trusted.
        rewrite(&mut fixture, &|request| {
            request.retry_after_ms = None;
            request.consecutive_failures = 1;
        });
        assert!(!pending(&fixture, REPOSITORY, &cache_root, now));
    }

    #[test]
    fn a_within_budget_measurement_settles_the_next_check_without_an_inventory() {
        let mut fixture = fixture(10, 100);
        fixture.queue(10_000);
        let _pacing = pacer(vec![calm()]);
        let result = completed(fixture.run_lane());
        assert_eq!(result.outcome, MeasurementOutcome::WithinBudget);
        assert!(result.complete);
        assert_eq!(result.bytes, 1_000);
        assert_eq!(result.entries, 11, "ten files and their directory");
        assert_eq!((result.skipped_entries, result.attempt), (0, 1));
        assert!(!result.concurrent_activity);
        assert_eq!(result.store_identity, identity_digest(&fixture.store()));
        // 10% of the budget and no growth rate yet: trusted for a day.
        assert_eq!(result.trusted_for_ms, MAX_TRUST_MS);
        assert_eq!(result.trust_reason, "at_most_half_of_budget");
        assert!(fixture.broker.shared_cache_measurement_request().is_none());
        let fresh = fixture
            .broker
            .fresh_shared_cache_measurement(REPOSITORY, &fixture.cache_root, 10_000, now_ms())
            .expect("a fresh result bound to the root is used");
        assert_eq!(fresh, result);

        let budget = budget(10_000);
        let db = fixture.db();
        let guard = activity();
        let rotation = shared_cache_budget_with_background(
            fixture.budget_request(&budget, &db),
            Some(&fresh),
            &mut |_| Ok(()),
            no_time(),
        )
        .unwrap();
        assert_eq!(rotation, None);
        let summary = inventory_summary(guard);
        assert_eq!(summary.outcome, Some("within_budget_background"));
        assert_eq!(summary.items_done, 11);
        assert_eq!(summary.bytes_observed, Some(1_000));

        // Young in its trust: decided from it, no refresh walk.
        let cache_root = fixture.cache_root.clone();
        let report = fixture
            .broker
            .follow_up_shared_cache_budget_check(
                summary.outcome,
                REPOSITORY,
                &cache_root,
                10_000,
                Some(&fresh),
            )
            .unwrap();
        assert_eq!(
            report.decided_by.expect("the source is reported").bytes,
            1_000
        );
        assert_eq!(report.queued, None, "no hourly refresh of a healthy store");
        let stored = fixture.broker.shared_cache_measurement_result().unwrap();
        assert_eq!(stored.times_used, 1);

        // In the last quarter of its trust it queues a refresh.
        let mut late = fresh.clone();
        late.completed_at_ms = now_ms() - late.trusted_for_ms * 3 / 4 - 1_000;
        let report = fixture
            .broker
            .follow_up_shared_cache_budget_check(
                Some("within_budget_background"),
                REPOSITORY,
                &cache_root,
                10_000,
                Some(&late),
            )
            .unwrap();
        assert_eq!(report.queued.as_deref(), Some("refresh"));
    }

    #[test]
    fn trust_scales_with_headroom_and_the_observed_growth_rate() {
        let base = SharedCacheMeasurement {
            schema: RESULT_SCHEMA.into(),
            repository: REPOSITORY.into(),
            cache_root_key: "key".into(),
            root_identity: Some("root".into()),
            store_identity: Some("store".into()),
            budget_bytes: 1_000,
            outcome: MeasurementOutcome::WithinBudget,
            complete: true,
            bytes: 400,
            entries: 1,
            skipped_entries: 0,
            concurrent_activity: false,
            over_budget_walks: 0,
            over_budget_confirmed: false,
            started_at_ms: 0,
            completed_at_ms: 10 * MIN_TRUST_MS,
            duration_ms: 1,
            entries_per_second: 0,
            bytes_per_second: 0,
            pacer_memory_pause_ms: 0,
            pacer_load_pause_ms: 0,
            pacer_scan_limiter_sleep_ms: 0,
            attempt: 1,
            trusted_for_ms: MIN_TRUST_MS,
            trust_reason: String::new(),
            used_at_ms: None,
            times_used: 0,
        };
        let at = |bytes| SharedCacheMeasurement {
            bytes,
            ..base.clone()
        };
        assert_eq!(trust_for(None, &at(400)).0, MAX_TRUST_MS);
        assert_eq!(trust_for(None, &at(700)).0, 6 * 60 * 60 * 1000);
        assert_eq!(trust_for(None, &at(900)).0, MIN_TRUST_MS);
        // 100 bytes in 2 h with 500 left: 10 h until the budget.
        let previous = SharedCacheMeasurement {
            completed_at_ms: base.completed_at_ms - 2 * MIN_TRUST_MS,
            bytes: 400,
            ..base.clone()
        };
        let (trust, reason) = trust_for(Some(&previous), &at(500));
        assert_eq!((trust, reason), (10 * MIN_TRUST_MS, "growth_rate"));
        // Fast growth is clamped to the budget-check interval.
        assert_eq!(trust_for(Some(&previous), &at(990)).0, MIN_TRUST_MS);
        assert_eq!(trust_for(Some(&previous), &at(400)).1, "not_growing");
        // Another store's result is not a growth sample.
        let other = SharedCacheMeasurement {
            store_identity: Some("other".into()),
            ..previous
        };
        assert_eq!(
            trust_for(Some(&other), &at(500)).1,
            "at_most_half_of_budget"
        );
    }

    #[test]
    fn one_over_budget_walk_does_not_rotate_two_do_and_a_within_walk_resets() {
        let mut fixture = fixture(20, 100);
        let cache_root = fixture.cache_root.clone();
        let stamp = shared_cache_budget_checked_key(&cache_root);
        let checked_at = now_ms();
        fixture
            .broker
            .store()
            .meta_set(&stamp, &checked_at.to_string())
            .unwrap();
        fixture.queue(150);
        let _pacing = pacer(vec![calm()]);

        // First over-budget walk: recorded, unconfirmed, confirmation queued.
        let first = completed(fixture.run_lane());
        assert_eq!(first.outcome, MeasurementOutcome::OverBudget);
        assert!(!first.complete, "the walk stops once over the margin");
        assert_eq!(first.bytes, 200, "it stopped at the second file");
        assert_eq!(
            (first.over_budget_walks, first.over_budget_confirmed),
            (1, false)
        );
        assert!(
            fixture
                .broker
                .fresh_shared_cache_measurement(REPOSITORY, &cache_root, 150, now_ms())
                .is_none(),
            "an unconfirmed over-budget result never rotates"
        );
        let confirm = fixture.broker.shared_cache_measurement_request().unwrap();
        assert_eq!(confirm.reason, "confirm_over_budget");
        assert!(confirm.retry_after_ms.is_some_and(|after| after > now_ms()));
        assert_eq!(
            fixture.broker.store().meta_get(&stamp).unwrap(),
            Some(checked_at.to_string())
        );

        // The store shrinks before the confirming walk: within budget resets.
        fixture.empty_store();
        fixture.expire_retry();
        let within = completed(fixture.run_lane());
        assert_eq!(within.outcome, MeasurementOutcome::WithinBudget);
        assert_eq!(within.over_budget_walks, 0);
        assert!(fixture.broker.shared_cache_measurement_request().is_none());

        // It grows again: two consecutive over-budget walks confirm.
        fixture.fill(20, 100);
        fixture.queue(150);
        assert!(!completed(fixture.run_lane()).over_budget_confirmed);
        fixture.expire_retry();
        let confirmed = completed(fixture.run_lane());
        assert_eq!(
            (confirmed.over_budget_walks, confirmed.over_budget_confirmed),
            (2, true)
        );
        assert!(fixture.broker.shared_cache_measurement_request().is_none());
        let stamped: i64 = fixture
            .broker
            .store()
            .meta_get(&stamp)
            .unwrap()
            .unwrap()
            .parse()
            .unwrap();
        assert_eq!(
            crate::preparation::budget_check_need(Some(stamped), now_ms()),
            Some(crate::preparation::ExclusiveNeed::BudgetCheckDue)
        );
        let fresh = fixture
            .broker
            .fresh_shared_cache_measurement(REPOSITORY, &cache_root, 150, now_ms())
            .expect("a confirmed result decides");

        let budget = budget(150);
        let db = fixture.db();
        let guard = activity();
        let rotation = shared_cache_budget_with_background(
            fixture.budget_request(&budget, &db),
            Some(&fresh),
            &mut |_| Ok(()),
            no_time(),
        )
        .unwrap()
        .expect("a confirmed over-budget measurement rotates the store");
        assert!(rotation.removed);
        assert_eq!(
            rotation.rotation_reason,
            SharedCacheRotationReason::BudgetExceeded
        );
        assert_eq!(rotation.observed_bytes_lower_bound, 200);
        assert_eq!(fs::read_dir(fixture.store()).unwrap().count(), 0);
        assert_eq!(
            inventory_summary(guard).outcome,
            Some("over_budget_background")
        );
        fixture.broker.forget_shared_cache_measurement();
        assert!(fixture.broker.shared_cache_measurement_status().is_none());
    }

    #[test]
    fn an_interrupted_walk_between_two_over_budget_walks_resets_the_count() {
        let mut fixture = fixture(20, 100);
        fixture.queue(150);
        {
            let _pacing = pacer(vec![calm()]);
            completed(fixture.run_lane());
        }
        fixture.expire_retry();
        {
            let _pacing = pacer(vec![memory_pressure()]);
            interrupted(fixture.run_lane());
        }
        assert_eq!(
            fixture
                .broker
                .shared_cache_measurement_result()
                .unwrap()
                .over_budget_walks,
            0
        );
        fixture.expire_retry();
        let _pacing = pacer(vec![calm()]);
        let again = completed(fixture.run_lane());
        assert_eq!(
            (again.over_budget_walks, again.over_budget_confirmed),
            (1, false)
        );
    }

    #[test]
    fn a_result_between_the_budget_and_the_margin_neither_rotates_nor_settles() {
        // 1,020 bytes against 1,000: over the budget, under the 5% margin.
        let mut fixture = fixture(10, 102);
        assert_eq!(over_budget_threshold(1_000), 1_050);
        fixture.queue(1_000);
        let _pacing = pacer(vec![calm()]);
        let result = completed(fixture.run_lane());
        assert_eq!(result.outcome, MeasurementOutcome::WithinMargin);
        assert!(result.complete);
        assert_eq!(result.bytes, 1_020);
        assert!(
            fixture
                .broker
                .fresh_shared_cache_measurement(REPOSITORY, &fixture.cache_root, 1_000, now_ms())
                .is_none()
        );
        let budget = budget(1_000);
        let db = fixture.db();
        let guard = activity();
        assert_eq!(
            shared_cache_budget_with_background(
                fixture.budget_request(&budget, &db),
                Some(&result),
                &mut |_| Ok(()),
                no_time(),
            )
            .unwrap(),
            None
        );
        assert_eq!(
            inventory_summary(guard).outcome,
            Some("inconclusive_time_limit"),
            "the check stays inconclusive and the store is kept"
        );
    }

    #[test]
    fn transient_bytes_seen_by_one_walk_never_rotate() {
        // A running step unpacks into the store while it is walked: the walk
        // counts the transient bytes and calls the store over budget.
        let mut fixture = fixture(1, 100);
        fixture.queue(1_000);
        let _pacing = pacer(vec![calm()]);
        let transient = fixture.store().join("nested").join("unpacking");
        let mut written = false;
        let result = completed(fixture.run_lane_hooked(&mut |target| {
            if matches!(target, SharedCacheScanOpenTarget::Child) && !written {
                written = true;
                fs::write(&transient, vec![0_u8; 4_000]).unwrap();
            }
        }));
        assert_eq!(result.outcome, MeasurementOutcome::OverBudget);
        assert!(!result.over_budget_confirmed);
        assert!(
            fixture
                .broker
                .fresh_shared_cache_measurement(REPOSITORY, &fixture.cache_root, 1_000, now_ms())
                .is_none()
        );
        // The unpack finishes and moves its bytes elsewhere: the confirming
        // walk sees the real store, within budget, and nothing rotates.
        fs::remove_file(&transient).unwrap();
        fixture.expire_retry();
        let confirming = completed(fixture.run_lane());
        assert_eq!(confirming.outcome, MeasurementOutcome::WithinBudget);
        assert_eq!(confirming.over_budget_walks, 0);
    }

    #[test]
    fn a_result_for_a_changed_store_or_root_is_ignored() {
        let mut fixture = fixture(4, 100);
        fixture.queue(10_000);
        let _pacing = pacer(vec![calm()]);
        let result = completed(fixture.run_lane());

        let store = fixture.store();
        fs::rename(&store, fixture.cache_root.join("retired")).unwrap();
        fs::create_dir(&store).unwrap();
        let budget = budget(10_000);
        let db = fixture.db();
        let guard = activity();
        let rotation = shared_cache_budget_with_background(
            fixture.budget_request(&budget, &db),
            Some(&result),
            &mut |_| Ok(()),
            no_time(),
        )
        .unwrap();
        assert_eq!(rotation, None);
        assert_eq!(
            inventory_summary(guard).outcome,
            Some("inconclusive_time_limit"),
            "the foreground inventory ran instead"
        );

        let now = now_ms();
        let other_root = fixture.cache.path().join("elsewhere");
        fs::create_dir_all(&other_root).unwrap();
        assert!(
            fixture
                .broker
                .fresh_shared_cache_measurement(REPOSITORY, &other_root, 10_000, now)
                .is_none()
        );
        assert!(
            fixture
                .broker
                .fresh_shared_cache_measurement("another", &fixture.cache_root, 10_000, now)
                .is_none()
        );
        assert!(
            fixture
                .broker
                .fresh_shared_cache_measurement(REPOSITORY, &fixture.cache_root, 100, now)
                .is_none(),
            "a within-budget result does not decide a smaller budget it exceeds"
        );
        let mut remounted = result.clone();
        remounted.root_identity = Some("0".repeat(32));
        fixture.write_result(&remounted);
        assert!(
            fixture
                .broker
                .fresh_shared_cache_measurement(REPOSITORY, &fixture.cache_root, 10_000, now)
                .is_none()
        );
        let mut aged = result.clone();
        aged.completed_at_ms = now - aged.trusted_for_ms;
        fixture.write_result(&aged);
        assert!(
            fixture
                .broker
                .fresh_shared_cache_measurement(REPOSITORY, &fixture.cache_root, 10_000, now)
                .is_none()
        );
        let mut partial = result.clone();
        partial.complete = false;
        partial.bytes = 300;
        fixture.write_result(&partial);
        assert!(
            fixture
                .broker
                .fresh_shared_cache_measurement(REPOSITORY, &fixture.cache_root, 10_000, now)
                .is_none(),
            "a lower bound under budget decides nothing"
        );
    }

    #[test]
    fn a_rotation_during_the_walk_discards_it() {
        let mut fixture = fixture(3, 100);
        fixture.queue(10_000);
        let _pacing = pacer(vec![calm()]);
        let store = fixture.store();
        let retired = fixture.cache_root.join("retired");
        let mut rotated = false;
        let interruption = interrupted(fixture.run_lane_hooked(&mut |target| {
            if matches!(target, SharedCacheScanOpenTarget::Child) && !rotated {
                rotated = true;
                fs::rename(&store, &retired).unwrap();
                fs::create_dir(&store).unwrap();
            }
        }));
        assert_eq!(
            interruption.reason,
            MeasurementInterruptionReason::RootChanged
        );
        assert!(fixture.broker.shared_cache_measurement_result().is_none());
        assert!(
            fixture.broker.shared_cache_measurement_request().is_none(),
            "a changed root drops its request"
        );
    }

    #[test]
    fn a_pending_rotation_in_the_real_journal_stops_the_walk() {
        let mut fixture = fixture(3, 100);
        let db = fixture.db();
        let root = rotation_debt::DirectoryIdentity::capture(&fixture.cache_root).unwrap();
        let store = rotation_debt::DirectoryIdentity::capture(&fixture.store()).unwrap();
        let debt = rotation_debt::RotationDebt::new(
            REPOSITORY,
            &rotation_debt::new_transaction_id(),
            root.clone(),
            store,
        )
        .unwrap();
        let payload = rotation_debt::encode(&debt).unwrap();
        crate::preparation::rotation_journal::publish(
            &db,
            &fixture.cache_root,
            &root.encode().unwrap(),
            REPOSITORY,
            &payload,
        )
        .unwrap();
        assert_eq!(
            crate::preparation::probe_rotation_recovery(
                &fixture.cache_root,
                None,
                &db,
                4096,
                Instant::now() + Duration::from_secs(2),
            ),
            rotation_debt::DebtProbe::Pending
        );
        fixture.queue(10_000);
        let _pacing = pacer(vec![calm()]);
        let bindings = fixture.bindings();
        let host = fixture.host.path().to_path_buf();
        let outcome = fixture
            .broker
            .run_preparation_cache_measurement_lane_with(Some(&host), &bindings, Some(&db))
            .unwrap();
        assert_eq!(
            interrupted(outcome).reason,
            MeasurementInterruptionReason::RotationPending
        );
        assert!(fixture.broker.shared_cache_measurement_request().is_some());
    }

    #[test]
    fn memory_pressure_pauses_the_walk_and_a_persistent_one_interrupts_it() {
        let mut fixture = fixture(3, 100);
        fixture.queue(10_000);
        {
            let _pacing = pacer(vec![memory_pressure(), memory_pressure(), calm()]);
            let result = completed(fixture.run_lane());
            assert!(
                result.pacer_memory_pause_ms >= 2_000,
                "{} ms paused",
                result.pacer_memory_pause_ms
            );
        }

        fixture.queue(10_000);
        let _pacing = pacer(vec![memory_pressure()]);
        let interruption = interrupted(fixture.run_lane());
        assert_eq!(
            interruption.reason,
            MeasurementInterruptionReason::MemoryPressure
        );
        let request = fixture
            .broker
            .shared_cache_measurement_request()
            .expect("the request stays durable");
        assert_eq!(request.attempts, 1);
        assert_eq!(request.running_since_ms, None);
        assert!(request.retry_after_ms.is_some_and(|after| after > now_ms()));
        assert_eq!(request.last_interruption, Some(interruption));
    }

    #[test]
    fn the_scan_rate_limit_paces_the_walk() {
        let mut fixture = fixture(PACING_BATCH_ENTRIES as usize + 10, 1);
        fixture.queue(u64::MAX / 2);
        let _pacing = pacer(vec![calm()]);
        let result = completed(fixture.run_lane());
        // One full batch at 10,000 entries a second: about 410 ms slept on
        // the pacer's (fake) clock.
        assert!(
            result.pacer_scan_limiter_sleep_ms >= 400,
            "{} ms",
            result.pacer_scan_limiter_sleep_ms
        );
    }

    #[test]
    fn an_interrupted_measurement_restarts_after_its_back_off() {
        let mut fixture = fixture(3, 100);
        fixture.queue(10_000);
        {
            let _pacing = pacer(vec![memory_pressure()]);
            interrupted(fixture.run_lane());
        }
        let _pacing = pacer(vec![calm()]);
        assert_eq!(fixture.run_lane(), MeasurementLaneOutcome::NotDue);
        assert!(!fixture.broker.shared_cache_measurement_due(now_ms()));
        fixture.expire_retry();
        let result = completed(fixture.run_lane());
        assert_eq!(result.attempt, 2, "restarted from scratch");
        assert_eq!(result.bytes, 300);
        assert!(fixture.broker.shared_cache_measurement_request().is_none());
    }

    #[test]
    fn repeated_refused_walks_back_off_exponentially_until_the_store_changes() {
        assert_eq!(retry_delay_ms(1), RETRY_AFTER_INTERRUPTION_MS);
        assert_eq!(retry_delay_ms(2), 2 * RETRY_AFTER_INTERRUPTION_MS);
        assert_eq!(retry_delay_ms(3), 4 * RETRY_AFTER_INTERRUPTION_MS);
        assert_eq!(retry_delay_ms(40), MAX_RETRY_AFTER_MS);

        let mut fixture = fixture(1, 100);
        // A special file makes every walk of this store refuse.
        make_fifo(&fixture.store().join("nested").join("fifo"));
        fixture.queue(10_000);
        let _pacing = pacer(vec![calm()]);
        let mut delays = Vec::new();
        for _ in 0..3 {
            let before = now_ms();
            let interruption = interrupted(fixture.run_lane());
            assert_eq!(
                interruption.reason,
                MeasurementInterruptionReason::ScanRefused
            );
            let request = fixture.broker.shared_cache_measurement_request().unwrap();
            delays.push((
                request.consecutive_failures,
                request.retry_after_ms.unwrap() - before,
            ));
            fixture.expire_retry();
        }
        assert_eq!(
            delays.iter().map(|(n, _)| *n).collect::<Vec<_>>(),
            [1, 2, 3]
        );
        assert!(delays[2].1 >= 4 * RETRY_AFTER_INTERRUPTION_MS);

        // A new store (another identity) starts the back-off again.
        let store = fixture.store();
        fs::rename(&store, fixture.cache_root.join("retired")).unwrap();
        fs::create_dir_all(store.join("nested")).unwrap();
        make_fifo(&store.join("nested").join("fifo"));
        interrupted(fixture.run_lane());
        assert_eq!(
            fixture
                .broker
                .shared_cache_measurement_request()
                .unwrap()
                .consecutive_failures,
            1
        );
    }

    /// The wait `request` was given when its walk reached the deadline.
    fn wait_of(request: &SharedCacheMeasurementRequest) -> i64 {
        request.retry_after_ms.unwrap() - request.last_interruption.as_ref().unwrap().at_ms
    }

    #[test]
    fn a_deadline_waits_six_hours_and_each_further_one_a_day() {
        let mut fixture = fixture(3, 100);
        fixture.queue(10_000);
        let _pacing = pacer(vec![calm()]);
        assert_eq!(wait_of(&fixture.reach_deadline()), RETRY_AFTER_DEADLINE_MS);
        for _ in 0..2 {
            fixture.expire_deadline_wait();
            assert_eq!(wait_of(&fixture.reach_deadline()), MAX_RETRY_AFTER_MS);
        }
        // A completed walk ends the streak.
        fixture.expire_deadline_wait();
        assert_eq!(completed(fixture.run_lane()).bytes, 300);
        assert_eq!(fixture.deadline_wait(), None);
        fixture.queue(10_000);
        assert_eq!(wait_of(&fixture.reach_deadline()), RETRY_AFTER_DEADLINE_MS);
    }

    #[test]
    fn other_interruptions_keep_their_back_off_and_the_deadline_streak() {
        let mut fixture = fixture(3, 100);
        fixture.queue(10_000);
        {
            let _pacing = pacer(vec![calm()]);
            fixture.reach_deadline();
        }
        fixture.expire_deadline_wait();
        {
            let _pacing = pacer(vec![memory_pressure()]);
            interrupted(fixture.run_lane());
        }
        let request = fixture.broker.shared_cache_measurement_request().unwrap();
        assert_eq!(wait_of(&request), RETRY_AFTER_INTERRUPTION_MS);
        fixture.expire_retry();
        let _pacing = pacer(vec![calm()]);
        assert_eq!(wait_of(&fixture.reach_deadline()), MAX_RETRY_AFTER_MS);
    }

    #[test]
    fn nothing_but_another_store_shortens_a_deadline_wait() {
        let mut fixture = fixture(3, 100);
        fixture.queue(10_000);
        let _pacing = pacer(vec![calm()]);
        let waiting = fixture.reach_deadline();
        let until = waiting.retry_after_ms;
        let waits = |fixture: &mut Fixture, what: &str| {
            let request = fixture.broker.shared_cache_measurement_request().unwrap();
            assert_eq!(request.retry_after_ms, until, "{what}");
            // Worker admission on a broker open reads exactly this.
            assert!(
                !fixture.broker.shared_cache_measurement_due(now_ms()),
                "{what}"
            );
            assert_eq!(fixture.run_lane(), MeasurementLaneOutcome::NotDue, "{what}");
        };
        waits(&mut fixture, "a broker open");
        // Prepare's follow-up, by this process and another.
        fixture.queue(10_000);
        waits(&mut fixture, "a coalesced request");
        let cache_root = fixture.cache_root.clone();
        fixture.other_broker().queue_shared_cache_measurement(
            REPOSITORY,
            &cache_root,
            20_000,
            "refresh",
        );
        waits(&mut fixture, "a refresh by another process");
        // A rotation recovery that rotated nothing drops the request.
        fixture.broker.forget_shared_cache_measurement();
        fixture.queue(10_000);
        waits(&mut fixture, "a new request");
        // Another root's request replaces it and is replaced back.
        let other_root = fixture.host.path().to_path_buf();
        fixture.broker.queue_shared_cache_measurement(
            REPOSITORY,
            &other_root,
            10_000,
            "inconclusive_time_limit",
        );
        fixture.queue(10_000);
        waits(&mut fixture, "a request after another root's");
        // An older broker's request carries no wait: the lane restores it.
        fixture.expire_retry();
        assert_eq!(fixture.run_lane(), MeasurementLaneOutcome::NotDue);
        waits(&mut fixture, "a request without its wait");

        // An unreadable or absent store is not another store.
        let store = fixture.store();
        let aside = fixture.cache_root.join("aside");
        fs::rename(&store, &aside).unwrap();
        fixture.queue(10_000);
        fs::rename(&aside, &store).unwrap();
        waits(&mut fixture, "a store that was absent for a moment");

        fixture.replace_store();
        fixture.queue(10_000);
        let request = fixture.broker.shared_cache_measurement_request().unwrap();
        assert_eq!(request.retry_after_ms, None);
        assert_eq!(request.consecutive_failures, 0);
        assert_eq!(
            wait_of(&fixture.reach_deadline()),
            RETRY_AFTER_DEADLINE_MS,
            "another store's deadline is a first one"
        );
    }

    #[test]
    fn a_request_that_waits_after_a_deadline_starts_afresh_for_another_store() {
        let mut fixture = fixture(3, 100);
        fixture.queue(10_000);
        let _pacing = pacer(vec![calm()]);
        fixture.reach_deadline();
        fixture.replace_store();
        // Coalescing into the waiting request, with no forget in between.
        fixture.queue(10_000);
        let request = fixture.broker.shared_cache_measurement_request().unwrap();
        assert_eq!((request.retry_after_ms, request.attempts), (None, 0));
        assert_eq!(completed(fixture.run_lane()).bytes, 300);
    }

    #[test]
    fn only_the_rotated_store_s_own_deadline_wait_ends() {
        let mut fixture = fixture(3, 100);
        fixture.queue(10_000);
        let _pacing = pacer(vec![calm()]);
        fixture.reach_deadline();
        let wait = fixture.deadline_wait().unwrap();
        let (key, identity) = (wait.cache_root_key.as_str(), wait.store_identity.as_str());
        for (repository, key, identity) in [
            ("another", key, Some(identity)),
            (REPOSITORY, "another", Some(identity)),
            (REPOSITORY, key, Some("another")),
            (REPOSITORY, key, None),
        ] {
            fixture.broker.end_deadline_wait(repository, key, identity);
            assert_eq!(fixture.deadline_wait().as_ref(), Some(&wait));
        }
        fixture
            .broker
            .end_deadline_wait(REPOSITORY, key, Some(identity));
        assert_eq!(fixture.deadline_wait(), None);
        fixture.broker.forget_shared_cache_measurement();
        fixture.queue(10_000);
        assert!(fixture.broker.shared_cache_measurement_due(now_ms()));
    }

    #[test]
    fn another_root_s_deadline_and_answer_leave_this_root_s_wait() {
        let mut fixture = fixture(3, 100);
        fixture.queue(10_000);
        let _pacing = pacer(vec![calm()]);
        let until = fixture.reach_deadline().retry_after_ms;
        let wait = fixture.deadline_wait();

        let other_root = fixture.cache_root.with_file_name("second-cache");
        let other_store = other_root.join(REPOSITORY);
        fs::create_dir_all(&other_store).unwrap();
        fs::write(other_store.join("file"), vec![0_u8; 50]).unwrap();
        let mut bindings = fixture.bindings();
        bindings.push(PreparationCacheRootBinding {
            path: other_root.clone(),
            identity: None,
            instance_nonce: None,
            root_guard: None,
        });
        let queue_other = |fixture: &mut Fixture| {
            assert!(fixture.broker.queue_shared_cache_measurement(
                REPOSITORY,
                &other_root,
                10_000,
                "inconclusive_time_limit",
            ));
        };

        // The other root's walk reaches its deadline too.
        queue_other(&mut fixture);
        assert_eq!(
            interrupted(fixture.run_lane_on(&bindings, Duration::ZERO)).reason,
            MeasurementInterruptionReason::Deadline
        );
        assert_eq!(fixture.deadline_wait(), wait);
        fixture.queue(10_000);
        let request = fixture.broker.shared_cache_measurement_request().unwrap();
        assert_eq!(request.retry_after_ms, until);

        // Then it is measured.
        let other_key = cache_root_key(&other_root);
        let mut other_wait = fixture.broker.read_deadline_wait(&other_key).unwrap();
        other_wait.until_ms = 0;
        fixture.write_wait(&other_wait);
        queue_other(&mut fixture);
        let answer = completed(fixture.run_lane_on(&bindings, MAX_WALK_DURATION));
        assert_eq!(
            (answer.cache_root_key.as_str(), answer.bytes),
            (other_key.as_str(), 50)
        );
        assert_eq!(fixture.broker.read_deadline_wait(&other_key), None);
        assert_eq!(fixture.deadline_wait(), wait);
        fixture.queue(10_000);
        assert_eq!(
            fixture.run_lane_on(&bindings, MAX_WALK_DURATION),
            MeasurementLaneOutcome::NotDue
        );
    }

    #[test]
    fn a_restored_wait_restores_that_no_answer_is_expected() {
        let mut fixture = fixture(3, 100);
        fixture.queue(10_000);
        let _pacing = pacer(vec![calm()]);
        let until = fixture.reach_deadline().retry_after_ms;
        // What an older broker would have queued: no wait, no failure.
        fixture.broker.forget_shared_cache_measurement();
        fixture.queue(10_000);
        let mut request = fixture.broker.shared_cache_measurement_request().unwrap();
        request.retry_after_ms = None;
        request.unanswered_deadlines = 0;
        fixture.write_request(&request);
        assert!(fixture.pending());
        assert_eq!(fixture.run_lane(), MeasurementLaneOutcome::NotDue);
        let mut request = fixture.broker.shared_cache_measurement_request().unwrap();
        assert_eq!(request.retry_after_ms, until);
        assert_eq!(request.unanswered_deadlines, 1);
        // The last minutes of the wait.
        request.retry_after_ms = Some(now_ms() + 60_000);
        fixture.write_request(&request);
        assert!(!fixture.pending());
    }

    #[test]
    fn a_wait_set_under_a_clock_far_ahead_is_over() {
        let mut fixture = fixture(3, 100);
        fixture.queue(10_000);
        let _pacing = pacer(vec![calm()]);
        let mut request = fixture.reach_deadline();
        let mut wait = fixture.deadline_wait().unwrap();
        wait.until_ms = now_ms() + 2 * MAX_RETRY_AFTER_MS;
        fixture.write_wait(&wait);
        request.retry_after_ms = Some(wait.until_ms);
        fixture.write_request(&request);
        assert!(fixture.broker.shared_cache_measurement_due(now_ms()));
        // A new request does not inherit it either.
        fixture.broker.forget_shared_cache_measurement();
        fixture.queue(10_000);
        let inherited = fixture.broker.shared_cache_measurement_request().unwrap();
        assert_eq!(inherited.retry_after_ms, None);
        // The walk starts from the copy as it was written.
        fixture.write_request(&request);
        assert_eq!(completed(fixture.run_lane()).bytes, 300);
        // The longest wait there is holds.
        let now = now_ms();
        assert!(still_waiting(now + MAX_RETRY_AFTER_MS, now));
        // A clock stepped back a little does not end a fresh longest wait.
        assert!(still_waiting(now + MAX_RETRY_AFTER_MS + 2_000, now));
        assert!(!still_waiting(now, now));
    }

    #[test]
    fn an_absent_store_does_not_end_the_wait_of_the_store() {
        let mut fixture = fixture(3, 100);
        fixture.queue(10_000);
        let _pacing = pacer(vec![calm()]);
        let until = fixture.reach_deadline().retry_after_ms;
        let wait = fixture.deadline_wait();
        let aside = fixture.cache_root.join("aside");
        fs::rename(fixture.store(), &aside).unwrap();
        fixture.expire_retry();
        let absent = completed(fixture.run_lane());
        assert_eq!((absent.store_identity, absent.bytes), (None, 0));
        assert_eq!(fixture.deadline_wait(), wait);
        fs::rename(&aside, fixture.store()).unwrap();
        fixture.queue(10_000);
        let request = fixture.broker.shared_cache_measurement_request().unwrap();
        assert_eq!(request.retry_after_ms, until);
    }

    #[test]
    fn inherited_deadlines_do_not_lengthen_another_back_off() {
        let mut fixture = fixture(3, 100);
        fixture.queue(10_000);
        let _pacing = pacer(vec![calm()]);
        fixture.reach_deadline();
        fixture.expire_deadline_wait();
        fixture.reach_deadline();
        fixture.broker.forget_shared_cache_measurement();
        fixture.queue(10_000);
        let request = fixture.broker.shared_cache_measurement_request().unwrap();
        assert_eq!(
            (request.unanswered_deadlines, request.consecutive_failures),
            (2, 0)
        );
        fixture.expire_deadline_wait();
        make_fifo(&fixture.store().join("nested").join("fifo"));
        let refused = interrupted(fixture.run_lane());
        assert_eq!(refused.reason, MeasurementInterruptionReason::ScanRefused);
        let request = fixture.broker.shared_cache_measurement_request().unwrap();
        assert_eq!(request.consecutive_failures, 1);
        assert_eq!(wait_of(&request), RETRY_AFTER_INTERRUPTION_MS);
    }

    #[test]
    fn an_unconfirmed_over_budget_walk_between_two_deadlines_restarts_the_wait() {
        let mut fixture = fixture(20, 100);
        fixture.queue(150);
        let _pacing = pacer(vec![calm()]);
        for _ in 0..2 {
            let over = completed(fixture.run_lane());
            assert_eq!(over.outcome, MeasurementOutcome::OverBudget);
            assert!(!over.over_budget_confirmed, "a deadline resets the count");
            assert_eq!(fixture.deadline_wait(), None);
            fixture.expire_retry();
            assert_eq!(wait_of(&fixture.reach_deadline()), RETRY_AFTER_DEADLINE_MS);
            fixture.expire_deadline_wait();
        }
    }

    #[test]
    fn a_deadline_wait_leaves_prepare_its_own_inventory() {
        let mut fixture = fixture(3, 100);
        fixture.queue(10_000);
        let cache_root = fixture.cache_root.clone();
        let pending = |fixture: &Fixture| {
            fixture
                .broker
                .shared_cache_measurement_pending(REPOSITORY, &cache_root, now_ms())
        };
        assert!(pending(&fixture), "a queued walk is expected to answer");
        let _pacing = pacer(vec![calm()]);
        fixture.reach_deadline();
        assert!(!pending(&fixture));
        fixture.queue(10_000);
        assert!(!pending(&fixture), "coalesced");
        fixture.broker.forget_shared_cache_measurement();
        fixture.queue(10_000);
        assert!(!pending(&fixture), "a new request that inherits the wait");
        // Not even when the wait is about to end.
        let mut request = fixture.broker.shared_cache_measurement_request().unwrap();
        request.retry_after_ms = Some(now_ms() + 60_000);
        fixture.write_request(&request);
        assert!(!pending(&fixture));
        assert!(
            fixture
                .broker
                .fresh_shared_cache_measurement(REPOSITORY, &cache_root, 10_000, now_ms())
                .is_none(),
            "no answer decides in its place"
        );
    }

    #[test]
    fn a_running_walk_is_never_restarted_or_overwritten() {
        let mut fixture = fixture(3, 100);
        fixture.queue(10_000);
        let mut request = fixture.broker.shared_cache_measurement_request().unwrap();
        request.attempts = 1;
        request.running_since_ms = Some(now_ms());
        request.running_pid = Some(std::process::id());
        fixture.write_request(&request);
        let before = fixture.raw_request();
        // Worker admission on broker open reads exactly this.
        assert!(!fixture.broker.shared_cache_measurement_due(now_ms()));
        let _pacing = pacer(vec![calm()]);
        assert_eq!(fixture.run_lane(), MeasurementLaneOutcome::AlreadyRunning);
        assert_eq!(fixture.raw_request(), before, "nothing was written");
        assert!(
            fixture
                .broker
                .shared_cache_measurement_status()
                .unwrap()
                .running
        );
    }

    #[test]
    fn a_walk_clears_its_request_despite_a_second_worker_and_a_coalesce() {
        let mut fixture = fixture(3, 100);
        fixture.queue(10_000);
        let mut other = fixture.other_broker();
        let bindings = fixture.bindings();
        let host = fixture.host.path().to_path_buf();
        let cache_root = fixture.cache_root.clone();
        let _pacing = pacer(vec![calm()]);
        let mut during = None;
        let result = completed(fixture.run_lane_hooked(&mut |target| {
            if matches!(target, SharedCacheScanOpenTarget::Child) && during.is_none() {
                // A broker open spawns a second worker: it must not walk or
                // write. A prepare's inconclusive check coalesces.
                let second = other
                    .run_preparation_cache_measurement_lane_with(Some(&host), &bindings, None)
                    .unwrap();
                other.queue_shared_cache_measurement(
                    REPOSITORY,
                    &cache_root,
                    10_000,
                    "inconclusive_time_limit",
                );
                during = Some(second);
            }
        }));
        assert_eq!(during, Some(MeasurementLaneOutcome::AlreadyRunning));
        assert_eq!(result.outcome, MeasurementOutcome::WithinBudget);
        assert!(
            fixture.broker.shared_cache_measurement_request().is_none(),
            "the completed walk answers the coalesced check too"
        );
    }

    #[test]
    fn an_interruption_keeps_its_back_off_despite_a_coalesce() {
        let mut fixture = fixture(3, 100);
        fixture.queue(10_000);
        let mut other = fixture.other_broker();
        let cache_root = fixture.cache_root.clone();
        let _pacing = pacer(vec![memory_pressure()]);
        let interruption = interrupted(fixture.run_lane_hooked(&mut |_| {
            other.queue_shared_cache_measurement(REPOSITORY, &cache_root, 10_000, "refresh");
        }));
        let request = fixture.broker.shared_cache_measurement_request().unwrap();
        assert!(request.retry_after_ms.is_some_and(|after| after > now_ms()));
        assert_eq!(request.last_interruption, Some(interruption));
        assert_eq!(request.running_since_ms, None);
    }

    #[test]
    fn a_stale_running_marker_is_taken_over() {
        for (since, pid) in [
            // Older than the walk deadline plus slack.
            (
                now_ms()
                    - i64::try_from(MAX_WALK_DURATION.as_millis()).unwrap()
                    - RUNNING_STALE_SLACK_MS
                    - 1,
                Some(std::process::id()),
            ),
            // Recent, but its process is gone.
            (now_ms(), Some(u32::MAX)),
        ] {
            let mut fixture = fixture(3, 100);
            fixture.queue(10_000);
            let mut request = fixture.broker.shared_cache_measurement_request().unwrap();
            request.attempts = 1;
            request.running_since_ms = Some(since);
            request.running_pid = pid;
            fixture.write_request(&request);
            assert!(fixture.broker.shared_cache_measurement_due(now_ms()));
            let _pacing = pacer(vec![calm()]);
            let result = completed(fixture.run_lane());
            assert_eq!(result.attempt, 2);
            assert!(fixture.broker.shared_cache_measurement_request().is_none());
        }
    }

    #[test]
    fn two_workers_never_measure_at_once() {
        let mut fixture = fixture(3, 100);
        fixture.queue(10_000);
        let _pacing = pacer(vec![calm()]);
        let held = acquire_host_measurement_slot(Some(fixture.host.path()));
        assert!(matches!(held, HostMeasurementSlot::Held(_)));
        assert!(matches!(
            acquire_host_measurement_slot(Some(fixture.host.path())),
            HostMeasurementSlot::Busy
        ));
        assert_eq!(fixture.run_lane(), MeasurementLaneOutcome::HostBusy);
        let request = fixture.broker.shared_cache_measurement_request().unwrap();
        assert_eq!(request.attempts, 0, "the loser did not walk");
        assert!(request.retry_after_ms.is_some_and(|after| after > now_ms()));
        assert!(fixture.broker.shared_cache_measurement_result().is_none());

        drop(held);
        fixture.expire_retry();
        completed(fixture.run_lane());
    }

    #[test]
    fn without_a_host_lock_directory_the_walk_is_skipped() {
        let mut fixture = fixture(3, 100);
        fixture.queue(10_000);
        let bindings = fixture.bindings();
        let outcome = fixture
            .broker
            .run_preparation_cache_measurement_lane_with(None, &bindings, None)
            .unwrap();
        assert_eq!(outcome, MeasurementLaneOutcome::HostLockUnavailable);
        let request = fixture.broker.shared_cache_measurement_request().unwrap();
        assert_eq!(request.attempts, 0);
        assert!(request.retry_after_ms.is_some());
    }

    #[test]
    fn the_lane_resolves_the_brokers_own_cache_root_binding() {
        let mut fixture = fixture(1, 10);
        let binding = fixture
            .broker
            .preparation_cache_root_bindings_for_maintenance()
            .unwrap()
            .into_iter()
            .next()
            .expect("the fixture broker has a preparation cache root");
        let store = binding.path.join(REPOSITORY);
        fs::create_dir_all(&store).unwrap();
        fs::write(store.join("payload"), vec![0_u8; 64]).unwrap();
        fixture.broker.queue_shared_cache_measurement(
            REPOSITORY,
            &binding.path,
            10_000,
            "inconclusive_time_limit",
        );
        let _pacing = pacer(vec![calm()]);
        let host = fixture.host.path().to_path_buf();
        let result = completed(
            fixture
                .broker
                .run_preparation_cache_measurement_lane(Some(&host))
                .unwrap(),
        );
        assert_eq!(result.bytes, 64);
        assert!(host.join(HOST_LOCK_FILE).exists());
    }

    #[test]
    fn a_settled_measurement_clears_the_notice_and_an_interrupted_one_explains_it() {
        let mut fixture = fixture(3, 100);
        let inventory = cache_activity::PreparationCacheOperationSummary {
            operation: cache_activity::PreparationCacheOperation::BudgetInventory,
            detail: None,
            elapsed_ms: 30_000,
            items_done: 420_000,
            bytes_observed: Some(3_000_000_000),
            outcome: Some("inconclusive_time_limit"),
        };
        for _ in 0..crate::preparation::SHARED_CACHE_INVENTORY_INCONCLUSIVE_ADVICE_AFTER {
            fixture
                .broker
                .record_shared_cache_inventory_outcome(&inventory);
        }
        assert!(
            fixture
                .broker
                .shared_cache_inventory_inconclusive()
                .is_some()
        );
        fixture.queue(10_000);
        {
            let _pacing = pacer(vec![memory_pressure()]);
            interrupted(fixture.run_lane());
        }
        let notice = fixture
            .broker
            .shared_cache_inventory_inconclusive()
            .expect("an unfinished measurement keeps the notice");
        assert!(
            notice
                .background_measurement
                .as_deref()
                .is_some_and(|note| note.contains("memory_pressure")),
            "{notice:?}"
        );
        fixture
            .broker
            .record_shared_cache_inventory_outcome(&inventory);
        assert!(
            fixture
                .broker
                .shared_cache_inventory_inconclusive()
                .and_then(|notice| notice.background_measurement)
                .is_some()
        );

        fixture.expire_retry();
        let _pacing = pacer(vec![calm()]);
        completed(fixture.run_lane());
        assert!(
            fixture
                .broker
                .shared_cache_inventory_inconclusive()
                .is_none(),
            "a settled measurement clears the notice"
        );
    }

    #[test]
    fn a_concurrent_walk_skips_and_counts_entries_that_vanish_and_an_exclusive_one_refuses() {
        let fixture = fixture(2, 100);
        let store = fixture.store();
        let walk = |concurrency| {
            let nested = store.join("nested");
            let mut removed = false;
            directory_inventory_fd_relative_walk(
                &store,
                SharedCacheScanLimits::default(),
                None,
                concurrency,
                |target| {
                    if matches!(target, SharedCacheScanOpenTarget::Child) && !removed {
                        removed = true;
                        fs::rename(&nested, store.join("..").join("moved-away")).unwrap();
                    }
                },
                &mut |_| Ok(()),
                &mut |_, _| Ok(()),
            )
        };
        let (inventory, counts) = walk(SharedCacheScanConcurrency::Concurrent).unwrap();
        assert_eq!(inventory, SharedCacheInventory::Complete { bytes: 0 });
        assert_eq!(counts.skipped, 1);
        fs::rename(fixture.cache_root.join("moved-away"), store.join("nested")).unwrap();
        assert!(walk(SharedCacheScanConcurrency::Exclusive).is_err());
    }
}
