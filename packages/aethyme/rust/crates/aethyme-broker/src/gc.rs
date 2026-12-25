//! Broker garbage collection: planning, the confirmed apply, the artifact
//! sweep and its background worker, and the GC lock they run under.

use crate::artifact_catalog::ArtifactWitness;
#[cfg(test)]
use crate::broker::WORKTREE_ROOT_MARKER;
use crate::broker::directory_size_without_following_links;
use crate::gates::same_gate_file_version as same_regular_file_version;
use crate::{
    Broker, BrokerOpError, GcApplyReport, GcArtifactCandidate, GcBlocker, GcBlockerSummary,
    GcCheckpointPinRelease, GcDeclinedArtifact, GcFileAction, GcFileCandidate,
    GcGateCacheCandidate, GcHealth, GcOrphanCandidate, GcPlan, GcPublicationExposureExpiry,
    GcRecoveryArchiveCandidate, GcRowCandidate, GcWorktreeBlockerSummary, GcWorktreeCandidate,
    GitRepo, RecoveryArchiveInventory, RetentionPolicy, SessionRetirementDeferredReason,
    load_retention_policy, load_retention_policy_report,
};
pub use background_priority::BackgroundPriority;
use rusqlite::OptionalExtension;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::io::{Read, Write};
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
pub(crate) use tree_removal::{
    PinnedTreeRemoval, TreeObjectIdentity, TreeRemoval, TreeRemovalError, remove_condemned_tree,
    remove_condemned_tree_with_progress_and_guard,
    remove_condemned_tree_with_progress_and_observed_file_bytes_and_guard,
};
pub use unattended_pacing::UnattendedPacingSummary;

pub(crate) mod background_priority;
mod discovery;
pub(crate) mod due_check;
mod journal;
#[cfg(test)]
mod journal_drift_tests;
mod lock;
mod metrics_log;
pub(crate) mod metrics_trim;
pub(crate) mod pass_pacing;
mod resume_backoff;
mod sweep_state;
mod tree_removal;
pub(crate) mod unattended_pacing;
mod worker_process;

use discovery::{
    AdmissionDue, ArtifactCandidates, ArtifactExclusions, ArtifactScan, BoundedArtifactDiscovery,
    artifact_witness_for_with_extras, collect_artifact_dirs_bounded,
    collect_artifact_dirs_bounded_with_opaque_ignored_roots, collect_artifact_dirs_with_extras,
    collect_artifact_scan, collect_artifact_scan_until, days_between, declined_artifacts,
    discover_ignored_directory_roots_bounded, is_real_directory, now_ms, overlaps_live_worktree,
    recovery_archive_disposition, sum_inode_estimates,
};
#[cfg(test)]
use discovery::{
    artifact_witness_for, collect_artifact_dirs, is_known_artifact_name,
    recovery_archive_minimum_age_elapsed,
};
pub(crate) use discovery::{cutoff, orphan_root_archive_refusal, utc_day_floor_ms};
pub use journal::GC_PLAN_SCHEMA_VERSION;
use journal::{
    GC_LEGACY_PLAN_SCHEMA_VERSION, GcJournal, MILLIS_PER_DAY, check_deadline, deadline_expired,
    gc_journal_age_reference_ms, gc_journal_schema_is_resumable, gc_recovery_action, load_journal,
    runtime_path, write_journal,
};
#[cfg(test)]
use journal::{
    archive_gc_journal_bytes, ensure_gc_journal_archive_directory,
    gc_journal_archive_budget_admits, gc_journal_archive_directory_scan_has_budget,
    gc_state_directory_identity, sync_gc_state_directory,
};
#[cfg(test)]
pub(crate) use lock::GcLockWaiterNotice;
use lock::wait_out_foreground_gc_lock_waiter;
#[cfg(test)]
use lock::{
    GC_LOCK_FILE_WRITE_GRACE, GC_LOCK_WAITER_NOTICE_MAX_AGE, GC_LOCK_WAITERS_DIR,
    gc_lock_waiters_dir,
};
pub(crate) use lock::{
    GC_LOCK_FOREGROUND_WAIT, GcLock, PostCloseCleanupWake, foreground_gc_lock_waiter,
    this_process_holds_gc_lock,
};
use metrics_log::{
    AnyJsonValue, JsonShape, MetricsRewrite, TimestampKey, TimestampValue, metric_row_verdict,
    metrics_rewrite, open_regular_file_nonblocking, repo_relative, retained_metric_bytes_until,
    sha256, sha256_file_until,
};
#[cfg(test)]
use metrics_log::{
    GC_FILE_READ_CHUNK_BYTES, leading_metric_row_timestamp, metric_row_timestamp,
    read_all_until_with_clock, retained_metric_bytes, sha256_reader_until_with_clock,
    validated_metric_row_timestamp,
};
use sweep_state::{
    ARTIFACT_SCAN_DEPTH, ARTIFACT_SWEEP_BLOCKED_PATHS_KEY,
    ARTIFACT_SWEEP_BLOCKED_PATHS_VALUE_MAX_BYTES, ARTIFACT_SWEEP_COALESCED_REQUESTS_KEY,
    ARTIFACT_SWEEP_CURSOR_KEY, ARTIFACT_SWEEP_DISCOVERY_ENTRY_BUDGET, ARTIFACT_SWEEP_EMPTY_LAP_KEY,
    ARTIFACT_SWEEP_EMPTY_LAP_REST_MS, ARTIFACT_SWEEP_IGNORED_DIR_INTERRUPTED_KEY,
    ARTIFACT_SWEEP_INTERRUPTED_KEY, ARTIFACT_SWEEP_INTERRUPTED_VALUE_MAX_BYTES,
    ARTIFACT_SWEEP_LAST_REPORT_KEY, ARTIFACT_SWEEP_LAST_REPORT_MAX_BYTES,
    ARTIFACT_SWEEP_LEGACY_SCALAR_MAX_BYTES, ARTIFACT_SWEEP_META_PREFIX,
    ARTIFACT_SWEEP_PACING_SUMMARY_KEY, ARTIFACT_SWEEP_POSTPONED_REASONS,
    ARTIFACT_SWEEP_PROGRESS_KEY, ARTIFACT_SWEEP_RECOVERY_COMPLETED_KEY,
    ARTIFACT_SWEEP_RECOVERY_REQUESTED_KEY, ARTIFACT_SWEEP_REST_UNTIL_KEY,
    ARTIFACT_SWEEP_RETRY_AFTER_KEY, ARTIFACT_SWEEP_STAMP_KEY, ARTIFACT_SWEEP_WORKER_MAX_DURATION,
    ARTIFACT_SWEEP_WORKER_MAX_PASSES, ARTIFACT_SWEEP_WORKER_NO_PROGRESS_PASSES,
    ARTIFACT_SWEEP_WORKER_RETRY_MS, ARTIFACT_SWEEP_WORKER_STATUS_KEY,
    AUTO_CHECKOUT_CLEANUP_WORKER_MAX_PASSES, AUTO_COMPACT_BACKFILL_COMPLETED_KEY,
    AUTO_COMPACT_BACKFILL_CURSOR_KEY, AUTO_COMPACT_BACKFILL_HIGH_WATER_KEY,
    AUTO_COMPACT_BACKFILL_REQUESTED_KEY, AUTO_COMPACT_BACKFILL_RETRY_AFTER_KEY,
    AUTO_COMPACT_POLICY_ENABLED_KEY, ArtifactSweepRemovalProgress, BlockedInterruptedPath,
    CHECKOUT_RETIREMENT_WORKER_BUDGET, ClosedSessionPages, HOST_DELETER_LOCK_FILE,
    HOST_WORKER_LOCK_FILE, InterruptedTreeState, RevokedInterruptedPath,
    SESSION_RETIREMENT_STATE_KEY, SESSION_RETIREMENT_STATE_VERSION, ScopedArtifactSweepWriter,
    SessionRetirementRequestState, artifact_sweep_budget_ms, artifact_sweep_budget_roots_for_scope,
    artifact_sweep_deadlines, artifact_sweep_discovery_entry_budget,
    artifact_sweep_headroom_threshold, artifact_sweep_worktree_roots_from_plan,
    bounded_artifact_diagnostic_path, decode_interrupted_ignored_directories,
    decode_interrupted_paths, empty_lap_step, encode_interrupted_ignored_directories,
    encode_interrupted_paths, foreground_checkout_cleanup_reserve, has_parent_dir_component,
    ignored_directory_sweep_policy_allows_checkout, ignored_listing_has_directory_root,
    interrupted_tree_state, persist_interrupted_ignored_directories, persist_interrupted_paths,
    prune_absent_interrupted_paths, revoke_interrupted_paths_under_root,
    scope_runs_checkout_cleanup, summarize_artifact_sweep_blockers,
};
#[cfg(test)]
use sweep_state::{
    ARTIFACT_SWEEP_BLOCKED_DIAGNOSTICS_MAX, ARTIFACT_SWEEP_INTERRUPTED_PATHS_MAX,
    artifact_sweep_discovery_entry_budget_from,
};
pub(crate) use sweep_state::{
    ARTIFACT_SWEEP_WORKER_ENV, ARTIFACT_WORKER_COALESCE_WINDOW,
    AUTO_CHECKOUT_CLEANUP_COMPLETED_KEY, AUTO_CHECKOUT_CLEANUP_REQUESTED_KEY,
    AUTO_CHECKOUT_CLEANUP_RETRY_AFTER_KEY, ArtifactSweepScope, MANUAL_GC_PLAN_BUDGET,
    RETIRE_LANE_ACTION, TRASH_CATCHUP_ACTION, TRASH_CATCHUP_WORKER_STARTED_ENV,
};
pub use sweep_state::{
    ArtifactSweepBlockerExample, ArtifactSweepBlockerSummary, ArtifactSweepLane,
    ArtifactSweepLastReport, ArtifactSweepLegacyUnscopedState, ArtifactSweepOutcome,
    ArtifactSweepReport, CheckoutTrashBacklog, HEALTH_CHECK_ARTIFACT_SCAN_BUDGET,
    TEST_ARTIFACT_SWEEP_DISCOVERY_ENTRIES_ENV, UNCLASSIFIED_ARTIFACT_REPORT_THRESHOLD_BYTES,
};
#[cfg(test)]
use worker_process::{
    ARTIFACT_SWEEP_WORKER_LOCK_RELPATH, artifact_sweep_worker_lock_file, newer_installed_pair,
};
#[cfg(test)]
pub(crate) use worker_process::{
    HARD_RETRY_BETWEEN_SLICES, acquire_artifact_sweep_worker_lock, git_child_wants_ordinary_io,
};
pub(crate) use worker_process::{
    HostDeleterSlot, HostWorkerSlot, artifact_worker_runtime_is_aligned,
    background_process_is_suppressed, current_io_policy, host_artifact_worker_is_running_in,
    install_unattended_deletion_pacing, lower_artifact_worker_priority,
    measurement_host_lock_directory, raise_retirement_lane_priority,
    raise_scheduled_sweep_priority, raise_trash_deleter_priority, set_storage_migration_io,
    set_trash_deleter_io_yield, take_artifact_sweep_worker_lock_after_handoff,
    trash_deleter_io_switch, try_artifact_sweep_worker_lock, try_host_artifact_worker_slot,
    wait_for_host_deleter_slot,
};
use worker_process::{
    artifact_worker_binaries, artifact_worker_process_is_suppressed,
    configure_artifact_worker_process_group, host_deleter_lock_directory,
    note_continuation_upgrade, real_broker_run_dir, running_worker_binaries, worker_retry_pending,
};

/// One cache pass of the detached worker holds the GC lock at most this
/// long. Paced removal made a single pass run for minutes, and every other
/// GC-lock user (checkout removal, a post-close wake, `start` at the checkout
/// limit) was locked out for all of it.
const ARTIFACT_WORKER_CACHE_PASS_SLICE: Duration = Duration::from_secs(30);

/// Between cache passes the worker sleeps this long with the GC lock
/// released, longer than the poll interval of a waiter such as `start` at
/// the checkout limit, so the waiter can take the lock.
const ARTIFACT_WORKER_GC_LOCK_YIELD: Duration = Duration::from_millis(500);

/// Under checkout capacity pressure the worker gives closed-checkout removal
/// a slice of up to this length, pacer waits included, before its cache work
/// and between cache passes, within the run's capacity allowance. A slice
/// ends as soon as a pass selects nothing, so only a slice that keeps
/// removing uses it all. It was 20 seconds, which one removal's pacer wait
/// (about 22 s for a 22,000-entry checkout) used up, so every slice removed
/// exactly one checkout.
const ARTIFACT_WORKER_CAPACITY_REMOVAL_SLICE: Duration = Duration::from_secs(120);

/// The budget of one removal pass inside a slice. Selection honors it and
/// revalidation checks it between its steps (a checkout that cannot be
/// revalidated in time is deferred). Not bounded by it: a revalidation step
/// already running (lease and gate checks, the cleanliness walk) and Git's
/// removal of the one checkout the pass started. Between passes the lock is
/// free.
const ARTIFACT_WORKER_CAPACITY_REMOVAL_PASS_BUDGET: Duration = Duration::from_secs(20);

/// Passes that remove nothing (the selected checkout was kept or deferred
/// at the last step) one slice may run before it stops.
const ARTIFACT_WORKER_CAPACITY_KEPT_ONLY_PASSES: usize = 4;

/// After a slice the pacer stopped because memory pressure outlasted its
/// pause budget: no capacity slice for the rest of this worker run or the
/// next ten minutes. Load never forces this back-off.
const ARTIFACT_WORKER_CAPACITY_REMOVAL_PRESSURE_RETRY_MS: i64 = 10 * 60_000;

/// Removals one slice makes once a pre-pass check found load (or Linux I/O
/// pressure) still elevated after its bounded wait: the slice proceeds,
/// throttled, and the next one runs at the normal cadence, no sooner than
/// [`ARTIFACT_WORKER_LOAD_THROTTLE_GAP_MS`].
const ARTIFACT_WORKER_LOAD_THROTTLED_REMOVALS: usize = 1;

/// After a slice that ran no pass because its bounded load wait left too
/// little of its budget: load alone never backs off longer than this.
const ARTIFACT_WORKER_LOAD_BLOCKED_RETRY_MS: i64 = 60_000;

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
const ARTIFACT_WORKER_LOAD_THROTTLE_GAP_MS: i64 = 30_000;

/// The shortest wait before the next slice after one that stopped
/// `memory_warning_throttled`: memory at the warning level allows one
/// checkout removal per slice and then a long gap, four times the load gap.
/// Critical memory pressure is the hard stop
/// ([`ARTIFACT_WORKER_CAPACITY_REMOVAL_PRESSURE_RETRY_MS`]).
const ARTIFACT_WORKER_MEMORY_WARNING_THROTTLE_GAP_MS: i64 = 120_000;

/// When the cache lane is due, capacity slices leave it at least this much
/// of every worker run: three 30-second cache passes.
const ARTIFACT_WORKER_CACHE_LANE_MIN: Duration = Duration::from_secs(90);

/// A removal slice shorter than this would only select; skip it.
const ARTIFACT_WORKER_CAPACITY_REMOVAL_MIN_SLICE: Duration = Duration::from_secs(5);

/// After a removal slice that removed nothing, capacity pressure alone does
/// not wake or occupy the worker again for this long.
const ARTIFACT_WORKER_CAPACITY_REMOVAL_RETRY_MS: i64 = 10 * 60_000;

/// After a slice that found the GC lock held before removing anything.
const ARTIFACT_WORKER_CAPACITY_REMOVAL_LOCK_BUSY_RETRY_MS: i64 = 60_000;

/// After a slice that made progress (the path index or the closed-checkout
/// cursor moved) but ran out of time before the lap ended: the rest of the
/// lap has not been judged, so it is not "nothing removable" yet.
const ARTIFACT_WORKER_CAPACITY_REMOVAL_LAP_RETRY_MS: i64 = 60_000;

/// After a slice that removed nothing but moved the lap forward without
/// ending it. The next cache-pass slice of the same worker run (about 30 s
/// later) continues the lap instead of skipping it for a minute.
const ARTIFACT_WORKER_CAPACITY_REMOVAL_LAP_PROGRESS_RETRY_MS: i64 = 20_000;

/// How long capacity pressure alone waits before the next removal slice:
/// none after a removal, briefly after a held lock (or a yield to a
/// foreground waiter) or a lap that progressed but did not end, and the full
/// back-off only once a lap ended (or could not progress) with nothing
/// removable.
fn capacity_removal_retry_ms(
    removed: usize,
    lock_busy: bool,
    lap_unfinished: bool,
    progressed: bool,
    selection_ran: bool,
) -> Option<i64> {
    if removed > 0 {
        None
    } else if lock_busy {
        Some(ARTIFACT_WORKER_CAPACITY_REMOVAL_LOCK_BUSY_RETRY_MS)
    } else if !selection_ran {
        // The budget ran out before one removal pass could start (counting
        // checkouts, for example): nothing was judged, so nothing is known to
        // be unremovable.
        Some(ARTIFACT_WORKER_CAPACITY_REMOVAL_LAP_RETRY_MS)
    } else if lap_unfinished && progressed {
        Some(ARTIFACT_WORKER_CAPACITY_REMOVAL_LAP_PROGRESS_RETRY_MS)
    } else {
        Some(ARTIFACT_WORKER_CAPACITY_REMOVAL_RETRY_MS)
    }
}

/// Why a capacity removal slice stopped.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CapacitySliceStop {
    /// It made its allowance of removals.
    Cap,
    /// Too little of its budget was left for another pass.
    Budget,
    /// Memory pressure outlasted the pacer's pause budget, before a pass or
    /// while paying for a removal.
    MemoryBackoff,
    /// Load (or Linux I/O pressure) stayed elevated through a pre-pass
    /// check's bounded wait: the slice made its throttled allowance of
    /// removals ([`ARTIFACT_WORKER_LOAD_THROTTLED_REMOVALS`]) and stopped;
    /// the next slice runs at the normal cadence, no sooner than
    /// [`ARTIFACT_WORKER_LOAD_THROTTLE_GAP_MS`].
    LoadThrottled,
    /// Memory pressure stayed at the warning level through a pre-pass
    /// check's bounded wait: the slice made its throttled allowance of
    /// removals ([`ARTIFACT_WORKER_LOAD_THROTTLED_REMOVALS`]) and stopped;
    /// the next slice waits at least
    /// [`ARTIFACT_WORKER_MEMORY_WARNING_THROTTLE_GAP_MS`], which a new
    /// landing does not shorten. Only critical memory pressure is
    /// `memory_backoff`.
    MemoryWarningThrottled,
    /// The slice's deadline cut a pacer wait short; the rest is owed before
    /// the next slice.
    SliceDeadline,
    /// A foreground command was waiting for the GC lock.
    YieldedToForeground,
    /// A pass selected nothing to remove and moved neither the lap cursor
    /// nor the priority lane on (or, under pressure, any pass that selected
    /// nothing).
    NothingSelected,
    /// Steady removal: a pass that selected nothing reached the end of the
    /// closed-checkout lap.
    LapComplete,
    /// Its allowance of passes that removed nothing ran out.
    KeptOnlyLimit,
    /// Another process held the GC lock.
    LockBusy,
    /// A pass or its bookkeeping failed.
    Failed,
    /// Git failed to remove checkouts `ARTIFACT_WORKER_CAPACITY_REMOVAL_FAILURES`
    /// times in this slice.
    RemovalFailures,
    /// Another repository's worker kept the host deleter slot through the
    /// bounded wait right before a removal; the removal was put off.
    HostDeleterBusy,
}

impl CapacitySliceStop {
    #[cfg(test)]
    pub(crate) const ALL: [Self; 14] = [
        Self::Cap,
        Self::Budget,
        Self::MemoryBackoff,
        Self::LoadThrottled,
        Self::MemoryWarningThrottled,
        Self::SliceDeadline,
        Self::YieldedToForeground,
        Self::NothingSelected,
        Self::LapComplete,
        Self::KeptOnlyLimit,
        Self::LockBusy,
        Self::Failed,
        Self::RemovalFailures,
        Self::HostDeleterBusy,
    ];

    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Cap => "cap",
            Self::Budget => "budget",
            Self::MemoryBackoff => "memory_backoff",
            Self::LoadThrottled => "load_throttled",
            Self::MemoryWarningThrottled => "memory_warning_throttled",
            Self::SliceDeadline => "slice_deadline",
            Self::YieldedToForeground => "yielded_to_foreground",
            Self::NothingSelected => "nothing_selected",
            Self::LapComplete => "lap_complete",
            Self::KeptOnlyLimit => "kept_only_limit",
            Self::LockBusy => "lock_busy",
            Self::Failed => "failed",
            Self::RemovalFailures => "removal_failures",
            Self::HostDeleterBusy => "host_deleter_busy",
        }
    }

    fn telemetry_phase(self) -> &'static str {
        match self {
            Self::Cap => "artifact_worker_capacity_removal_stop_cap",
            Self::Budget => "artifact_worker_capacity_removal_stop_budget",
            Self::MemoryBackoff => "artifact_worker_capacity_removal_stop_memory_backoff",
            Self::LoadThrottled => "artifact_worker_capacity_removal_stop_load_throttled",
            Self::MemoryWarningThrottled => {
                "artifact_worker_capacity_removal_stop_memory_warning_throttled"
            }
            Self::SliceDeadline => "artifact_worker_capacity_removal_stop_slice_deadline",
            Self::YieldedToForeground => {
                "artifact_worker_capacity_removal_stop_yielded_to_foreground"
            }
            Self::NothingSelected => "artifact_worker_capacity_removal_stop_nothing_selected",
            Self::LapComplete => "artifact_worker_capacity_removal_stop_lap_complete",
            Self::KeptOnlyLimit => "artifact_worker_capacity_removal_stop_kept_only_limit",
            Self::LockBusy => "artifact_worker_capacity_removal_stop_lock_busy",
            Self::Failed => "artifact_worker_capacity_removal_stop_failed",
            Self::RemovalFailures => "artifact_worker_capacity_removal_stop_removal_failures",
            Self::HostDeleterBusy => "artifact_worker_capacity_removal_stop_host_deleter_busy",
        }
    }
}

/// The retry a slice's stop forces on top of the lap-based one: memory
/// pressure that outlasted the pacer backs off ten minutes, a load-throttled
/// slice keeps the lap-based cadence but waits at least
/// [`ARTIFACT_WORKER_LOAD_THROTTLE_GAP_MS`], repeated Git removal
/// failures ten minutes and a failure one minute, whatever was removed; a
/// slice that removed nothing but kept checkouts at the last step waits at
/// least a minute; a pacer wait the slice deadline cut short is paid before
/// the next slice.
fn capacity_stop_retry_ms(
    stop: CapacitySliceStop,
    lap_retry_ms: Option<i64>,
    removed: usize,
    kept_only_passes: usize,
    unpaid: Duration,
) -> Option<i64> {
    let at_least = |retry: Option<i64>, floor: i64| Some(retry.unwrap_or(0).max(floor));
    let retry = match stop {
        CapacitySliceStop::MemoryBackoff => {
            return Some(ARTIFACT_WORKER_CAPACITY_REMOVAL_PRESSURE_RETRY_MS);
        }
        CapacitySliceStop::RemovalFailures => {
            return Some(ARTIFACT_WORKER_CAPACITY_REMOVAL_RETRY_MS);
        }
        CapacitySliceStop::Failed => at_least(
            lap_retry_ms,
            ARTIFACT_WORKER_CAPACITY_REMOVAL_LOCK_BUSY_RETRY_MS,
        ),
        CapacitySliceStop::LoadThrottled => {
            at_least(lap_retry_ms, ARTIFACT_WORKER_LOAD_THROTTLE_GAP_MS)
        }
        CapacitySliceStop::MemoryWarningThrottled => {
            at_least(lap_retry_ms, ARTIFACT_WORKER_MEMORY_WARNING_THROTTLE_GAP_MS)
        }
        CapacitySliceStop::SliceDeadline => at_least(
            lap_retry_ms,
            i64::try_from(unpaid.as_millis()).unwrap_or(i64::MAX).max(1),
        ),
        _ => lap_retry_ms,
    };
    if removed == 0 && kept_only_passes > 0 {
        at_least(retry, ARTIFACT_WORKER_CAPACITY_REMOVAL_LAP_RETRY_MS)
    } else {
        retry
    }
}

/// Git removal failures one slice tolerates before it stops.
const ARTIFACT_WORKER_CAPACITY_REMOVAL_FAILURES: usize = 2;

/// How long the GC lock stays free after a pass that held it for `held`.
/// After a pass in which Git deleted a checkout, at least as long (so a
/// removing slice holds it at most half the time). After a pass that only
/// judged, the fixed gap, long enough for a waiting command's poll: a
/// foreground command that wants the lock announces itself and the slice
/// yields to it before its next pass, so judging no longer sleeps as long
/// as it worked.
fn capacity_lock_gap(held: Duration, deleted: bool) -> Duration {
    if deleted {
        held.max(ARTIFACT_WORKER_GC_LOCK_YIELD)
    } else {
        ARTIFACT_WORKER_GC_LOCK_YIELD
    }
}

/// A capacity slice's combined report and its summary, both `None` when no
/// slice ran.
type CapacitySliceRun = (
    Option<crate::AutoCleanupReport>,
    Option<CapacitySliceSummary>,
);

/// What a capacity slice that ran tells its worker run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct CapacitySliceSummary {
    trigger: CheckoutRemovalTrigger,
    stop: CapacitySliceStop,
    /// The closed-checkout lap had groups left (or the inventory was not
    /// complete) when the slice ended.
    lap_unfinished: bool,
    inventory_unavailable: bool,
    /// The slice ran at least one removal pass.
    selection_ran: bool,
    /// Memory or load pressure kept the slice from selection.
    blocked: bool,
}

/// Whether a worker run takes another steady slice right after this one:
/// a steady slice that ran passes, stopped only because its own time or
/// removal allowance ran out (`budget`, `cap`, `kept_only_limit`), with the
/// lap unfinished and its inventory available. Memory pressure, load, a
/// foreground waiter, a held lock, failures, a pacer debt, the end of the
/// lap and a pass that moved nothing all end the run's slices; the run's
/// budget bounds the rest.
fn steady_slice_may_continue(summary: &CapacitySliceSummary) -> bool {
    summary.trigger == CheckoutRemovalTrigger::Steady
        && summary.selection_ran
        && !summary.blocked
        && summary.lap_unfinished
        && !summary.inventory_unavailable
        && matches!(
            summary.stop,
            CapacitySliceStop::Budget | CapacitySliceStop::Cap | CapacitySliceStop::KeptOnlyLimit
        )
}

/// The capacity removal time one worker run may spend across its slices:
/// with the cache lane due (its duration given), all but
/// `ARTIFACT_WORKER_CACHE_LANE_MIN` of that lane; otherwise the whole run.
fn capacity_allowance_per_run(cache_lane: Option<Duration>) -> Duration {
    cache_lane.map_or(ARTIFACT_SWEEP_WORKER_MAX_DURATION, |lane| {
        lane.saturating_sub(ARTIFACT_WORKER_CACHE_LANE_MIN)
    })
}

/// Limits of one capacity removal slice.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct CapacitySliceLimits {
    /// Removals one slice makes at most. Only removals count: a checkout
    /// judged and kept costs none of it.
    pub(crate) removals: usize,
    /// Passes that removed nothing one slice may run.
    pub(crate) kept_only_passes: usize,
    /// Wall time of the slice, pacer waits included.
    pub(crate) budget: Duration,
    /// Selection and revalidation budget of one removal pass.
    pub(crate) pass_budget: Duration,
    /// The cache lane time this worker run keeps from capacity slices,
    /// reported in the slice record.
    pub(crate) cache_lane_reserved: Duration,
}

impl CapacitySliceLimits {
    pub(crate) const WORKER: Self = Self {
        removals: ARTIFACT_WORKER_CAPACITY_REMOVALS_PER_SLICE,
        kept_only_passes: ARTIFACT_WORKER_CAPACITY_KEPT_ONLY_PASSES,
        budget: ARTIFACT_WORKER_CAPACITY_REMOVAL_SLICE,
        pass_budget: ARTIFACT_WORKER_CAPACITY_REMOVAL_PASS_BUDGET,
        cache_lane_reserved: Duration::ZERO,
    };

    /// These limits for a slice `trigger` ran: unchanged under capacity
    /// pressure; a steady slice keeps at most the steady allowance of
    /// removals, kept-only passes and wall time.
    pub(crate) fn for_trigger(self, trigger: CheckoutRemovalTrigger) -> Self {
        match trigger {
            CheckoutRemovalTrigger::Pressure => self,
            CheckoutRemovalTrigger::Steady => Self {
                removals: self.removals.min(ARTIFACT_WORKER_STEADY_REMOVALS_PER_SLICE),
                kept_only_passes: self
                    .kept_only_passes
                    .min(ARTIFACT_WORKER_STEADY_KEPT_ONLY_PASSES),
                budget: self.budget.min(ARTIFACT_WORKER_STEADY_REMOVAL_SLICE),
                ..self
            },
        }
    }
}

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

    fn selection(self) -> crate::auto_cleanup::RemovalSelection {
        match self {
            Self::Pressure => crate::auto_cleanup::RemovalSelection::Probe,
            Self::Steady => crate::auto_cleanup::RemovalSelection::Steady,
        }
    }

    fn telemetry_phase(self) -> &'static str {
        match self {
            Self::Pressure => "artifact_worker_capacity_removal_trigger_pressure",
            Self::Steady => "artifact_worker_capacity_removal_trigger_steady",
        }
    }
}

/// Removals one steady (no pressure) slice makes at most. With the minute
/// between slices that removed something, at most about 240 an hour, far
/// above the rate checkouts land at, while the pacer still bounds the I/O.
const ARTIFACT_WORKER_STEADY_REMOVALS_PER_SLICE: usize = 4;

/// Passes that removed nothing one steady slice may run.
const ARTIFACT_WORKER_STEADY_KEPT_ONLY_PASSES: usize = 2;

/// Wall time of one steady slice, pacer waits included.
const ARTIFACT_WORKER_STEADY_REMOVAL_SLICE: Duration = Duration::from_secs(60);

/// After a steady slice that removed something: the next one may run a
/// minute later, so more landed checkouts go at a gentle background rate.
const ARTIFACT_WORKER_STEADY_REMOVED_RETRY_MS: i64 = 60_000;

/// After a steady slice that removed nothing but moved the lap on without
/// reaching its end: the rest of the lap is judged a minute later instead of
/// waiting out the idle back-off.
const ARTIFACT_WORKER_STEADY_LAP_UNFINISHED_RETRY_MS: i64 = 60_000;

/// How long commands inside an agent sandbox leave a due worker to one
/// outside it. A worker inherits its caller's sandbox, where it can neither
/// list processes nor write the repository's Git directory, so it closes no
/// session and snapshots no checkout while it holds the host's only slot.
const SANDBOXED_WORKER_WAIT_MS: i64 = 15 * 60_000;

/// When a sandboxed command first left a due worker to another command, in
/// epoch milliseconds; empty once a worker was launched.
const SANDBOXED_WORKER_WAIT_KEY: &str = "artifact_worker.sandboxed_wait_since";

/// After the first steady slice in a row that reached the end of the lap
/// (or could not move it) with nothing removed.
const ARTIFACT_WORKER_STEADY_IDLE_RETRY_MS: i64 = 5 * 60_000;

/// The longest wait between steady slices that keep removing nothing.
const ARTIFACT_WORKER_STEADY_IDLE_RETRY_MAX_MS: i64 = 30 * 60_000;

const ARTIFACT_WORKER_STEADY_REMOVAL_RETRY_AFTER_KEY: &str =
    "gc.artifact_sweep.steady_removal_retry_after_ms";

/// Consecutive steady slices that removed nothing.
const ARTIFACT_WORKER_STEADY_REMOVAL_IDLE_STREAK_KEY: &str =
    "gc.artifact_sweep.steady_removal_idle_streak";

/// A steady retry no new landing shortens: a slice stopped by memory
/// pressure, failed removals, a failure or a held lock, or a worker run that
/// could not reach its slice. Load never sets it.
const ARTIFACT_WORKER_STEADY_REMOVAL_HARD_RETRY_AFTER_KEY: &str =
    "gc.artifact_sweep.steady_removal_hard_retry_after_ms";

/// When the last steady slice started; a cleanup request that became due
/// after it makes the next steady slice due at once.
const ARTIFACT_WORKER_STEADY_REMOVAL_LAST_RUN_KEY: &str =
    "gc.artifact_sweep.steady_removal_last_run_ms";

/// The wait after the `streak`-th consecutive steady slice that finished
/// the lap (or could not move it) with nothing removed: 5, 10, 20, then 30
/// minutes.
fn steady_idle_retry_ms(streak: u32) -> i64 {
    let doublings = streak.saturating_sub(1).min(3);
    (ARTIFACT_WORKER_STEADY_IDLE_RETRY_MS << doublings)
        .min(ARTIFACT_WORKER_STEADY_IDLE_RETRY_MAX_MS)
}

/// The wait before the next steady slice, before the stop's own floor
/// ([`capacity_stop_retry_ms`]): a minute after a removal, the short lock
/// back-off when the GC lock was contended, a minute while the lap is
/// unfinished and still moving, otherwise (the lap ended, or did not move)
/// the idle ladder.
fn steady_removal_retry_ms(
    removed: usize,
    lock_contended: bool,
    lap_idle: bool,
    idle_streak: u32,
) -> i64 {
    if removed > 0 {
        ARTIFACT_WORKER_STEADY_REMOVED_RETRY_MS
    } else if lock_contended {
        ARTIFACT_WORKER_CAPACITY_REMOVAL_LOCK_BUSY_RETRY_MS
    } else if !lap_idle {
        ARTIFACT_WORKER_STEADY_LAP_UNFINISHED_RETRY_MS
    } else {
        steady_idle_retry_ms(idle_streak)
    }
}

/// Whether a steady slice that removed nothing counts toward the idle
/// back-off: its passes reached the end of the lap, or none of them moved
/// the lap cursor or judged anything (an inventory that cannot progress must
/// not wake the worker every minute).
fn steady_slice_lap_idle(lap_completed: bool, lap_progressed: bool) -> bool {
    lap_completed || !lap_progressed
}

/// What a steady pass that selected nothing does next: stop at the end of
/// the lap, go on while it moved the lap cursor or judged a checkout (each
/// judged group is behind the cursor or in the priority memo, so the next
/// pass judges others), and stop otherwise.
fn steady_pass_continues(
    lap_ended: bool,
    cursor_moved: bool,
    examined: usize,
) -> Option<CapacitySliceStop> {
    if lap_ended {
        Some(CapacitySliceStop::LapComplete)
    } else if cursor_moved || examined > 0 {
        None
    } else {
        Some(CapacitySliceStop::NothingSelected)
    }
}

/// Whether a capacity slice that has removal allowance left stops before
/// its next pass, given the budget left and whether a foreground command
/// waits for the GC lock (read only when the slice would otherwise go on).
fn capacity_slice_stop_before_pass(
    remaining: Duration,
    foreground_waiting: impl FnOnce() -> bool,
) -> Option<CapacitySliceStop> {
    if remaining < ARTIFACT_WORKER_CAPACITY_REMOVAL_MIN_SLICE {
        Some(CapacitySliceStop::Budget)
    } else if foreground_waiting() {
        Some(CapacitySliceStop::YieldedToForeground)
    } else {
        None
    }
}

/// Whether a capacity slice reached selection: it ran a removal pass, or it
/// found the GC lock held (another pass was selecting).
fn capacity_slice_selection_ran(passes: usize, lock_busy: bool) -> bool {
    passes > 0 || lock_busy
}

/// Whether a slice that removed nothing also moved nothing: it never reached
/// selection, or its inventory stayed unavailable without the path index or
/// cursor advancing. Only such slices back off past one minute; one whose
/// inventory work progressed retries in a minute.
fn slice_made_no_progress(
    removed: usize,
    selection_ran: bool,
    inventory_unavailable: bool,
    progressed: bool,
) -> bool {
    removed == 0 && (!selection_ran || (inventory_unavailable && !progressed))
}

/// Which pressure a capacity slice saw: memory (it waited for it, or it
/// stopped the slice) and load (or Linux I/O pressure: it waited for it, or
/// a pre-pass check proceeded throttled).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct SlicePressure {
    pub(crate) memory: bool,
    pub(crate) load: bool,
}

impl SlicePressure {
    /// `pressure_seen` in the slice record: `memory`, `load`,
    /// `memory_and_load`, or absent when the slice saw none.
    pub(crate) fn as_str(self) -> Option<&'static str> {
        match (self.memory, self.load) {
            (true, true) => Some("memory_and_load"),
            (true, false) => Some("memory"),
            (false, true) => Some("load"),
            (false, false) => None,
        }
    }
}

/// Which pressure kept a slice that removed nothing from ever reaching
/// selection, only when pressure is what actually prevented its pass:
/// memory when it stopped the slice (`stop` `memory_backoff`); load when
/// the slice reached the pre-pass check with at least the minimum slice
/// left (`remaining_at_check`), saw load, and then stopped for budget, so
/// the bounded load wait is what left too little for a pass. `None` when
/// the slice reached selection, saw no pressure, or stopped for another
/// reason: a budget spent on counting or other pre-selection work before
/// the check (under permanent load every slice sees load, so seeing it
/// proves nothing) or a failed pass keeps its own classification.
fn capacity_slice_blocked_by_pressure(
    removed: usize,
    selection_ran: bool,
    stop: CapacitySliceStop,
    remaining_at_check: Option<Duration>,
    pressure: SlicePressure,
) -> Option<SliceBlockedBy> {
    if removed > 0 || selection_ran {
        None
    } else if stop == CapacitySliceStop::MemoryBackoff {
        Some(SliceBlockedBy::Memory)
    } else if stop == CapacitySliceStop::Budget
        && pressure.load
        && remaining_at_check
            .is_some_and(|remaining| remaining >= ARTIFACT_WORKER_CAPACITY_REMOVAL_MIN_SLICE)
    {
        Some(SliceBlockedBy::Load)
    } else {
        None
    }
}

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
    static WORKER_RUN_TALLY: std::cell::Cell<Option<(Instant, WorkerRunTally)>> =
        const { std::cell::Cell::new(None) };
}

/// Add one slice to the tally of the worker run started at
/// `worker_started` and return the run's tally so far.
fn tally_worker_run_slice(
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
fn percent_of(part: Duration, whole: Duration) -> u64 {
    if whole.is_zero() {
        return 0;
    }
    let percent = part.as_nanos().saturating_mul(100) / whole.as_nanos();
    u64::try_from(percent).unwrap_or(100).min(100)
}

/// What kept a slice from selection; see
/// [`capacity_slice_blocked_by_pressure`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SliceBlockedBy {
    Memory,
    Load,
}

/// The retry after a slice pressure kept from selection: ten minutes for
/// memory, a minute for load alone.
fn pressure_blocked_retry_ms(blocked_by: SliceBlockedBy) -> i64 {
    match blocked_by {
        SliceBlockedBy::Memory => ARTIFACT_WORKER_CAPACITY_REMOVAL_PRESSURE_RETRY_MS,
        SliceBlockedBy::Load => ARTIFACT_WORKER_LOAD_BLOCKED_RETRY_MS,
    }
}

/// Consecutive slices that ran out of time before selection, or whose
/// inventory stayed unavailable without progress.
const ARTIFACT_WORKER_CAPACITY_REMOVAL_OUT_OF_TIME_STREAK_KEY: &str =
    "gc.artifact_sweep.capacity_removal_out_of_time_streak";

/// The wait after the `streak`-th consecutive slice that never reached
/// selection: 1, 2, 4, 8 minutes, then the ten-minute back-off.
fn out_of_time_retry_ms(streak: u32) -> i64 {
    let doublings = streak.saturating_sub(1).min(4);
    (ARTIFACT_WORKER_CAPACITY_REMOVAL_LAP_RETRY_MS << doublings)
        .min(ARTIFACT_WORKER_CAPACITY_REMOVAL_RETRY_MS)
}

/// Removals one slice makes at most, each followed by its pacer charge. The
/// slice budget bounds it first (about four 22,000-entry checkouts in 120 s
/// at the default rate); the cap bounds a slice of small checkouts.
const ARTIFACT_WORKER_CAPACITY_REMOVALS_PER_SLICE: usize = 12;

const ARTIFACT_WORKER_CAPACITY_REMOVAL_RETRY_AFTER_KEY: &str =
    "gc.artifact_sweep.capacity_removal_retry_after_ms";

/// The deadline budget of one cache pass: what is left of the cache lane,
/// at most one slice, so the pass releases the GC lock in time.
fn artifact_worker_cache_pass_budget(remaining: Option<Duration>) -> Duration {
    remaining.map_or(ARTIFACT_WORKER_CACHE_PASS_SLICE, |remaining| {
        remaining.min(ARTIFACT_WORKER_CACHE_PASS_SLICE)
    })
}

/// Cache work yields this part of the singleton worker's total budget to an
/// independently requested whole-checkout cleanup pass.
const AUTO_CHECKOUT_CLEANUP_WORKER_RESERVE: Duration = Duration::from_secs(60);

/// The detached worker gives an opt-in compact archive its own admission
/// window. Foreground sweeps never archive checkout content.
const AUTO_COMPACT_CHECKOUT_WORKER_RESERVE: Duration = Duration::from_secs(90);

/// An archive may start with less than its nominal lane reservation, but it
/// still needs the full cleanup helper minimum after fresh index work.
const AUTO_COMPACT_CHECKOUT_WORKER_ADMISSION_MINIMUM: Duration =
    crate::auto_cleanup::AUTO_COMPACTION_MIN_BUDGET;

const AUTO_COMPACT_CHECKOUT_RETRY_MS: i64 = 10 * 60_000;

const AUTO_COMPACT_BACKFILL_RETRY_MS: i64 = 60_000;

const AUTO_COMPACT_CHECKOUT_BATCH_SIZE: usize = 8;

const AUTO_COMPACT_BACKFILL_PAGE_SIZE: usize = 32;

/// The compaction lane reuses a complete cleanup cohort index and rewinds a
/// full filesystem re-verification lap at most this often, so path changes
/// SQLite does not see (a retargeted symlink, a remount) are still picked up.
/// Removal never depends on this: it re-audits every alias under the
/// lifecycle claim.
const CLEANUP_COHORT_FULL_LAP_INTERVAL: Duration = Duration::from_secs(6 * 60 * 60);

/// `<alias_refresh_generation>:<ms>`: the complete lap the compaction lane
/// last saw and when it first saw it.
const CLEANUP_COHORT_LAP_VERIFIED_KEY: &str = "gc.artifact_sweep.cleanup_cohort_lap_verified";

/// Unresolved index rows one compaction pass marks dirty to re-resolve.
const CLEANUP_COHORT_UNRESOLVED_RETRY_ROWS: usize = 32;

/// The compaction lane's cohort-index catch-up walks for at most this long,
/// before (not out of) the compaction pass's own budget. It holds no lock
/// and deletes nothing, and every page is paced.
const COMPACT_INDEX_CATCH_UP_BUDGET: Duration = Duration::from_secs(30);

/// Where the next window of unresolved index rows to consider starts.
const CLEANUP_COHORT_UNRESOLVED_CURSOR_KEY: &str =
    "gc.artifact_sweep.cleanup_cohort_unresolved_cursor";

/// One unresolved index row is re-resolved at most this often.
const CLEANUP_COHORT_UNRESOLVED_RETRY_INTERVAL: Duration = Duration::from_secs(30 * 60);

/// Unresolved index rows one pass reads to choose retries from.
const CLEANUP_COHORT_UNRESOLVED_SCAN_ROWS: usize = 1_024;

/// JSON map of session id to when the compaction lane last queued that
/// unresolved index row for re-resolution.
const CLEANUP_COHORT_UNRESOLVED_RETRIED_KEY: &str =
    "gc.artifact_sweep.cleanup_cohort_unresolved_retried";

/// Whether `interval` ms have passed since `at`. A time in the future (the
/// clock stepped back) counts as elapsed, so it never holds a retry or a
/// re-verification off for longer than the interval.
fn interval_elapsed(at: i64, now: i64, interval: i64) -> bool {
    at > now || now.saturating_sub(at) >= interval
}

fn cleanup_cohort_full_lap_interval_ms() -> i64 {
    i64::try_from(CLEANUP_COHORT_FULL_LAP_INTERVAL.as_millis()).unwrap_or(i64::MAX)
}

/// The detached worker's heavy lanes are not due this soon after boot.
const ARTIFACT_WORKER_POST_BOOT_HOLD: Duration = Duration::from_secs(10 * 60);

/// Shortens [`ARTIFACT_WORKER_POST_BOOT_HOLD`] to this many milliseconds; it
/// can never lengthen it. `0` turns the hold off.
const ARTIFACT_WORKER_POST_BOOT_HOLD_ENV: &str = "AETHYME_ARTIFACT_WORKER_POST_BOOT_HOLD_MS";

#[cfg(test)]
thread_local! {
    /// Test seam: the host uptime the post-boot hold sees. Unset, tests see
    /// no uptime and so no hold, whenever the test machine booted.
    static POST_BOOT_UPTIME_FOR_TEST: std::cell::Cell<Option<Duration>> =
        const { std::cell::Cell::new(None) };
}

/// The post-boot hold: the default, or shorter when `value` (the
/// environment override) names fewer milliseconds.
fn artifact_worker_post_boot_hold(value: Option<&str>) -> Duration {
    value
        .and_then(|value| value.trim().parse::<u64>().ok())
        .map(Duration::from_millis)
        .map_or(ARTIFACT_WORKER_POST_BOOT_HOLD, |hold| {
            hold.min(ARTIFACT_WORKER_POST_BOOT_HOLD)
        })
}

/// What is left of `hold` after `uptime`; `None` when the hold is over or
/// the uptime is unknown (an unsupported platform skips the hold).
fn post_boot_hold_remaining(uptime: Option<Duration>, hold: Duration) -> Option<Duration> {
    hold.checked_sub(uptime?)
        .filter(|remaining| !remaining.is_zero())
}

/// How long ago the host booted: `kern.boottime` on macOS, `btime` in
/// `/proc/stat` on Linux, unknown elsewhere or when the clock is behind it.
#[cfg(not(test))]
fn host_uptime() -> Option<Duration> {
    let boot = u64::try_from(crate::git_maintenance_lock::os_boot_unix_seconds()?).ok()?;
    let now = SystemTime::now().duration_since(UNIX_EPOCH).ok()?.as_secs();
    now.checked_sub(boot).map(Duration::from_secs)
}

#[cfg(test)]
fn host_uptime() -> Option<Duration> {
    POST_BOOT_UPTIME_FOR_TEST.with(std::cell::Cell::get)
}

#[cfg(test)]
thread_local! {
    /// Test seam: let the worker lanes run in a test process, which has no
    /// worker environment, an ephemeral temporary repository and no
    /// installed runtime pair.
    static WORKER_LANE_GATES_OPEN_FOR_TEST: std::cell::Cell<bool> =
        const { std::cell::Cell::new(false) };
}

#[cfg(test)]
type CohortIndexReadHook = Box<dyn FnOnce(&mut Broker)>;

#[cfg(test)]
thread_local! {
    /// Test seam: runs once right after the compaction lane reads the
    /// cohort index state, as another walker would between that read and
    /// the walk.
    static AFTER_COHORT_INDEX_READ_FOR_TEST: std::cell::RefCell<Option<CohortIndexReadHook>> =
        const { std::cell::RefCell::new(None) };
}

#[cfg(test)]
fn worker_lane_gates_open_for_test() -> bool {
    WORKER_LANE_GATES_OPEN_FOR_TEST.with(std::cell::Cell::get)
}

#[cfg(not(test))]
fn worker_lane_gates_open_for_test() -> bool {
    false
}

/// What remains of the post-boot hold now, if any.
fn artifact_worker_post_boot_hold_now() -> Option<Duration> {
    post_boot_hold_remaining(
        host_uptime(),
        artifact_worker_post_boot_hold(
            std::env::var(ARTIFACT_WORKER_POST_BOOT_HOLD_ENV)
                .ok()
                .as_deref(),
        ),
    )
}

fn artifact_worker_cache_lane_duration(
    checkout_cleanup_due: bool,
    compact_checkout_due: bool,
    session_retirement_due: bool,
) -> Duration {
    let mut reserve = Duration::ZERO;
    if checkout_cleanup_due {
        reserve = reserve.saturating_add(AUTO_CHECKOUT_CLEANUP_WORKER_RESERVE);
    }
    // Always keep one retirement tranche after the cache lane for requests
    // that arrive while this singleton worker is busy. When retirement is
    // already due, keep a second tranche for the pre-cache pass.
    reserve = reserve.saturating_add(SESSION_RETIREMENT_WORKER_RESERVE);
    if session_retirement_due {
        reserve = reserve.saturating_add(SESSION_RETIREMENT_WORKER_RESERVE);
    }
    if compact_checkout_due {
        reserve = reserve.saturating_add(AUTO_COMPACT_CHECKOUT_WORKER_RESERVE);
    }
    ARTIFACT_SWEEP_WORKER_MAX_DURATION.saturating_sub(reserve)
}

/// Spend one worker admission on several fresh candidate checks, while keeping
/// the full archive reserve before each attempt. `false` leaves later rows due.
fn run_compact_checkout_candidates<T, E>(
    candidates: &[T],
    mut remaining: impl FnMut() -> Duration,
    mut attempt: impl FnMut(&T) -> Result<(), E>,
) -> Result<bool, E> {
    for candidate in candidates.iter().take(AUTO_COMPACT_CHECKOUT_BATCH_SIZE) {
        if remaining() < crate::auto_cleanup::AUTO_COMPACTION_MIN_BUDGET {
            return Ok(false);
        }
        attempt(candidate)?;
    }
    Ok(true)
}

fn compact_checkout_worker_pass_budget(
    remaining: Duration,
    checkout_cleanup_due: bool,
) -> Option<Duration> {
    // The 90-second reserve caps scheduling; admission needs only enough
    // budget to preserve the full archive minimum after fresh index work.
    let cleanup_reserve = if checkout_cleanup_due {
        AUTO_CHECKOUT_CLEANUP_WORKER_RESERVE
    } else {
        Duration::ZERO
    };
    let compact_lane_remaining = remaining.saturating_sub(cleanup_reserve);
    (compact_lane_remaining >= AUTO_COMPACT_CHECKOUT_WORKER_ADMISSION_MINIMUM)
        .then_some(compact_lane_remaining.min(AUTO_COMPACT_CHECKOUT_WORKER_RESERVE))
}

fn compact_checkout_pending_is_due(
    backfill_pending: bool,
    backfill_retry_after_ms: Option<i64>,
    next_outbox_due_ms: Option<i64>,
    now: i64,
) -> bool {
    (backfill_pending && backfill_retry_after_ms.is_none_or(|retry| retry <= now))
        || next_outbox_due_ms.is_some_and(|due| due <= now)
}

/// Each whole-checkout pass has its own bounded tranche; the cursor resumes
/// after candidates inspected before this deadline.
const AUTO_CHECKOUT_CLEANUP_WORKER_PASS_BUDGET: Duration = Duration::from_secs(30);

/// A due session-retirement request keeps its own tranche in the detached
/// worker, even when the physical checkout-cleanup lane is cooling down.
const SESSION_RETIREMENT_WORKER_RESERVE: Duration = Duration::from_secs(30);

const SESSION_RETIREMENT_WORKER_PASS_BUDGET: Duration = Duration::from_secs(30);

/// Wall time one background worker run may spend on session retirement, in
/// passes of at most [`SESSION_RETIREMENT_WORKER_PASS_BUDGET`]. A database-only
/// decline or a memo hit costs milliseconds and an abandonment-window close
/// tens of milliseconds; a full landed proof costs the content search (2.5 to
/// 27 s measured) plus a worktree scan and at most one throttled open-file
/// observation. Two minutes per run covers roughly ten full proofs, or
/// hundreds of cheap judgements, so about 280 open sessions are examined
/// within an hour of worker runs. Each pass still yields to a waiting
/// foreground GC command and stops on critical memory pressure (the
/// warning level only slows it).
const SESSION_RETIREMENT_WORKER_RUN_BUDGET: Duration = Duration::from_secs(120);

// One pass can inspect up to 128 open sessions. Keep serialized report size
// bounded even when every inspected session has an unresolved reason.
const SESSION_RETIREMENT_WORKER_MAX_PASSES: usize = 16;

const SESSION_RETIREMENT_WORKER_RETRY_MS: i64 = 10 * 60_000;

/// How long a retirement pass waits for the GC lock before it gives up the
/// rest of its tranche. A foreground command's inline pass holds the lock
/// for a fraction of a second; giving up at once used to defer retirement
/// for ten minutes whenever a run started next to one.
const SESSION_RETIREMENT_GC_LOCK_WAIT: Duration = Duration::from_secs(5);

const SESSION_RETIREMENT_GC_LOCK_POLL: Duration = Duration::from_millis(100);

/// After a retirement pass that found the GC lock held through its wait.
const SESSION_RETIREMENT_LOCK_BUSY_RETRY_MS: i64 = 60_000;

/// The retirement share of a worker run with `remaining` of the run left:
/// up to [`SESSION_RETIREMENT_WORKER_RUN_BUDGET`], and never less than
/// [`SESSION_RETIREMENT_WORKER_RESERVE`], whatever the removal lane before it
/// used, failed or overran.
fn worker_retirement_run_budget(remaining: Duration) -> Duration {
    remaining
        .min(SESSION_RETIREMENT_WORKER_RUN_BUDGET)
        .max(SESSION_RETIREMENT_WORKER_RESERVE)
}

/// A general foreground sweep reserves up to one cleanup-worker pass for
/// whole-checkout work, while leaving at least half of the pass for caches.
const AUTO_CHECKOUT_CLEANUP_FOREGROUND_RESERVE: Duration = AUTO_CHECKOUT_CLEANUP_WORKER_PASS_BUDGET;

/// Broker open checks only for rotation-debt control entries. A small bound
/// keeps this crash-gap probe cheap even when the shared cache root is wide.
const PREPARATION_ROTATION_DEBT_PROBE_MAX_ENTRIES: usize = 512;

const PREPARATION_ROTATION_DEBT_PROBE_BUDGET: Duration = Duration::from_millis(20);

/// Most a broker open may spend on the artifact sweep, whatever the policy
/// budget or disk pressure. Broker open runs before every command, including
/// the agent hook on every tool call; a larger or pressure-scaled pass belongs
/// to commands that are about reclaiming disk (`gc sweep`, `finish`).
pub const INLINE_ARTIFACT_SWEEP_BUDGET_MS: u64 = 250;

/// Minimum spacing between inline continuations of an unfinished sweep,
/// before the pressure divisor (so hourly-cadence pressure resumes about every
/// 25 seconds rather than on every command).
const INLINE_PARTIAL_PASS_SPACING_MS: i64 = 10 * 60_000;

thread_local! {
    /// The lane outcome of this thread's last artifact sweep pass, read by
    /// the explicit sweep right after its own pass on the same thread.
    static LAST_ARTIFACT_SWEEP_LANE: std::cell::Cell<ArtifactSweepLane> =
        const { std::cell::Cell::new(ArtifactSweepLane::Ran) };
}

fn note_artifact_sweep_lane(lane: ArtifactSweepLane) {
    LAST_ARTIFACT_SWEEP_LANE.with(|cell| cell.set(lane));
}

fn last_artifact_sweep_lane() -> ArtifactSweepLane {
    LAST_ARTIFACT_SWEEP_LANE.with(std::cell::Cell::get)
}

impl<'de> serde::de::Visitor<'de> for JsonShape {
    type Value = Option<i64>;

    fn expecting(&self, formatter: &mut std::fmt::Formatter) -> std::fmt::Result {
        formatter.write_str("any JSON value")
    }

    fn visit_bool<E: serde::de::Error>(self, _: bool) -> Result<Option<i64>, E> {
        Ok(None)
    }

    fn visit_i64<E: serde::de::Error>(self, value: i64) -> Result<Option<i64>, E> {
        Ok(self.integer(Some(value)))
    }

    fn visit_u64<E: serde::de::Error>(self, value: u64) -> Result<Option<i64>, E> {
        // `Number::as_i64` on a positive integer: only up to `i64::MAX`.
        Ok(self.integer(i64::try_from(value).ok()))
    }

    fn visit_f64<E: serde::de::Error>(self, _: f64) -> Result<Option<i64>, E> {
        // `Number::as_i64` on a float is `None`, `-0` (parsed as a float)
        // included. An out-of-range float never gets here: the parse fails.
        Ok(None)
    }

    fn visit_str<E: serde::de::Error>(self, _: &str) -> Result<Option<i64>, E> {
        // Reached only after `serde_json` parsed the string as a `str`, which
        // validates UTF-8 and surrogate escapes as it does for `Value`.
        Ok(None)
    }

    fn visit_unit<E: serde::de::Error>(self) -> Result<Option<i64>, E> {
        Ok(None)
    }

    fn visit_none<E: serde::de::Error>(self) -> Result<Option<i64>, E> {
        Ok(None)
    }

    fn visit_some<D: serde::Deserializer<'de>>(
        self,
        deserializer: D,
    ) -> Result<Option<i64>, D::Error> {
        deserializer.deserialize_any(self)
    }

    fn visit_seq<A: serde::de::SeqAccess<'de>>(self, mut seq: A) -> Result<Option<i64>, A::Error> {
        while seq.next_element::<AnyJsonValue>()?.is_some() {}
        Ok(None)
    }

    fn visit_map<A: serde::de::MapAccess<'de>>(self, mut map: A) -> Result<Option<i64>, A::Error> {
        let mut timestamp = None;
        match self {
            Self::Row => {
                while let Some(TimestampKey(is_timestamp)) = map.next_key::<TimestampKey>()? {
                    if is_timestamp {
                        // A later duplicate replaces an earlier one, as in
                        // `Value`'s map.
                        timestamp = map.next_value::<TimestampValue>()?.0;
                    } else {
                        map.next_value::<AnyJsonValue>()?;
                    }
                }
            }
            Self::Timestamp | Self::Any => {
                while map.next_key::<TimestampKey>()?.is_some() {
                    map.next_value::<AnyJsonValue>()?;
                }
            }
        }
        Ok(timestamp)
    }
}

/// The outcome of one reviewed file step during apply.
#[derive(Debug, Clone, PartialEq, Eq)]
enum GcFileStep {
    /// Done, or already in the reviewed end state.
    Completed { reclaimed_bytes: u64 },
    /// Retained on purpose and dropped from the journal, with the reason the
    /// apply report names. Nothing was deleted or rewritten.
    Skipped { reason: String },
    /// An I/O failure; the step stays first in the journal for a later run.
    Stopped { failure: String },
}

/// Delete a reviewed gate log only while its content still has the reviewed
/// hash. A changed file is retained and skipped, never deleted: deletion on a
/// mismatched hash would remove bytes nobody reviewed.
fn delete_reviewed_file(path: &Path, candidate: &GcFileCandidate) -> GcFileStep {
    let (before, after) = (candidate.bytes_before, candidate.bytes_after);
    let reclaimed_bytes = before.saturating_sub(after);
    let bytes = match std::fs::read(path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return GcFileStep::Completed { reclaimed_bytes };
        }
        Err(error) => {
            return GcFileStep::Stopped {
                failure: format!("{}: {error}", candidate.path),
            };
        }
    };
    let observed = sha256(&bytes);
    if observed != candidate.before_sha256 {
        crate::phase_telemetry::add("gc_file_skipped_drifted", Duration::ZERO);
        return GcFileStep::Skipped {
            reason: format!(
                "content changed since the plan was reviewed (expected sha256 {}, observed {observed}); it was retained, not deleted",
                candidate.before_sha256
            ),
        };
    }
    match std::fs::remove_file(path) {
        Ok(()) => GcFileStep::Completed { reclaimed_bytes },
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            GcFileStep::Completed { reclaimed_bytes }
        }
        Err(error) => GcFileStep::Stopped {
            failure: format!("{}: {error}", candidate.path),
        },
    }
}

/// Trim the command metrics log to the reviewed cutoff. The reviewed thing is
/// "drop rows older than the cutoff", which the digest binds through the age
/// anchor and `command_metrics_days`; the plan's hashes describe the bytes it
/// saw and are not compared, because every command appends a row. Journals
/// written before this rule carry the same candidate and resume the same way.
/// `spare` is an unattended trim's resumable temporary, which this trim's
/// stale-temporary sweep keeps.
fn trim_reviewed_metrics_log(
    main_root: &Path,
    path: &Path,
    candidate: &GcFileCandidate,
    cutoff: i64,
    spare: Option<&Path>,
) -> GcFileStep {
    use metrics_trim::MetricsTrim;

    if candidate.path != crate::retention::COMMAND_METRICS_LOG {
        crate::phase_telemetry::add("gc_file_skipped_drifted", Duration::ZERO);
        return GcFileStep::Skipped {
            reason: "GC rewrites only the command metrics log; this rewrite was retained".into(),
        };
    }
    let outcome = match metrics_trim::trim_expired_rows(main_root, path, cutoff, spare) {
        Ok(outcome) => outcome,
        Err(error) => {
            return GcFileStep::Stopped {
                failure: format!("{}: {error}", candidate.path),
            };
        }
    };
    let (attempts, stale_temporaries) = match &outcome {
        MetricsTrim::Trimmed {
            attempts,
            stale_temporaries_removed,
            ..
        }
        | MetricsTrim::NothingExpired {
            attempts,
            stale_temporaries_removed,
        } => (*attempts, *stale_temporaries_removed),
        MetricsTrim::SkippedConcurrentAppend { attempts } => (*attempts, 0),
        MetricsTrim::Missing | MetricsTrim::LockUnavailable(_) | MetricsTrim::Refused(_) => (1, 0),
    };
    for _ in 1..attempts {
        crate::phase_telemetry::add("gc_metrics_trim_retried", Duration::ZERO);
    }
    for _ in 0..stale_temporaries {
        crate::phase_telemetry::add("gc_metrics_trim_stale_temporary_removed", Duration::ZERO);
    }
    match outcome {
        MetricsTrim::Trimmed {
            bytes_before,
            bytes_after,
            recovered_tail_bytes,
            ..
        } => {
            if recovered_tail_bytes > 0 {
                crate::phase_telemetry::add("gc_metrics_trim_tail_recovered", Duration::ZERO);
            }
            GcFileStep::Completed {
                reclaimed_bytes: bytes_before.saturating_sub(bytes_after),
            }
        }
        MetricsTrim::NothingExpired { .. } | MetricsTrim::Missing => {
            GcFileStep::Completed { reclaimed_bytes: 0 }
        }
        MetricsTrim::SkippedConcurrentAppend { attempts } => {
            crate::phase_telemetry::add(
                "gc_metrics_trim_skipped_concurrent_append",
                Duration::ZERO,
            );
            GcFileStep::Skipped {
                reason: format!(
                    "rows were appended concurrently on each of {attempts} attempts; nothing was removed or lost, and the next GC plan proposes this trim again"
                ),
            }
        }
        // Skipped, not stopped: a lock that cannot be taken here will not be
        // takeable on the next run either, and must not pin the journal.
        MetricsTrim::LockUnavailable(reason) => {
            crate::phase_telemetry::add("gc_metrics_trim_lock_unavailable", Duration::ZERO);
            GcFileStep::Skipped { reason }
        }
        MetricsTrim::Refused(reason) => {
            crate::phase_telemetry::add("gc_file_skipped_drifted", Duration::ZERO);
            GcFileStep::Skipped { reason }
        }
    }
}

fn scoped_artifact_sweep_key(namespace: &str, legacy_key: &str) -> String {
    let suffix = legacy_key
        .strip_prefix(ARTIFACT_SWEEP_META_PREFIX)
        .unwrap_or(legacy_key);
    format!("gc.artifact_sweep.v2.{namespace}.{suffix}")
}

fn bounded_text_meta_get(
    store: &crate::BrokerStore,
    key: &str,
    max_bytes: usize,
    field_label: &str,
) -> Result<Option<String>, BrokerOpError> {
    let value = store
        .connection()
        .query_row(
            "SELECT typeof(value), length(CAST(value AS BLOB)),
                    CASE WHEN typeof(value) = 'text'
                              AND length(CAST(value AS BLOB)) <= ?2
                         THEN CAST(value AS BLOB)
                         ELSE NULL
                    END
             FROM meta WHERE key = ?1",
            rusqlite::params![key, max_bytes as i64],
            |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, Option<i64>>(1)?,
                    row.get::<_, Option<Vec<u8>>>(2)?,
                ))
            },
        )
        .optional()?;
    match value {
        None => Ok(None),
        Some((kind, Some(length), Some(bytes)))
            if kind == "text"
                && length >= 0
                && length as usize <= max_bytes
                && bytes.len() == length as usize =>
        {
            String::from_utf8(bytes)
                .map(Some)
                .map_err(|_| BrokerOpError::InvalidStorageContext {
                    reason: format!("{field_label} {key} is not UTF-8").into_boxed_str(),
                })
        }
        Some(_) => Err(BrokerOpError::InvalidStorageContext {
            reason: format!(
                "{field_label} {key} is non-text or exceeds its {max_bytes}-byte inspection bound"
            )
            .into_boxed_str(),
        }),
    }
}

fn bounded_legacy_artifact_sweep_meta_get(
    store: &crate::BrokerStore,
    key: &str,
    max_bytes: usize,
) -> Result<Option<String>, BrokerOpError> {
    bounded_text_meta_get(store, key, max_bytes, "legacy artifact-sweep field")
}

impl Broker {
    fn ensure_artifact_sweep_namespace(&mut self) -> Result<String, BrokerOpError> {
        if let Some(namespace) = self.artifact_sweep_namespace.get() {
            return Ok(namespace.clone());
        }
        let namespace = {
            let _span = crate::phase_telemetry::span("artifact_sweep_namespace_resolve");
            self.storage_context().artifact_sweep_namespace()?
        };
        let registration = self.store().register_artifact_sweep_namespace(&namespace)?;
        match registration {
            crate::broker::ArtifactSweepNamespaceRegistration::Registered => {
                Ok(self
                    .artifact_sweep_namespace
                    .get_or_init(|| namespace.clone())
                    .clone())
            }
            crate::broker::ArtifactSweepNamespaceRegistration::AtCapacity => {
                Err(BrokerOpError::InvalidStorageContext {
                    reason: "artifact-sweep context registry is full (64 namespaces); no sweep state was read or changed".into(),
                })
            }
            crate::broker::ArtifactSweepNamespaceRegistration::InvalidRegistry => {
                Err(BrokerOpError::InvalidStorageContext {
                    reason: "artifact-sweep context registry is invalid or exceeds its 8 KiB bound; its raw value was preserved and maintenance refused".into(),
                })
            }
        }
    }

    fn artifact_sweep_namespace(&self) -> Result<&str, BrokerOpError> {
        self.artifact_sweep_namespace
            .get()
            .map(String::as_str)
            .ok_or_else(|| BrokerOpError::InvalidStorageContext {
                reason: "artifact-sweep context namespace was not registered before state access"
                    .into(),
            })
    }

    fn artifact_sweep_key(&self, legacy_key: &str) -> Result<String, BrokerOpError> {
        Ok(scoped_artifact_sweep_key(
            self.artifact_sweep_namespace()?,
            legacy_key,
        ))
    }

    fn artifact_sweep_meta_get(
        &mut self,
        legacy_key: &str,
    ) -> Result<Option<String>, BrokerOpError> {
        self.ensure_artifact_sweep_namespace()?;
        let key = self.artifact_sweep_key(legacy_key)?;
        let _span = crate::phase_telemetry::span("artifact_sweep_meta_read");
        Ok(self.store().meta_get(&key)?)
    }

    fn artifact_sweep_meta_set(
        &mut self,
        legacy_key: &str,
        value: &str,
    ) -> Result<(), BrokerOpError> {
        self.ensure_artifact_sweep_namespace()?;
        let key = self.artifact_sweep_key(legacy_key)?;
        self.store().meta_set(&key, value)?;
        Ok(())
    }

    pub(crate) fn last_artifact_sweep_report(
        &self,
    ) -> Result<Option<ArtifactSweepLastReport>, BrokerOpError> {
        let namespace = self.storage_context().artifact_sweep_namespace()?;
        let key = scoped_artifact_sweep_key(&namespace, ARTIFACT_SWEEP_LAST_REPORT_KEY);
        let Some(value) = bounded_text_meta_get(
            self.store_ref(),
            &key,
            ARTIFACT_SWEEP_LAST_REPORT_MAX_BYTES,
            "scoped artifact-sweep report",
        )?
        else {
            return Ok(None);
        };
        let mut report: ArtifactSweepLastReport =
            serde_json::from_str(&value).map_err(|error| BrokerOpError::InvalidStorageContext {
                reason: format!("scoped artifact-sweep report is invalid JSON: {error}")
                    .into_boxed_str(),
            })?;
        // Pacing telemetry is advisory: a missing or unreadable summary never
        // hides the sweep report itself.
        let pacing_key = scoped_artifact_sweep_key(&namespace, ARTIFACT_SWEEP_PACING_SUMMARY_KEY);
        report.unattended_pacing = bounded_text_meta_get(
            self.store_ref(),
            &pacing_key,
            ARTIFACT_SWEEP_LAST_REPORT_MAX_BYTES,
            "unattended pacing summary",
        )
        .ok()
        .flatten()
        .and_then(|value| serde_json::from_str(&value).ok());
        Ok(Some(report))
    }

    /// Persist the installed pacer's telemetry for this worker run and add it
    /// to the run's phase timings, so the run's `command-metrics.jsonl` row
    /// says where its wall time went: how long it waited for, held and
    /// deleted under the host's deleter slot, and waited for a judging
    /// permit. Foreground commands have no pacer and record nothing.
    fn persist_unattended_pacing_summary(&mut self) {
        // Whatever the run still holds goes back before it is counted.
        unattended_pacing::release_host_deleter_slot();
        let Some(summary) = unattended_pacing::current_summary(now_ms()) else {
            return;
        };
        for (phase, millis) in [
            (
                "artifact_worker_host_deleter_wait",
                summary.host_lock_wait_ms,
            ),
            ("artifact_worker_host_slot_held", summary.host_slot_held_ms),
            (
                "artifact_worker_host_slot_deleting",
                summary.host_slot_deleting_ms,
            ),
            (
                "artifact_worker_judge_permit_wait",
                summary.judge_permit_wait_ms,
            ),
            (
                "artifact_worker_pacer_memory_pause",
                summary.memory_pause_ms,
            ),
            ("artifact_worker_pacer_load_wait", summary.load_pause_ms),
            (
                "artifact_worker_pacer_memory_warning_wait",
                summary.memory_warning_pause_ms,
            ),
            (
                "artifact_worker_pacer_limiter_sleep",
                summary.limiter_sleep_ms,
            ),
            (
                "artifact_worker_pacer_scan_limiter_sleep",
                summary.scan_limiter_sleep_ms,
            ),
        ] {
            crate::phase_telemetry::add(phase, Duration::from_millis(millis));
        }
        for (phase, count) in [
            (
                "artifact_worker_pacer_memory_backoffs",
                summary.pressure_yields,
            ),
            (
                "artifact_worker_pacer_load_throttled",
                summary.load_throttled,
            ),
            (
                "artifact_worker_pacer_memory_warning_throttled",
                summary.memory_warning_throttled,
            ),
            ("artifact_worker_host_slot_busy", summary.host_slot_busy),
            (
                "artifact_worker_judge_permit_busy",
                summary.judge_permit_busy,
            ),
        ] {
            for _ in 0..count.min(4096) {
                crate::phase_telemetry::add(phase, Duration::ZERO);
            }
        }
        let encoded = serde_json::json!(&summary).to_string();
        crate::warn_unrecorded(
            "record unattended deletion pacing summary",
            self.artifact_sweep_meta_set(ARTIFACT_SWEEP_PACING_SUMMARY_KEY, &encoded),
        );
    }

    /// A deferred request found this repository's worker already alive. The
    /// running worker serves it; count it so the run can report coalescing.
    /// True when this repository's detached worker holds its singleton lock,
    /// after counting the request as coalesced into that run (as an open that
    /// found work due and the worker running always did). The probe takes
    /// the lock only for the instant of the check and releases it at once:
    /// an admission that goes on to launch takes it again, as before, so a
    /// probe never holds the lock across the due checks and never hides a
    /// pressure request's launch from another process.
    fn worker_admission_coalesced_into_live_worker(
        &mut self,
        root: &Path,
    ) -> Result<bool, BrokerOpError> {
        let _span = crate::phase_telemetry::span("worker_admission_live_worker_probe");
        let alive = try_artifact_sweep_worker_lock(root)?.is_none();
        if !alive {
            crate::phase_telemetry::add("worker_admission_due_checks_run", Duration::ZERO);
            return Ok(false);
        }
        crate::phase_telemetry::add("worker_admission_skipped_live_worker", Duration::ZERO);
        crate::warn_unrecorded(
            "count coalesced artifact worker request",
            self.record_coalesced_artifact_worker_request(),
        );
        Ok(true)
    }

    fn record_coalesced_artifact_worker_request(&mut self) -> Result<(), BrokerOpError> {
        let count = self
            .artifact_sweep_meta_get(ARTIFACT_SWEEP_COALESCED_REQUESTS_KEY)?
            .and_then(|value| value.parse::<u64>().ok())
            .unwrap_or(0);
        self.artifact_sweep_meta_set(
            ARTIFACT_SWEEP_COALESCED_REQUESTS_KEY,
            &count.saturating_add(1).to_string(),
        )
    }

    /// Read and reset the coalesced-request count at the start of a run.
    fn take_coalesced_artifact_worker_requests(&mut self) -> Result<u64, BrokerOpError> {
        let count = self
            .artifact_sweep_meta_get(ARTIFACT_SWEEP_COALESCED_REQUESTS_KEY)?
            .and_then(|value| value.parse::<u64>().ok())
            .unwrap_or(0);
        if count > 0 {
            self.artifact_sweep_meta_set(ARTIFACT_SWEEP_COALESCED_REQUESTS_KEY, "0")?;
        }
        Ok(count)
    }

    fn persist_last_artifact_sweep_report(
        &mut self,
        at_ms: i64,
        scope: ArtifactSweepScope,
        outcome: &ArtifactSweepOutcome,
    ) -> Result<(), BrokerOpError> {
        let mut report = ArtifactSweepLastReport {
            at_ms,
            scope: scope.label(),
            complete: outcome.complete,
            directories_reclaimed: outcome.directories_reclaimed,
            entries_reclaimed: outcome.entries_reclaimed,
            observed_logical_file_bytes: outcome.observed_logical_file_bytes,
            bytes_accounting_complete: outcome.bytes_accounting_complete,
            preparation_cache_bytes_reclaimed: outcome.preparation_cache_bytes_reclaimed,
            blockers: outcome.blockers.clone(),
            unattended_pacing: None,
        };
        loop {
            let encoded = serde_json::json!(&report).to_string();
            if encoded.len() <= ARTIFACT_SWEEP_LAST_REPORT_MAX_BYTES {
                return self.artifact_sweep_meta_set(ARTIFACT_SWEEP_LAST_REPORT_KEY, &encoded);
            }
            if report.blockers.examples.pop().is_none() {
                return Err(BrokerOpError::InvalidStorageContext {
                    reason: "scoped artifact-sweep report exceeds its bounded metadata size after examples are omitted".into(),
                });
            }
            report.blockers.omitted_examples = report.blockers.omitted_examples.saturating_add(1);
        }
    }

    fn record_last_artifact_sweep_report(
        &mut self,
        at_ms: i64,
        scope: ArtifactSweepScope,
        outcome: &ArtifactSweepOutcome,
    ) -> bool {
        let result = self.persist_last_artifact_sweep_report(at_ms, scope, outcome);
        let recorded = result.is_ok();
        crate::warn_unrecorded("record last artifact-sweep report", result);
        recorded
    }

    /// Inspect the nine pre-v2 sweep keys within their write bounds. Any
    /// malformed, oversized or non-text value remains untouched and is
    /// surfaced as unresolved legacy state.
    fn legacy_artifact_sweep_state(&mut self) -> ArtifactSweepLegacyUnscopedState {
        let inspect = (|| -> Result<bool, BrokerOpError> {
            let read_scalar = |broker: &mut Self, key| {
                bounded_legacy_artifact_sweep_meta_get(
                    broker.store(),
                    key,
                    ARTIFACT_SWEEP_LEGACY_SCALAR_MAX_BYTES,
                )
            };
            let stamp = read_scalar(self, ARTIFACT_SWEEP_STAMP_KEY)?;
            let cursor = read_scalar(self, ARTIFACT_SWEEP_CURSOR_KEY)?;
            let progress = read_scalar(self, ARTIFACT_SWEEP_PROGRESS_KEY)?;
            let interrupted = bounded_legacy_artifact_sweep_meta_get(
                self.store(),
                ARTIFACT_SWEEP_INTERRUPTED_KEY,
                ARTIFACT_SWEEP_INTERRUPTED_VALUE_MAX_BYTES,
            )?;
            let blocked = bounded_legacy_artifact_sweep_meta_get(
                self.store(),
                ARTIFACT_SWEEP_BLOCKED_PATHS_KEY,
                ARTIFACT_SWEEP_BLOCKED_PATHS_VALUE_MAX_BYTES,
            )?;
            let requested = read_scalar(self, ARTIFACT_SWEEP_RECOVERY_REQUESTED_KEY)?;
            let completed = read_scalar(self, ARTIFACT_SWEEP_RECOVERY_COMPLETED_KEY)?;
            let retry_after = read_scalar(self, ARTIFACT_SWEEP_RETRY_AFTER_KEY)?;
            let _worker_status = read_scalar(self, ARTIFACT_SWEEP_WORKER_STATUS_KEY)?;

            let parse_nonnegative = |value: Option<String>| -> Result<i64, ()> {
                match value.as_deref().filter(|value| !value.is_empty()) {
                    None => Ok(0),
                    Some(value) => value
                        .parse::<i64>()
                        .ok()
                        .filter(|value| *value >= 0)
                        .ok_or(()),
                }
            };
            let stamp =
                parse_nonnegative(stamp).map_err(|()| BrokerOpError::InvalidStorageContext {
                    reason: "legacy artifact-sweep stamp is malformed".into(),
                })?;
            let cursor =
                parse_nonnegative(cursor).map_err(|()| BrokerOpError::InvalidStorageContext {
                    reason: "legacy artifact-sweep cursor is malformed".into(),
                })?;
            let progress =
                parse_nonnegative(progress).map_err(|()| BrokerOpError::InvalidStorageContext {
                    reason: "legacy artifact-sweep progress is malformed".into(),
                })?;
            let requested = parse_nonnegative(requested).map_err(|()| {
                BrokerOpError::InvalidStorageContext {
                    reason: "legacy artifact-sweep request is malformed".into(),
                }
            })?;
            let completed = parse_nonnegative(completed).map_err(|()| {
                BrokerOpError::InvalidStorageContext {
                    reason: "legacy artifact-sweep completion is malformed".into(),
                }
            })?;
            let retry_after = parse_nonnegative(retry_after).map_err(|()| {
                BrokerOpError::InvalidStorageContext {
                    reason: "legacy artifact-sweep retry time is malformed".into(),
                }
            })?;
            if completed > requested {
                return Err(BrokerOpError::InvalidStorageContext {
                    reason: "legacy artifact-sweep request/completion state is inconsistent".into(),
                });
            }
            let interrupted_pending = match interrupted.as_deref() {
                None | Some("") => false,
                Some(value) => !decode_interrupted_paths(Some(value))
                    .map_err(|()| BrokerOpError::InvalidStorageContext {
                        reason: "legacy artifact-sweep interrupted-path state is malformed".into(),
                    })?
                    .is_empty(),
            };
            let blocked_pending = match blocked.as_deref() {
                None | Some("") => false,
                Some(value) => {
                    let paths =
                        serde_json::from_str::<Vec<serde_json::Value>>(value).map_err(|_| {
                            BrokerOpError::InvalidStorageContext {
                                reason: "legacy artifact-sweep blocked-path state is malformed"
                                    .into(),
                            }
                        })?;
                    !paths.is_empty()
                }
            };
            let pending = cursor > 0
                || progress > 0
                || interrupted_pending
                || blocked_pending
                || requested > completed
                || retry_after > now_ms();
            let _last_stamp = stamp;
            Ok(pending)
        })();
        match inspect {
            Ok(true) | Err(_) => ArtifactSweepLegacyUnscopedState::UnknownPending,
            Ok(false) => ArtifactSweepLegacyUnscopedState::Clear,
        }
    }

    /// Build directories inside retained worktrees, for sessions idle at least
    /// `artifact_reclaim_days`.
    ///
    /// This deliberately ignores the worktree's cleanup disposition. Blocked
    /// dispositions protect *commits*; build caches hold none, so a worktree
    /// whose provenance is unproven still has reclaimable bytes. Sessions
    /// already scheduled for whole-worktree removal are skipped so the two
    /// candidate sets never double-count the same bytes.
    fn artifact_candidates(
        &self,
        age_anchor_ms: i64,
        policy: &RetentionPolicy,
        cleanup: &[crate::CleanupWorktreePlan],
        sessions: &BTreeMap<i64, crate::Session>,
        excluded: ArtifactExclusions<'_>,
        size_scan: crate::SizeScan,
    ) -> ArtifactCandidates {
        let budget = (!size_scan.measures()).then_some(HEALTH_CHECK_ARTIFACT_SCAN_BUDGET);
        self.artifact_candidates_within(
            age_anchor_ms,
            policy,
            cleanup,
            sessions,
            excluded,
            size_scan,
            budget,
            None,
        )
    }

    /// [`Self::artifact_candidates`] with an explicit scan budget, `None` for
    /// a complete scan. Worktrees left once the budget is spent are counted,
    /// not scanned.
    #[allow(clippy::too_many_arguments)]
    fn artifact_candidates_within(
        &self,
        age_anchor_ms: i64,
        policy: &RetentionPolicy,
        cleanup: &[crate::CleanupWorktreePlan],
        sessions: &BTreeMap<i64, crate::Session>,
        excluded: ArtifactExclusions<'_>,
        size_scan: crate::SizeScan,
        budget: Option<std::time::Duration>,
        deadline: Option<Instant>,
    ) -> ArtifactCandidates {
        let ArtifactExclusions {
            already_removed,
            live_worktrees,
        } = excluded;
        let started = std::time::Instant::now();
        let scan_deadline = deadline.or_else(|| budget.map(|budget| started + budget));
        let _git_deadline = scan_deadline.map(crate::git::limit_git_until);
        let mut candidates = Vec::new();
        let mut declined = Vec::new();
        let mut not_scanned = 0;
        for item in cleanup {
            if !item.worktree_present || already_removed.contains(&item.session_id) {
                continue;
            }
            // Only closed sessions appear here; a live worktree is still in use.
            let Some(session) = sessions.get(&item.session_id) else {
                continue;
            };
            let closed_at = session.closed_at.unwrap_or(session.updated_at);
            let idle_days = days_between(age_anchor_ms, closed_at);
            if idle_days < policy.artifact_reclaim_days {
                continue;
            }
            let root = PathBuf::from(&item.worktree_path);
            if !is_real_directory(&root) {
                continue;
            }
            // A finished session's directory can be adopted again by a new
            // session, which leaves the old row pointing at a live checkout.
            // Its build output is then the live session's, and a cargo build
            // may be writing into it right now.
            if overlaps_live_worktree(&root, live_worktrees) {
                continue;
            }
            if deadline_expired(scan_deadline) {
                not_scanned += 1;
                continue;
            }
            let Ok(checkout) = GitRepo::discover(&root) else {
                if deadline_expired(scan_deadline) {
                    not_scanned += 1;
                }
                continue;
            };
            // Ignored directories outside the catalog are only reported with
            // their size, so a pass that measures nothing skips finding them:
            // that search costs one `git check-ignore` per directory walked.
            let (artifact_scan, discovery_complete) = if size_scan.measures()
                && let Some(deadline) = scan_deadline
            {
                collect_artifact_scan_until(
                    &root,
                    &policy.artefact_directories,
                    &checkout,
                    deadline,
                    ARTIFACT_SWEEP_DISCOVERY_ENTRY_BUDGET,
                )
            } else if size_scan.measures() {
                (
                    collect_artifact_scan(&root, &policy.artefact_directories, &checkout),
                    true,
                )
            } else if let Some(deadline) = scan_deadline {
                let discovery = collect_artifact_dirs_bounded(
                    &root,
                    &policy.artefact_directories,
                    deadline,
                    ARTIFACT_SWEEP_DISCOVERY_ENTRY_BUDGET,
                );
                (
                    ArtifactScan {
                        classified: discovery.classified,
                        declined: Vec::new(),
                    },
                    discovery.complete,
                )
            } else {
                let mut classified = Vec::new();
                collect_artifact_dirs_with_extras(
                    &root,
                    &root,
                    0,
                    &policy.artefact_directories,
                    &mut classified,
                );
                (
                    ArtifactScan {
                        classified,
                        declined: Vec::new(),
                    },
                    true,
                )
            };
            if !discovery_complete {
                not_scanned += 1;
                continue;
            }
            let candidates_before_worktree = candidates.len();
            let mut worktree_complete = true;
            for dir in artifact_scan.classified {
                if deadline_expired(scan_deadline) {
                    worktree_complete = false;
                    break;
                }
                let Some(relative) = repo_relative(&root, &dir) else {
                    continue;
                };
                let ignored = match scan_deadline {
                    Some(_) => match checkout.path_is_ignored_checked(&relative) {
                        Ok(ignored) => ignored,
                        Err(_) => {
                            worktree_complete = false;
                            break;
                        }
                    },
                    None => checkout.path_is_ignored(&relative),
                };
                if deadline_expired(scan_deadline) {
                    worktree_complete = false;
                    break;
                }
                if !ignored {
                    continue;
                }
                // Discovery is `read_dir` plus one `check-ignore`; sizing is
                // the walk. A recorded-size pass keeps the candidate and
                // reports zero bytes with an unknown inode count -- dropping
                // it would understate the count (#176). A measured directory
                // holding no bytes and nothing but itself (an empty `target/`)
                // frees nothing worth a candidate.
                let usage = if size_scan.measures() {
                    let measured = match scan_deadline {
                        Some(deadline) => {
                            crate::disk_headroom::directory_usage_bounded(&dir, deadline)
                        }
                        None => {
                            crate::disk_headroom::directory_usage_without_following_links(&dir).ok()
                        }
                    };
                    match measured {
                        Some(usage) if usage.bytes == 0 && usage.inodes <= 1 => continue,
                        Some(usage) => Some(usage),
                        None if scan_deadline.is_some() => {
                            worktree_complete = false;
                            break;
                        }
                        None => continue,
                    }
                } else {
                    None
                };
                candidates.push(GcArtifactCandidate {
                    session_id: item.session_id,
                    worktree_path: item.worktree_path.clone(),
                    relative_dir: relative,
                    estimated_bytes: usage.map_or(0, |usage| usage.bytes),
                    estimated_inodes: usage.map(|usage| usage.inodes),
                    idle_days,
                });
            }
            if !worktree_complete {
                candidates.truncate(candidates_before_worktree);
                not_scanned += 1;
                continue;
            }
            if size_scan.measures() {
                let (reported_declined, declined_complete) = declined_artifacts(
                    item.session_id,
                    &item.worktree_path,
                    &root,
                    artifact_scan.declined,
                    &policy.artefact_directories,
                    scan_deadline,
                );
                if !declined_complete {
                    candidates.truncate(candidates_before_worktree);
                    not_scanned += 1;
                    continue;
                }
                declined.extend(reported_declined);
            }
        }
        candidates.sort_by(|left, right| {
            (left.session_id, &left.relative_dir).cmp(&(right.session_id, &right.relative_dir))
        });
        declined.sort_by(|left, right| {
            (left.session_id, &left.relative_dir).cmp(&(right.session_id, &right.relative_dir))
        });
        ArtifactCandidates {
            candidates,
            declined,
            not_scanned,
        }
    }

    /// Recovery archives `gc plan` may propose, plus the inventory of every
    /// archive under this repository's archive directory.
    ///
    /// Never autonomous: an archive exists because its work was not proved to
    /// have landed, so each one is only ever a reviewed candidate. It becomes
    /// one when its commits have since landed and it holds no uncommitted
    /// changes (nothing in it is unique), or once it is older than
    /// `recovery_archive_days`. `0` keeps every archive and proposes none.
    fn recovery_archive_candidates(
        &self,
        age_anchor_ms: i64,
        policy: &RetentionPolicy,
        scan: crate::SizeScan,
        deadline: Option<std::time::Instant>,
    ) -> Result<
        (
            Vec<GcRecoveryArchiveCandidate>,
            Option<RecoveryArchiveInventory>,
            bool,
        ),
        BrokerOpError,
    > {
        // Resolving the archive location depends on the repository worktree
        // key. Once this report's budget is exhausted, do not start that Git
        // lookup merely to return an inventory the caller must defer.
        if deadline.is_some_and(|deadline| std::time::Instant::now() >= deadline) {
            return Ok((Vec::new(), None, false));
        }
        let archive_scan = if let Some(deadline) = deadline {
            // Both archive directories (the pool-side one and the host state
            // one): any entry defers the whole archive set to `--full-scan`.
            let mut roots = vec![self.recovery_archive_root()?];
            roots.extend(self.pool_recovery_archive_root(false));
            roots.extend(self.storage_recovery_archive_dirs());
            for root in roots {
                if std::time::Instant::now() >= deadline {
                    return Ok((Vec::new(), None, false));
                }
                match std::fs::symlink_metadata(&root) {
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
                    Ok(metadata) if metadata.is_dir() && !metadata.file_type().is_symlink() => {}
                    _ => return Ok((Vec::new(), None, false)),
                }
                match std::fs::read_dir(&root) {
                    Ok(mut entries) => match entries.next() {
                        None => continue,
                        // Verifying a recovery archive can hash a bundle up
                        // to 1 GiB. Keep the default plan bounded by deferring
                        // the entire archive set; `--full-scan` performs the
                        // exhaustive ownership and integrity checks.
                        Some(_) => return Ok((Vec::new(), None, false)),
                    },
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
                    Err(_) => return Ok((Vec::new(), None, false)),
                }
            }
            return Ok((Vec::new(), None, true));
        } else {
            self.recovery_archives()?
        };
        let crate::cleanup_resolve::RecoveryArchiveScan {
            root,
            owned,
            unowned,
            ..
        } = archive_scan;
        if owned.is_empty() && unowned.is_empty() {
            return Ok((Vec::new(), None, true));
        }
        let size = |path: &Path| {
            if scan.measures() {
                directory_size_without_following_links(path).unwrap_or(0)
            } else {
                0
            }
        };
        let mut inventory = RecoveryArchiveInventory {
            root: root.to_string_lossy().into_owned(),
            count: owned.len() + unowned.len(),
            ..RecoveryArchiveInventory::default()
        };
        let mut candidates = Vec::new();
        let mut complete = true;
        for archive in &owned {
            if deadline.is_some_and(|deadline| std::time::Instant::now() >= deadline) {
                complete = false;
                break;
            }
            let bytes = size(&archive.path);
            inventory.estimated_bytes = inventory.estimated_bytes.saturating_add(bytes);
            inventory.oldest_created_at_ms = Some(
                inventory
                    .oldest_created_at_ms
                    .map_or(archive.created_at_ms, |oldest| {
                        oldest.min(archive.created_at_ms)
                    }),
            );
            if let Some((landed, reason)) =
                recovery_archive_disposition(self, archive, policy, age_anchor_ms)
            {
                candidates.push(GcRecoveryArchiveCandidate {
                    path: archive.path.to_string_lossy().into_owned(),
                    session_id: archive.session_id,
                    head: archive.head.clone(),
                    created_at_ms: archive.created_at_ms,
                    landed,
                    estimated_bytes: bytes,
                    reason,
                });
            }
        }
        for (path, reason) in &unowned {
            if deadline.is_some_and(|deadline| std::time::Instant::now() >= deadline) {
                complete = false;
                break;
            }
            inventory.estimated_bytes = inventory.estimated_bytes.saturating_add(size(path));
            inventory
                .unowned
                .push(format!("{}: {reason}", path.to_string_lossy()));
        }
        candidates.sort_by(|left, right| left.path.cmp(&right.path));
        Ok((candidates, Some(inventory), complete))
    }

    /// Host worktree roots whose owning repository is gone.
    ///
    /// Each root carries a `.aethyme-worktree-root.json` breadcrumb naming the
    /// repository that created it. When that repository no longer exists, no
    /// broker database can ever account for the tree again, so nothing but a
    /// host-level sweep will reclaim it.
    fn orphan_candidates(
        &self,
        age_anchor_ms: i64,
        policy: &RetentionPolicy,
        blockers: &mut Vec<GcBlocker>,
        scan: crate::SizeScan,
        deadline: Option<std::time::Instant>,
    ) -> Result<(Vec<GcOrphanCandidate>, bool), BrokerOpError> {
        // Resolving the repository worktree key shells out to Git. A doctor
        // pass whose inspection budget is already spent must name this
        // inventory as deferred without starting another subprocess.
        if deadline.is_some_and(|deadline| std::time::Instant::now() >= deadline) {
            return Ok((Vec::new(), false));
        }
        let plan = self.worktree_root_plan()?;
        let database = self.host_operation_database_path()?;
        let inventory = crate::worktree_registry::inventory(&database, deadline);
        let mut complete = inventory.complete;
        for reason in inventory.issues {
            blockers.push(GcBlocker {
                kind: "worktree_root_history_uninspected".into(),
                id: None,
                reason,
            });
        }
        let records: std::collections::BTreeMap<_, _> = inventory
            .roots
            .into_iter()
            .map(|record| (record.root.clone(), record))
            .collect();
        let mut roots: std::collections::BTreeSet<_> = records.keys().cloned().collect();
        roots.extend(plan.preferred_root);
        roots.extend(plan.host_state_fallback_root);
        roots.insert(plan.legacy_fallback_root);
        if let Some(container) = plan.root_container {
            match std::fs::read_dir(container) {
                Ok(entries) => {
                    for (index, entry) in entries.enumerate() {
                        if index >= 8192
                            || deadline
                                .is_some_and(|deadline| std::time::Instant::now() >= deadline)
                        {
                            complete = false;
                            break;
                        }
                        match entry {
                            Ok(entry) => {
                                roots.insert(entry.path());
                            }
                            Err(error) => {
                                complete = false;
                                blockers.push(GcBlocker {
                                    kind: "worktree_root_history_uninspected".into(),
                                    id: None,
                                    reason: error.to_string(),
                                });
                            }
                        }
                    }
                }
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => {
                    complete = false;
                    blockers.push(GcBlocker {
                        kind: "worktree_root_history_uninspected".into(),
                        id: None,
                        reason: error.to_string(),
                    });
                }
            }
        }
        let mut candidates = Vec::new();
        let mut inspected_roots = std::collections::BTreeSet::new();
        for root in roots {
            if deadline.is_some_and(|deadline| std::time::Instant::now() >= deadline) {
                complete = false;
                break;
            }
            if !is_real_directory(&root) {
                continue;
            }
            // Registry records use canonical roots. Container discovery may
            // reach the same directory through an ancestor alias (for example
            // macOS /var and /private/var); compare the same identity once.
            // Reject a symlink leaf above before resolving ancestor aliases.
            let root = match std::fs::canonicalize(&root) {
                Ok(root) => root,
                Err(error) => {
                    complete = false;
                    blockers.push(GcBlocker {
                        kind: "worktree_root_history_uninspected".into(),
                        id: None,
                        reason: format!("{}: {error}", root.display()),
                    });
                    continue;
                }
            };
            if !inspected_roots.insert(root.clone()) {
                continue;
            }
            let marker = match crate::worktree_registry::read_marker(&root) {
                Ok(marker) => marker,
                Err(error) => {
                    complete = false;
                    blockers.push(GcBlocker {
                        kind: "unmarked_worktree_root".into(),
                        id: None,
                        reason: format!(
                            "{}: {error}; never swept without ownership evidence",
                            root.display()
                        ),
                    });
                    continue;
                }
            };
            // An existing origin always prevents orphan deletion. Missing
            // legacy origins cannot be upgraded into mounted-volume proof.
            match std::fs::symlink_metadata(&marker.repository_root) {
                Ok(_) => continue,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => {
                    complete = false;
                    blockers.push(GcBlocker {
                        kind: "worktree_origin_uninspected".into(),
                        id: None,
                        reason: error.to_string(),
                    });
                    continue;
                }
            }
            let fingerprint = records
                .get(&root)
                .ok_or_else(|| "root has no saved origin filesystem identity".to_string())
                .and_then(|record| {
                    crate::worktree_registry::ownership_fingerprint(record)
                        .map_err(|error| error.to_string())
                });
            let fingerprint = match fingerprint {
                Ok(fingerprint) => fingerprint,
                Err(reason) => {
                    complete = false;
                    blockers.push(GcBlocker {
                        kind: "worktree_origin_uninspected".into(),
                        id: None,
                        reason: format!(
                            "{}: {reason}; retain until independently adopted",
                            root.display()
                        ),
                    });
                    continue;
                }
            };
            let age_days = std::fs::metadata(&root)
                .and_then(|metadata| metadata.modified())
                .ok()
                .and_then(|modified| modified.duration_since(UNIX_EPOCH).ok())
                .map(|since| days_between(age_anchor_ms, since.as_millis() as i64))
                .unwrap_or(0);
            if age_days < policy.orphan_worktree_roots_days {
                blockers.push(GcBlocker {
                    kind: "orphan_grace".into(),
                    id: None,
                    reason: format!(
                        "orphaned root {} is younger than the {} day grace period",
                        root.display(),
                        policy.orphan_worktree_roots_days
                    ),
                });
                continue;
            }
            // Recovery archives now live on the pool's volume: a root that
            // holds one not proven landed (its repository being gone, none
            // can be proven) is kept, and the plan says why.
            if let Some(reason) = orphan_root_archive_refusal(&root) {
                crate::phase_telemetry::add(
                    "gc_orphan_root_kept_recovery_archives",
                    std::time::Duration::ZERO,
                );
                blockers.push(GcBlocker {
                    kind: "orphan_root_holds_recovery_archives".into(),
                    id: None,
                    reason,
                });
                continue;
            }
            let usage = if scan.measures() {
                if let Some(deadline) = deadline {
                    crate::disk_headroom::directory_usage_bounded(&root, deadline)
                } else {
                    crate::disk_headroom::directory_usage_without_following_links(&root).ok()
                }
            } else {
                None
            };
            if scan.measures() && usage.is_none() {
                complete = false;
                break;
            }
            candidates.push(GcOrphanCandidate {
                repository_key: marker.repository_key,
                worktree_root: root.to_string_lossy().into_owned(),
                repository_root: marker.repository_root.to_string_lossy().into_owned(),
                estimated_bytes: usage.map_or(0, |usage| usage.bytes),
                estimated_inodes: usage.map(|usage| usage.inodes),
                ownership_fingerprint: Some(fingerprint),
                reason: "owning repository no longer exists on its recorded mounted filesystem"
                    .into(),
            });
        }
        candidates.sort_by(|left, right| left.worktree_root.cmp(&right.worktree_root));
        Ok((candidates, complete))
    }

    /// The full audit: walk every retained worktree, build cache and orphaned
    /// root, and size what it finds.
    ///
    /// This is the expensive path, and the only one whose digest authorizes
    /// `gc apply`. On the machine behind #176 it took over five minutes, which
    /// is acceptable for something an operator asks for and unacceptable for
    /// anything that runs on its own -- hence [`Broker::gc_plan_recorded`].
    pub fn gc_plan(&mut self) -> Result<GcPlan, BrokerOpError> {
        self.gc_plan_scanned(crate::SizeScan::Measure, false)
    }

    /// The default operator-facing plan is cooperative and deadline-bound.
    /// `full_scan` selects the exhaustive compatibility path explicitly.
    pub(crate) fn gc_plan_for_cli(
        &mut self,
        include_active_gate_cache: bool,
        full_scan: bool,
        exclude_orphans: bool,
    ) -> Result<GcPlan, BrokerOpError> {
        let deadline = (!full_scan).then(|| Instant::now() + MANUAL_GC_PLAN_BUDGET);
        self.gc_plan_scanned_until_scope(
            crate::SizeScan::Measure,
            include_active_gate_cache,
            deadline,
            exclude_orphans,
        )
    }

    pub(crate) fn gc_plan_for_service(
        &mut self,
        include_active_gate_cache: bool,
        full_scan: bool,
        deadline: Instant,
    ) -> Result<GcPlan, BrokerOpError> {
        let deadline = if full_scan {
            deadline
        } else {
            deadline.min(Instant::now() + MANUAL_GC_PLAN_BUDGET)
        };
        self.gc_plan_scanned_until(
            crate::SizeScan::Measure,
            include_active_gate_cache,
            Some(deadline),
        )
    }

    /// [`Broker::gc_plan`], also proposing the most recently used entry of
    /// each gate cache kind. That entry is what the next gate reuses, so its
    /// removal is paid back as a cold build of the same size; it is opt-in
    /// (`--include-active-gate-cache`) for when the disk cannot wait (#295).
    pub fn gc_plan_including_active_gate_cache(&mut self) -> Result<GcPlan, BrokerOpError> {
        self.gc_plan_scanned(crate::SizeScan::Measure, true)
    }

    /// The same plan assembled without walking a single tree.
    ///
    /// Everything but sizing survives: row queries, blockers, gate logs, and
    /// build-cache discovery are all cheap. Byte totals come from what the
    /// last full audit recorded, so they are floors, and the plan carries no
    /// digest -- a plan that does not know how big things are must not be able
    /// to authorize removing them.
    pub fn gc_plan_recorded(&mut self) -> Result<GcPlan, BrokerOpError> {
        self.gc_plan_scanned(crate::SizeScan::Recorded, false)
    }

    fn gc_plan_scanned(
        &mut self,
        scan: crate::SizeScan,
        include_active_gate_cache: bool,
    ) -> Result<GcPlan, BrokerOpError> {
        self.gc_plan_scanned_until(scan, include_active_gate_cache, None)
    }

    fn gc_plan_scanned_until(
        &mut self,
        scan: crate::SizeScan,
        include_active_gate_cache: bool,
        deadline: Option<std::time::Instant>,
    ) -> Result<GcPlan, BrokerOpError> {
        self.gc_plan_scanned_until_scope(scan, include_active_gate_cache, deadline, false)
    }

    fn gc_plan_scanned_until_scope(
        &mut self,
        scan: crate::SizeScan,
        include_active_gate_cache: bool,
        deadline: Option<std::time::Instant>,
        exclude_orphans: bool,
    ) -> Result<GcPlan, BrokerOpError> {
        let _git_deadline = deadline.map(crate::git::limit_git_until);
        // The budget is cooperative: loops and stage boundaries check it, but
        // an in-flight SQLite query or filesystem syscall cannot be cancelled
        // by this deadline and may finish after it.
        let evaluated_at = now_ms();
        let age_anchor_ms = utc_day_floor_ms(evaluated_at);
        let main_root = self.main_root().to_path_buf();
        // Each step below has its own span: `broker status` spent most of its
        // `retention` phase in this plan with only part of it attributed.
        let step = crate::phase_telemetry::span("gc_plan_retention_policy");
        let retention_config = load_retention_policy_report(&main_root)?;
        drop(step);
        let policy = retention_config.policy;
        let retention_config_warnings = retention_config.warnings;
        let exposure_cutoff = cutoff(age_anchor_ms, policy.publication_exposure_days);
        let step = crate::phase_telemetry::span("gc_plan_cleanup_inventory");
        let (cleanup, cleanup_size_records_complete) = match deadline {
            Some(deadline) => self.cleanup_plan_scanned_until(scan, deadline)?,
            None => (self.cleanup_plan_scanned(scan)?, true),
        };
        drop(step);
        let step = crate::phase_telemetry::span("gc_plan_store_reads");
        let mut deferred_checks = Vec::new();
        if !cleanup_size_records_complete {
            deferred_checks.push("cleanup_size_records".into());
        }
        if cleanup.eligibility_not_inspected_count > 0 {
            deferred_checks.push("cleanup_eligibility".into());
        }
        let sessions = if deadline_expired(deadline) {
            deferred_checks.push("closed_sessions".into());
            BTreeMap::new()
        } else {
            self.store()
                .cleaned_sessions()?
                .into_iter()
                .map(|session| (session.id, session))
                .collect::<BTreeMap<_, _>>()
        };
        let mut rows = if deadline_expired(deadline) {
            deferred_checks.push("gc_rows".into());
            Vec::new()
        } else if deadline.is_some() {
            self.store().gc_row_candidates_for_health(
                cutoff(age_anchor_ms, policy.terminal_events_days),
                cutoff(age_anchor_ms, policy.gate_results_days),
                cutoff(age_anchor_ms, policy.terminal_merge_queue_days),
            )?
        } else {
            self.store().gc_row_candidates(
                cutoff(age_anchor_ms, policy.terminal_events_days),
                cutoff(age_anchor_ms, policy.gate_results_days),
                cutoff(age_anchor_ms, policy.terminal_merge_queue_days),
            )?
        };
        let checkpoint_pin_releases = if deadline_expired(deadline) {
            deferred_checks.push("checkpoint_pins".into());
            Vec::new()
        } else {
            self.store().gc_checkpoint_pin_candidates()?
        };
        let live_sessions = if deadline_expired(deadline) {
            deferred_checks.push("live_sessions".into());
            Vec::new()
        } else {
            self.store().live_sessions()?
        };
        let advisories = if deadline_expired(deadline) {
            deferred_checks.push("advisories".into());
            Vec::new()
        } else {
            self.store().advisories(false)?
        };
        let exposures = if deadline_expired(deadline) {
            deferred_checks.push("entry_path_exposures".into());
            Vec::new()
        } else {
            self.store().outstanding_entry_path_exposures()?
        };
        let operations = if deadline_expired(deadline) {
            deferred_checks.push("coordinated_operations".into());
            Vec::new()
        } else {
            self.store().gc_unresolved_operations()?
        };
        drop(step);
        let publication_exposure_expiries = exposures
            .iter()
            .filter(|exposure| exposure.created_at < exposure_cutoff)
            .map(|exposure| GcPublicationExposureExpiry {
                exposure_id: exposure.id,
                queue_entry_id: exposure.queue_entry_id,
                created_at: exposure.created_at,
                age_days: days_between(age_anchor_ms, exposure.created_at),
                reason: format!(
                    "publication exposure exceeded the {} day retention policy; explicit expiry does not claim publication was verified",
                    policy.publication_exposure_days
                ),
            })
            .collect::<Vec<_>>();
        let mut blockers = Vec::new();
        let mut blocked_worktree_bytes = BTreeMap::<(String, Option<i64>), u64>::new();
        for pin in &checkpoint_pin_releases {
            blockers.push(GcBlocker {
                kind: "accepted_checkpoint".into(),
                id: Some(pin.queue_entry_id),
                reason: format!("session {}: {}", pin.session_id, pin.reason),
            });
        }
        for session in sessions.values() {
            if let Some(queue_entry_id) = session.accepted_queue_entry_id {
                if checkpoint_pin_releases
                    .iter()
                    .any(|pin| pin.session_id == session.id && pin.queue_entry_id == queue_entry_id)
                {
                    continue;
                }
                blockers.push(GcBlocker {
                    kind: "accepted_checkpoint".into(),
                    id: Some(queue_entry_id),
                    reason: format!(
                        "session {} still names this queue entry as accepted provenance",
                        session.id
                    ),
                });
            }
        }
        for session in &live_sessions {
            blockers.push(GcBlocker {
                kind: "live_session".into(),
                id: Some(session.id),
                reason: "live sessions and their rows are never aged out".into(),
            });
        }
        for advisory in &advisories {
            blockers.push(GcBlocker {
                kind: "outstanding_advisory".into(),
                id: Some(advisory.id),
                reason: "outstanding and acknowledged advisories remain authoritative".into(),
            });
        }
        for exposure in &exposures {
            blockers.push(GcBlocker {
                kind: "publication_exposure".into(),
                id: Some(exposure.id),
                reason: "publication has not been verified".into(),
            });
        }
        for operation in &operations {
            blockers.push(GcBlocker {
                kind: "unresolved_operation".into(),
                id: Some(operation.id),
                reason: "unresolved external outcome remains write-blocking".into(),
            });
        }

        let step = crate::phase_telemetry::span("gc_plan_gate_logs");
        let gate_root = main_root.join(".aethyme/logs/gates");
        let mut files = BTreeMap::<String, GcFileCandidate>::new();
        let mut retained_rows = Vec::with_capacity(rows.len());
        let mut gate_log_inventory_deferred = false;
        for row in rows.drain(..) {
            if deadline_expired(deadline) {
                gate_log_inventory_deferred = true;
                retained_rows.push(row);
                continue;
            }
            let Some(log) = row.gate_log_path.as_deref() else {
                retained_rows.push(row);
                continue;
            };
            let path = PathBuf::from(log);
            if !path.exists() {
                retained_rows.push(row);
                continue;
            }
            let metadata = match std::fs::symlink_metadata(&path) {
                Ok(metadata) => metadata,
                Err(error) => {
                    blockers.push(GcBlocker {
                        kind: "gate_log".into(),
                        id: Some(row.id),
                        reason: format!("cannot inspect gate log: {error}"),
                    });
                    continue;
                }
            };
            let Some(relative) = repo_relative(&main_root, &path) else {
                blockers.push(GcBlocker {
                    kind: "gate_log".into(),
                    id: Some(row.id),
                    reason: "gate result names a log outside the repository runtime directory"
                        .into(),
                });
                continue;
            };
            if !path.starts_with(&gate_root)
                || metadata.file_type().is_symlink()
                || !metadata.is_file()
            {
                blockers.push(GcBlocker {
                    kind: "gate_log".into(),
                    id: Some(row.id),
                    reason: format!("{relative} is not a regular broker-owned gate log"),
                });
                continue;
            }
            if let Some(file) = files.get_mut(&relative) {
                file.source_row_ids.push(row.id);
                retained_rows.push(row);
                continue;
            }
            let (before_sha256, bytes_before) = if deadline.is_some() {
                match sha256_file_until(&path, deadline) {
                    Ok(Some((digest, bytes))) => (digest, bytes),
                    Ok(None) => {
                        gate_log_inventory_deferred = true;
                        retained_rows.push(row);
                        continue;
                    }
                    Err(error) => {
                        blockers.push(GcBlocker {
                            kind: "gate_log".into(),
                            id: Some(row.id),
                            reason: format!(
                                "cannot read gate log for bounded health scan: {error}"
                            ),
                        });
                        gate_log_inventory_deferred = true;
                        retained_rows.push(row);
                        continue;
                    }
                }
            } else {
                let bytes = std::fs::read(&path).map_err(|source| crate::BrokerError::Io {
                    path: path.clone(),
                    source,
                })?;
                (sha256(&bytes), bytes.len() as u64)
            };
            files.insert(
                relative.clone(),
                GcFileCandidate {
                    path: relative,
                    action: GcFileAction::Delete,
                    before_sha256,
                    after_sha256: None,
                    bytes_before,
                    bytes_after: 0,
                    source_row_ids: vec![row.id],
                },
            );
            retained_rows.push(row);
        }
        rows = retained_rows;
        if gate_log_inventory_deferred {
            deferred_checks.push("gate_log_inventory".into());
        }
        drop(step);

        let step = crate::phase_telemetry::span("gc_plan_command_metrics");
        match metrics_rewrite(
            &main_root,
            cutoff(age_anchor_ms, policy.command_metrics_days),
            &mut blockers,
            deadline,
        )? {
            MetricsRewrite::Complete(Some(metrics)) => {
                files.insert(metrics.path.clone(), metrics);
            }
            MetricsRewrite::Complete(None) => {}
            MetricsRewrite::Deferred => deferred_checks.push("command_metrics".into()),
        }
        drop(step);

        let step = crate::phase_telemetry::span("gc_plan_worktree_blockers");
        let worktree_cutoff = cutoff(age_anchor_ms, policy.closed_worktrees_days);
        let live_worktrees = live_sessions
            .iter()
            .map(|session| PathBuf::from(&session.worktree_path))
            .collect::<Vec<_>>();
        let mut worktrees = Vec::new();
        for item in cleanup.worktrees.iter().cloned() {
            let Some(session) = sessions.get(&item.session_id) else {
                continue;
            };
            let closed_at = session.closed_at.unwrap_or(session.updated_at);
            let retained_bytes = item.estimated_bytes.unwrap_or(0);
            // A closed session's directory can be adopted again, by `start
            // --replace-stale` or by hand, which leaves this row naming a
            // checkout a live session is working in. Its cleanliness and
            // provenance then describe the live session's work, not this
            // one's, and no proof about a closed row authorizes removing it.
            if item.worktree_present
                && overlaps_live_worktree(Path::new(&item.worktree_path), &live_worktrees)
            {
                let blocker = GcBlocker {
                    kind: "live_worktree".into(),
                    id: Some(item.session_id),
                    reason: "the worktree is the checkout of a live session".into(),
                };
                blocked_worktree_bytes.insert((blocker.kind.clone(), blocker.id), retained_bytes);
                blockers.push(blocker);
                continue;
            }
            // Cleanup eligibility is the representation proof. Once it holds,
            // GC must schedule the same worktree regardless of its age; an
            // age gate here made `cleanup --all-cleaned` and `gc` disagree.
            // The one exception is a short grace period after a state-only
            // close: that close keeps the checkout on purpose, so GC waits
            // before second-guessing it. Explicit `finish cleanup` does not.
            if item.eligible()
                && item.worktree_present
                && policy.closed_worktree_in_grace(session, evaluated_at)
            {
                let blocker = GcBlocker {
                    kind: "closed_worktree_grace".into(),
                    id: Some(item.session_id),
                    reason: format!(
                        "closed less than the {} hour grace period ago; eligible afterwards: {}",
                        policy.closed_worktree_grace_hours, item.reason
                    ),
                };
                blocked_worktree_bytes.insert((blocker.kind.clone(), blocker.id), retained_bytes);
                blockers.push(blocker);
                continue;
            }
            if item.eligible() {
                worktrees.push(GcWorktreeCandidate {
                    session_id: item.session_id,
                    worktree_path: item.worktree_path,
                    worktree_present: item.worktree_present,
                    branch_ref: item.branch_ref,
                    branch_tip: item.branch_tip,
                    estimated_bytes: retained_bytes,
                    estimated_inodes: item.estimated_inodes,
                    closed_at,
                });
                continue;
            }
            // Without representation proof, the age policy is the first
            // bounded protection. Once that window has elapsed, retain the
            // more specific provenance blocker instead of ever scheduling
            // the contribution for whole-worktree removal.
            let blocker = if closed_at >= worktree_cutoff {
                GcBlocker {
                    kind: "retention_age".into(),
                    id: Some(item.session_id),
                    reason: format!(
                        "closed worktree is younger than the {} day policy; cleanup eligibility: {}",
                        policy.closed_worktrees_days, item.reason
                    ),
                }
            } else {
                GcBlocker {
                    kind: "unproven_contribution".into(),
                    id: Some(item.session_id),
                    reason: item.reason,
                }
            };
            blocked_worktree_bytes.insert((blocker.kind.clone(), blocker.id), retained_bytes);
            blockers.push(blocker);
        }

        // Adopted checkouts were never created by the broker, so neither
        // cleanup nor GC removes them; `cleanup_plan` skips them entirely.
        // Saying so is the whole of the lane: otherwise a closed adopted
        // checkout is disk nobody's arithmetic mentions.
        let canonical_main =
            std::fs::canonicalize(&main_root).unwrap_or_else(|_| main_root.clone());
        for session in sessions.values() {
            if session.origin != crate::SessionOrigin::Adopted
                || session.cleanup_state != crate::SessionCleanupState::Closed
                || session.cleanup_completed_at.is_some()
            {
                continue;
            }
            let path = Path::new(&session.worktree_path);
            if !is_real_directory(path)
                || std::fs::canonicalize(path).is_ok_and(|path| path == canonical_main)
                || overlaps_live_worktree(path, &live_worktrees)
            {
                continue;
            }
            blockers.push(GcBlocker {
                kind: "adopted_worktree".into(),
                id: Some(session.id),
                reason: format!(
                    "adopted checkout {} was not created by the broker and is never removed by GC",
                    session.worktree_path
                ),
            });
        }
        drop(step);

        let step = crate::phase_telemetry::span("gc_plan_artifact_candidates");
        let removed_sessions = worktrees
            .iter()
            .map(|worktree| worktree.session_id)
            .collect::<Vec<_>>();
        let ArtifactCandidates {
            candidates: mut artifacts,
            declined: declined_artifacts,
            not_scanned: artifact_worktrees_not_scanned,
        } = match deadline {
            Some(deadline) => self.artifact_candidates_within(
                age_anchor_ms,
                &policy,
                &cleanup.worktrees,
                &sessions,
                ArtifactExclusions {
                    already_removed: &removed_sessions,
                    live_worktrees: &live_worktrees,
                },
                scan,
                None,
                Some(deadline),
            ),
            None => self.artifact_candidates(
                age_anchor_ms,
                &policy,
                &cleanup.worktrees,
                &sessions,
                ArtifactExclusions {
                    already_removed: &removed_sessions,
                    live_worktrees: &live_worktrees,
                },
                scan,
            ),
        };
        if artifact_worktrees_not_scanned > 0 {
            deferred_checks.push("artifact_scan".into());
        }
        drop(step);
        let step = crate::phase_telemetry::span("gc_plan_orphan_roots");
        let (mut orphans, orphans_complete) = if exclude_orphans {
            blockers.push(GcBlocker {
                kind: "orphans_excluded".into(),
                id: None,
                reason: "orphan worktree roots are outside this plan and will not be removed"
                    .into(),
            });
            (Vec::new(), true)
        } else {
            self.orphan_candidates(age_anchor_ms, &policy, &mut blockers, scan, deadline)?
        };
        if !orphans_complete {
            deferred_checks.push("orphan_scan".into());
        }
        drop(step);
        let step = crate::phase_telemetry::span("gc_plan_recovery_archives");
        let (recovery_archives, recovery_archive_inventory, archives_complete) =
            self.recovery_archive_candidates(age_anchor_ms, &policy, scan, deadline)?;
        if !archives_complete {
            deferred_checks.push("recovery_archives".into());
        }
        drop(step);
        let step = crate::phase_telemetry::span("gc_plan_gate_cache");
        // Rooted at the per-user cache directory, not at any worktree: that
        // is why no total here ever counted it (#295).
        let (mut size_records, size_records_complete) = match deadline {
            Some(deadline) => {
                match crate::measurement::load_size_records_until(&main_root, deadline) {
                    Some(records) => (records, true),
                    None => (crate::measurement::SizeRecords::default(), false),
                }
            }
            None => (crate::measurement::load_size_records(&main_root), true),
        };
        let (gate_cache, gate_caches) = if !size_records_complete || deadline_expired(deadline) {
            deferred_checks.push("gate_cache_inventory".into());
            (None, Vec::new())
        } else {
            // A configuration that does not load names no key, which leaves
            // every kind to the most-recent-use fallback.
            let configured_keys = crate::gates::load_gates(&main_root)
                .map(|gates| {
                    gates
                        .into_iter()
                        .filter_map(|gate| gate.managed_cache.map(|cache| cache.key))
                        .collect()
                })
                .unwrap_or_default();
            let gate_storage = self.storage_context().gate_storage_locations();
            match crate::gate_cache_gc::location_in(&main_root, &gate_storage) {
                Some(location) => {
                    if let Some(deadline) = deadline {
                        let (inventory, candidates, complete) = crate::gate_cache_gc::inspect_until(
                            &main_root,
                            &location,
                            crate::gate_cache_gc::KeepRule {
                                budget_bytes: policy.gate_cache_bytes_budget,
                                include_active: include_active_gate_cache,
                                configured_keys: &configured_keys,
                            },
                            crate::gate_cache_gc::AgeReference {
                                evaluated_at,
                                age_anchor_ms,
                            },
                            scan,
                            &mut size_records,
                            deadline,
                        );
                        if complete {
                            (inventory, candidates)
                        } else {
                            deferred_checks.push("gate_cache_inventory".into());
                            (None, Vec::new())
                        }
                    } else {
                        let (inventory, candidates) = crate::gate_cache_gc::inspect(
                            &main_root,
                            &location,
                            crate::gate_cache_gc::KeepRule {
                                budget_bytes: policy.gate_cache_bytes_budget,
                                include_active: include_active_gate_cache,
                                configured_keys: &configured_keys,
                            },
                            crate::gate_cache_gc::AgeReference {
                                evaluated_at,
                                age_anchor_ms,
                            },
                            scan,
                            &mut size_records,
                        );
                        (Some(inventory), candidates)
                    }
                }
                None => {
                    if deadline.is_some() {
                        deferred_checks.push("gate_cache_inventory".into());
                    }
                    (None, Vec::new())
                }
            }
        };
        drop(step);
        // The host environment build cache, this repository's part (#1275).
        // Inventory has fixed entry and time caps; an expired pass defers it
        // like the gate cache.
        let step = crate::phase_telemetry::span("gc_plan_environment_cache");
        let (environment_cache, environment_caches) = if deadline_expired(deadline) {
            deferred_checks.push("environment_cache_inventory".into());
            (None, Vec::new())
        } else {
            match GitRepo::discover(&main_root) {
                Ok(repo) => crate::environments::cache::host_gc_inventory_in(
                    self.storage_context().host_state_dir.as_deref(),
                    &crate::gates::git_origin_fingerprint(&repo),
                    deadline,
                ),
                Err(_) => (None, Vec::new()),
            }
        };
        if environment_cache
            .as_ref()
            .is_some_and(|cache| cache.refusal_code.as_deref() == Some("deadline_exceeded"))
        {
            deferred_checks.push("environment_cache_inventory".into());
        }
        drop(step);
        if scan.measures() && size_records_complete {
            crate::warn_unrecorded(
                "record gate cache sizes",
                crate::measurement::save_size_records(&main_root, &size_records),
            );
        }

        rows.sort_by_key(|row| (row.kind, row.id));
        let mut files = files.into_values().collect::<Vec<_>>();
        files.sort_by(|left, right| left.path.cmp(&right.path));
        // Ordered below, once the budget is known: which rule applies is a
        // function of how much is retained, so it cannot be decided yet.
        worktrees.sort_by_key(|worktree| worktree.session_id);
        blockers.sort_by(|left, right| {
            (&left.kind, left.id, &left.reason).cmp(&(&right.kind, right.id, &right.reason))
        });
        blockers.dedup();
        let mut blocker_facts = BTreeMap::<(String, Option<i64>), (u64, i64)>::new();
        for pin in &checkpoint_pin_releases {
            blocker_facts.insert(
                ("accepted_checkpoint".into(), Some(pin.queue_entry_id)),
                (pin.estimated_bytes, pin.recorded_at),
            );
        }
        for session in &live_sessions {
            blocker_facts.insert(
                ("live_session".into(), Some(session.id)),
                (0, session.created_at),
            );
        }
        for advisory in &advisories {
            blocker_facts.insert(
                ("outstanding_advisory".into(), Some(advisory.id)),
                (0, advisory.created_at),
            );
        }
        for exposure in &exposures {
            let estimated_bytes = exposure
                .promotion_sha
                .len()
                .saturating_add(exposure.paths.iter().map(String::len).sum::<usize>())
                .saturating_add(96) as u64;
            blocker_facts.insert(
                ("publication_exposure".into(), Some(exposure.id)),
                (estimated_bytes, exposure.created_at),
            );
        }
        for operation in &operations {
            blocker_facts.insert(
                ("unresolved_operation".into(), Some(operation.id)),
                (0, operation.created_at),
            );
        }
        for ((kind, id), retained_bytes) in &blocked_worktree_bytes {
            if let Some(session_id) = id
                && let Some(session) = sessions.get(session_id)
            {
                blocker_facts.insert(
                    (kind.clone(), *id),
                    (
                        *retained_bytes,
                        session.closed_at.unwrap_or(session.updated_at),
                    ),
                );
            }
        }
        let mut grouped = BTreeMap::<String, (usize, u64, Option<(i64, Option<i64>)>)>::new();
        for blocker in &blockers {
            let (retained_bytes, recorded_at) = blocker_facts
                .get(&(blocker.kind.clone(), blocker.id))
                .copied()
                .unwrap_or((0, 0));
            let entry = grouped.entry(blocker.kind.clone()).or_default();
            entry.0 += 1;
            entry.1 = entry.1.saturating_add(retained_bytes);
            if recorded_at > 0 {
                let member = (recorded_at, blocker.id);
                entry.2 = Some(entry.2.map_or(member, |oldest| {
                    if member.0 < oldest.0 || (member.0 == oldest.0 && member.1 < oldest.1) {
                        member
                    } else {
                        oldest
                    }
                }));
            }
        }
        let mut blocker_summary = grouped
            .into_iter()
            .map(|(kind, (count, retained_bytes, oldest))| {
                let age_policy_days = match kind.as_str() {
                    "accepted_checkpoint" => Some(0),
                    "publication_exposure" => Some(policy.publication_exposure_days),
                    "retention_age" => Some(policy.closed_worktrees_days),
                    _ => None,
                };
                let oldest_id = oldest.and_then(|(_, id)| id);
                let oldest_recorded_at = oldest.map(|(recorded_at, _)| recorded_at);
                let oldest_age_days =
                    oldest_recorded_at.map(|recorded_at| days_between(age_anchor_ms, recorded_at));
                let age_exceeded = age_policy_days
                    .zip(oldest_age_days)
                    .is_some_and(|(policy_days, age_days)| age_days >= policy_days);
                GcBlockerSummary {
                    kind,
                    count,
                    retained_bytes,
                    oldest_id,
                    oldest_recorded_at,
                    oldest_age_days,
                    age_policy_days,
                    age_exceeded,
                }
            })
            .collect::<Vec<_>>();
        blocker_summary.sort_by(|left, right| {
            right
                .retained_bytes
                .cmp(&left.retained_bytes)
                .then_with(|| right.count.cmp(&left.count))
                .then_with(|| left.kind.cmp(&right.kind))
        });
        let mut worktree_blocker_summary = blocked_worktree_bytes
            .iter()
            .filter_map(|((kind, id), retained_bytes)| {
                let blocker = blockers
                    .iter()
                    .find(|blocker| blocker.kind == *kind && blocker.id == *id)?;
                Some((blocker.kind.clone(), *retained_bytes))
            })
            .fold(
                BTreeMap::<String, (usize, u64)>::new(),
                |mut summary, (kind, bytes)| {
                    let entry = summary.entry(kind).or_default();
                    entry.0 += 1;
                    entry.1 = entry.1.saturating_add(bytes);
                    summary
                },
            )
            .into_iter()
            .map(|(kind, (count, retained_bytes))| GcWorktreeBlockerSummary {
                kind,
                count,
                retained_bytes,
            })
            .collect::<Vec<_>>();
        worktree_blocker_summary.sort_by(|left, right| {
            right
                .retained_bytes
                .cmp(&left.retained_bytes)
                .then_with(|| left.kind.cmp(&right.kind))
        });
        let estimated_reclaimable_bytes = rows
            .iter()
            .map(|row| row.estimated_bytes)
            .chain(
                files
                    .iter()
                    .map(|file| file.bytes_before.saturating_sub(file.bytes_after)),
            )
            .chain(worktrees.iter().map(|worktree| worktree.estimated_bytes))
            .chain(artifacts.iter().map(|artifact| artifact.estimated_bytes))
            .chain(orphans.iter().map(|orphan| orphan.estimated_bytes))
            .chain(gate_caches.iter().map(|cache| cache.estimated_bytes))
            .chain(environment_caches.iter().map(|cache| cache.estimated_bytes))
            .fold(0_u64, u64::saturating_add);
        let estimated_build_output_reclaimable_bytes = artifacts
            .iter()
            .map(|artifact| artifact.estimated_bytes)
            .chain(gate_caches.iter().map(|cache| cache.estimated_bytes))
            .chain(environment_caches.iter().map(|cache| cache.estimated_bytes))
            .fold(0_u64, u64::saturating_add);
        let estimated_declined_artifact_bytes = declined_artifacts
            .iter()
            .map(|artifact| artifact.estimated_bytes)
            .fold(0_u64, u64::saturating_add);
        let estimated_reclaimable_inodes = sum_inode_estimates(
            worktrees
                .iter()
                .map(|worktree| worktree.estimated_inodes)
                .chain(artifacts.iter().map(|artifact| artifact.estimated_inodes))
                .chain(orphans.iter().map(|orphan| orphan.estimated_inodes))
                .chain(gate_caches.iter().map(|cache| cache.estimated_inodes))
                .chain(
                    environment_caches
                        .iter()
                        .map(|cache| cache.estimated_inodes),
                ),
        );
        let estimated_build_output_reclaimable_inodes = sum_inode_estimates(
            artifacts
                .iter()
                .map(|artifact| artifact.estimated_inodes)
                .chain(gate_caches.iter().map(|cache| cache.estimated_inodes))
                .chain(
                    environment_caches
                        .iter()
                        .map(|cache| cache.estimated_inodes),
                ),
        );
        let estimated_declined_artifact_inodes = sum_inode_estimates(
            declined_artifacts
                .iter()
                .map(|artifact| artifact.estimated_inodes),
        );
        // Retained bytes describe disk pressure, not authorized work: every
        // byte held by a retained worktree plus every orphaned host root.
        let estimated_retained_bytes = orphans
            .iter()
            .map(|orphan| orphan.estimated_bytes)
            .fold(cleanup.estimated_retained_bytes, u64::saturating_add);
        let estimated_retained_inodes = sum_inode_estimates(
            cleanup
                .worktrees
                .iter()
                .map(|worktree| worktree.estimated_inodes)
                .chain(orphans.iter().map(|orphan| orphan.estimated_inodes)),
        );
        // Blocked bytes compare like with like: only worktree-scoped totals.
        // Row and file candidates live in the repository runtime directory and
        // were never counted as retained, so subtracting them would understate
        // what policy is actually holding back.
        let worktree_scoped_reclaimable = worktrees
            .iter()
            .map(|worktree| worktree.estimated_bytes)
            .chain(artifacts.iter().map(|artifact| artifact.estimated_bytes))
            .chain(orphans.iter().map(|orphan| orphan.estimated_bytes))
            .fold(0_u64, u64::saturating_add);
        let estimated_blocked_bytes =
            estimated_retained_bytes.saturating_sub(worktree_scoped_reclaimable);
        let worktree_scoped_reclaimable_inodes = sum_inode_estimates(
            worktrees
                .iter()
                .map(|worktree| worktree.estimated_inodes)
                .chain(artifacts.iter().map(|artifact| artifact.estimated_inodes))
                .chain(orphans.iter().map(|orphan| orphan.estimated_inodes)),
        );
        let estimated_blocked_inodes = estimated_retained_inodes
            .zip(worktree_scoped_reclaimable_inodes)
            .map(|(retained, reclaimable)| retained.saturating_sub(reclaimable));

        // Being over budget now decides what a bounded `gc apply` spends its
        // time on, rather than only setting a flag somebody reads (#176).
        // `gc_apply_bounded` drains these lists in order and stops at its
        // deadline, so the front of the list is the part that is real.
        let policy_budget = policy.retained_bytes_budget;
        // Orphaned roots that were not sized are unknown bytes too, so they
        // count against the total's completeness exactly as unmeasured
        // worktrees do. Only `Over` is conclusive from a floor (#176).
        let unmeasured_directory_count =
            cleanup.unmeasured_worktree_count + if scan.measures() { 0 } else { orphans.len() };
        let retained_total = crate::MeasuredTotal {
            bytes: estimated_retained_bytes,
            measured: cleanup
                .worktrees
                .len()
                .saturating_sub(cleanup.unmeasured_worktree_count),
            unmeasured: unmeasured_directory_count,
            oldest_measured_at_ms: cleanup.sizes_measured_at_ms,
        };
        let mut budget_verdict = crate::budget_verdict(&retained_total, policy_budget);
        let reclaim_order =
            crate::reclaim_order::order_for(estimated_retained_bytes, policy_budget);
        crate::reclaim_order::sort_by_order(&mut worktrees, reclaim_order, |worktree| {
            crate::ReclaimRanking {
                id: worktree.session_id,
                retained_since_ms: worktree.closed_at,
                estimated_bytes: worktree.estimated_bytes,
            }
        });
        crate::reclaim_order::sort_by_order(&mut artifacts, reclaim_order, |artifact| {
            crate::ReclaimRanking {
                id: artifact.session_id,
                // Build caches record idleness, not a closing time. Converting
                // it back to an instant keeps one comparison rule for every
                // kind of reclamation instead of a second rule for this one.
                retained_since_ms: evaluated_at
                    .saturating_sub(i64::from(artifact.idle_days).saturating_mul(MILLIS_PER_DAY)),
                estimated_bytes: artifact.estimated_bytes,
            }
        });
        // Orphaned roots carry no age -- their owning database is gone, which
        // is what makes them orphans -- so the budget rule has nothing extra
        // to say about them and routing them through it would be ordering
        // theatre. Bytes are the only fact available, and the largest
        // abandoned root is the one a bounded apply should reach first either
        // way. Path breaks ties so the plan stays byte-identical run to run.
        orphans.sort_by(|left, right| {
            right
                .estimated_bytes
                .cmp(&left.estimated_bytes)
                .then_with(|| left.worktree_root.cmp(&right.worktree_root))
        });

        let step = crate::phase_telemetry::span("gc_plan_worktree_reconciliation");
        let reconciliation =
            self.reconcile_worktree_directories_until(scan.measures(), deadline)?;
        drop(step);
        if !reconciliation.complete {
            deferred_checks.push("unclaimed_worktrees".into());
        }
        // A partial inventory can only establish that the recorded floor is
        // over budget. It cannot turn an under-budget floor into a pass.
        if (exclude_orphans || !deferred_checks.is_empty())
            && budget_verdict == crate::BudgetVerdict::Within
        {
            budget_verdict = crate::BudgetVerdict::Unknown;
        }
        deferred_checks.sort();
        deferred_checks.dedup();
        if deadline_expired(deadline) {
            deferred_checks.push("plan_deadline".into());
            deferred_checks.sort();
            deferred_checks.dedup();
        }
        let clears_retained_bytes_budget = !exclude_orphans
            && deferred_checks.is_empty()
            && crate::reclaim_order::clears_budget(
                estimated_retained_bytes,
                policy_budget,
                worktree_scoped_reclaimable,
            );

        let mut plan = GcPlan {
            schema_version: GC_PLAN_SCHEMA_VERSION,
            digest: String::new(),
            evaluated_at,
            age_anchor_ms: Some(age_anchor_ms),
            policy,
            retention_config_warnings,
            rows,
            files,
            worktrees,
            artifacts,
            orphans,
            gate_caches,
            environment_caches,
            recovery_archives,
            blockers,
            checkpoint_pin_releases,
            publication_exposure_expiries,
            blocker_summary,
            worktree_blocker_summary,
            declined_artifacts,
            estimated_reclaimable_bytes,
            estimated_reclaimable_inodes,
            estimated_retained_bytes,
            estimated_retained_inodes,
            estimated_blocked_bytes,
            estimated_blocked_inodes,
            estimated_declined_artifact_bytes,
            estimated_declined_artifact_inodes,
            gate_cache,
            environment_cache,
            estimated_build_output_reclaimable_bytes,
            estimated_build_output_reclaimable_inodes,
            reclaim_order,
            retained_bytes_deficit: crate::reclaim_order::deficit_bytes(
                estimated_retained_bytes,
                policy_budget,
            ),
            clears_retained_bytes_budget,
            // Sizing unclaimed directories is another full walk, so it
            // belongs to whichever pass was already paying for walks.
            reconciliation: Some(reconciliation),
            closed_worktrees: crate::retention::ClosedWorktreeSummary::from_cleanup(
                &cleanup,
                &sessions.values().cloned().collect::<Vec<_>>(),
                &main_root,
            ),
            unmeasured_directory_count,
            sizes_measured_at_ms: cleanup.sizes_measured_at_ms,
            budget_verdict,
            recovery_archive_inventory,
            artifact_worktrees_not_scanned,
            deferred_checks: deferred_checks.clone(),
            auto_cleanup: None,
            checkout_retirement_keeps: Vec::new(),
            checkout_retirement_would_force: Vec::new(),
        };
        // Reporting only and outside the digest: what the last unattended
        // pass removed and why it kept the rest (#588).
        let step = crate::phase_telemetry::span("gc_plan_cleanup_reports");
        plan.auto_cleanup = self.last_auto_cleanup_report();
        plan.checkout_retirement_keeps = self.checkout_retirement_keep_report();
        plan.checkout_retirement_would_force = self.checkout_retirement_would_force_report();
        drop(step);
        if scan.measures() && plan.deferred_checks.is_empty() {
            plan.finish_digest()?;
        }
        if deadline_expired(deadline) {
            plan.digest.clear();
            plan.deferred_checks.push("plan_deadline".into());
            plan.deferred_checks.sort();
            plan.deferred_checks.dedup();
            if plan.budget_verdict == crate::BudgetVerdict::Within {
                plan.budget_verdict = crate::BudgetVerdict::Unknown;
            }
            plan.clears_retained_bytes_budget = false;
        }
        Ok(plan)
    }

    pub fn gc_apply(&mut self, confirm: &str) -> Result<GcApplyReport, BrokerOpError> {
        self.gc_apply_bounded(confirm, None)
    }

    /// Apply a plan made with `--include-active-gate-cache`. The digest binds
    /// the exact candidate set, so a plain apply of such a digest is refused
    /// as stale rather than silently taking the narrower set.
    pub fn gc_apply_including_active_gate_cache(
        &mut self,
        confirm: &str,
    ) -> Result<GcApplyReport, BrokerOpError> {
        self.gc_apply_with(confirm, None, true, None)
    }

    /// CLI apply uses the same scan mode as the plan command. An existing
    /// journal is still resumed directly; this deadline only covers the fresh
    /// plan needed when no journal exists.
    pub(crate) fn gc_apply_for_cli(
        &mut self,
        confirm: &str,
        include_active_gate_cache: bool,
        full_scan: bool,
        exclude_orphans: bool,
    ) -> Result<GcApplyReport, BrokerOpError> {
        let planning_deadline = (!full_scan).then(|| Instant::now() + MANUAL_GC_PLAN_BUDGET);
        // The explicit apply confirms checkout trash entries nothing else
        // can (their mover's start time was unreadable), when they still
        // match their recorded identity and no open session uses the path.
        self.confirm_stale_pending_trash_rows();
        // The operator's `gc apply` waits for a holder; every other apply
        // (a broker open resuming a confirmed journal) fails fast.
        self.gc_apply_with_scope(
            confirm,
            None,
            include_active_gate_cache,
            planning_deadline,
            exclude_orphans,
            GC_LOCK_FOREGROUND_WAIT,
        )
    }

    /// The retention summary `doctor`, `certify` and the verify loop report.
    ///
    /// All three run unattended, so this takes the recorded-size path. Its
    /// counts are exact; its byte totals are floors, and `budget_verdict` says
    /// which questions those floors can answer (#176).
    pub fn gc_health(&mut self) -> Result<GcHealth, BrokerOpError> {
        let plan = self.gc_plan_recorded()?;
        self.gc_health_for_plan(plan, None)
    }

    pub(crate) fn gc_health_until(
        &mut self,
        deadline: std::time::Instant,
    ) -> Result<GcHealth, BrokerOpError> {
        let plan = self.gc_plan_scanned_until(crate::SizeScan::Recorded, false, Some(deadline))?;
        self.gc_health_for_plan(plan, Some(deadline))
    }

    fn gc_health_for_plan(
        &self,
        mut plan: GcPlan,
        deadline: Option<std::time::Instant>,
    ) -> Result<GcHealth, BrokerOpError> {
        let journal = if deadline.is_some_and(|deadline| std::time::Instant::now() >= deadline) {
            plan.deferred_checks.push("gc_journal".into());
            None
        } else {
            let _span = crate::phase_telemetry::span("gc_health_journal");
            load_journal(&self.main_root().join(".aethyme/gc-journal.json"))?
        };
        plan.deferred_checks.sort();
        plan.deferred_checks.dedup();
        if !plan.deferred_checks.is_empty() {
            if plan.budget_verdict == crate::BudgetVerdict::Within {
                plan.budget_verdict = crate::BudgetVerdict::Unknown;
            }
            plan.clears_retained_bytes_budget = false;
        }
        let over_retained_bytes_budget = plan.budget_verdict.exceeded();
        Ok(GcHealth {
            deferred_checks: plan.deferred_checks,
            policy: plan.policy,
            retention_config_warnings: plan.retention_config_warnings,
            pending_recovery_digest: journal.map(|journal| journal.digest),
            candidate_rows: plan.rows.len(),
            candidate_files: plan.files.len(),
            candidate_worktrees: plan.worktrees.len(),
            candidate_artifacts: plan.artifacts.len(),
            candidate_orphans: plan.orphans.len(),
            estimated_reclaimable_bytes: plan.estimated_reclaimable_bytes,
            estimated_reclaimable_inodes: plan.estimated_reclaimable_inodes,
            estimated_retained_bytes: plan.estimated_retained_bytes,
            estimated_retained_inodes: plan.estimated_retained_inodes,
            estimated_blocked_bytes: plan.estimated_blocked_bytes,
            estimated_blocked_inodes: plan.estimated_blocked_inodes,
            over_retained_bytes_budget,
            retained_bytes_deficit: plan.retained_bytes_deficit,
            clears_retained_bytes_budget: plan.clears_retained_bytes_budget,
            reclaim_order: plan.reclaim_order,
            budget_verdict: plan.budget_verdict,
            unmeasured_directory_count: plan.unmeasured_directory_count,
            artifact_worktrees_not_scanned: plan.artifact_worktrees_not_scanned,
            sizes_measured_at_ms: plan.sizes_measured_at_ms,
            blockers: plan.blockers.len(),
            unclaimed_worktree_count: plan
                .reconciliation
                .as_ref()
                .map_or(0, |sweep| sweep.unclaimed_count),
            unclaimed_worktree_bytes: plan
                .reconciliation
                .as_ref()
                .map_or(0, |sweep| sweep.unclaimed_bytes),
            closed_worktrees: plan.closed_worktrees,
        })
    }

    /// Continue only a GC plan that an operator already authorized, then run
    /// the autonomous artifact sweep.
    ///
    /// Startup resumes only a durable GC plan that an operator already
    /// authorized. Its bounded autonomous sweep may reclaim rebuildable
    /// artifacts and remove a closed checkout only when the existing policy
    /// and ownership proofs pass; it does not create cleanup authority.
    pub(crate) fn resume_gc_maintenance(&mut self) -> Result<Option<GcApplyReport>, BrokerOpError> {
        let continuation_worker = std::env::var_os(ARTIFACT_SWEEP_WORKER_ENV).is_some();
        if continuation_worker {
            // This process must not resume an operator-authorized GC journal.
            // It enters only the explicit artifact or whole-checkout request
            // lane after Broker::open returns.
            return Ok(None);
        }
        // Rotation publishes a durable witness before it changes the shared
        // cache store, then requests the detached worker. A crash between
        // those operations must not leave the retired store undiscoverable
        // until another preparation writer runs. This bounded, read-only
        // probe uses the Broker-captured cache root and only requests the
        // existing cache-only continuation; it is never deletion authority.
        {
            let _span = crate::phase_telemetry::span("open_gc_rotation_debt");
            crate::warn_unrecorded(
                "record preparation-cache rotation recovery request",
                self.request_recovery_for_rotation_debt(),
            );
        }
        let policy = {
            let _span = crate::phase_telemetry::span("open_gc_retention_policy");
            load_retention_policy(self.main_root())?
        };
        let resumed = self.resume_startup_gc_journal(Some(policy.startup_budget_ms))?;
        // A pending journal that backoff skipped leaves its remaining
        // candidates on disk while the sweep below runs. That is the state a
        // budget-limited resume already leaves: the sweep takes the GC lock
        // and re-proves every directory it removes, and each journal step
        // re-proves its own candidate when it runs, treating one that is
        // already gone as done.
        // The sweep only reclaims rebuildable caches, and this runs inside
        // broker open: its failure must not stop every command.
        {
            let _span = crate::phase_telemetry::span("open_gc_inline_sweep");
            crate::warn_unrecorded(
                "run bounded inline artifact sweep",
                self.sweep_artifacts_on_open(&policy),
            );
        }
        // Inline admission stays capped at 250 ms. The detached worker
        // continues cache recovery from its own request and whole-checkout
        // cleanup only from its separate deferral request.
        {
            let _span = crate::phase_telemetry::span("open_gc_worker_admission");
            crate::warn_unrecorded(
                "start artifact sweep continuation worker",
                self.admit_worker_after_open(),
            );
        }
        Ok(resumed)
    }

    /// Resume a confirmed GC journal without probing preparation-cache debt,
    /// sweeping artifacts, or admitting the detached maintenance worker.
    /// Explicit cleanup resolve uses this open-time path because it must keep
    /// normal writable-open recovery while avoiding unrelated cleanup work.
    pub(crate) fn resume_confirmed_gc_journal_only(
        &mut self,
    ) -> Result<Option<GcApplyReport>, BrokerOpError> {
        if std::env::var_os(ARTIFACT_SWEEP_WORKER_ENV).is_some() {
            // Worker processes have their own scoped continuation lane and
            // must not resume operator-authorized whole-repository journals.
            return Ok(None);
        }
        self.resume_startup_gc_journal(None)
    }

    fn resume_startup_gc_journal(
        &mut self,
        startup_budget_ms: Option<u64>,
    ) -> Result<Option<GcApplyReport>, BrokerOpError> {
        let _span = crate::phase_telemetry::span("open_gc_confirmed_journal");
        let journal_path = self.main_root().join(".aethyme/gc-journal.json");
        let Some(journal) = load_journal(&journal_path)? else {
            crate::warn_unrecorded(
                "clear the remembered GC journal resume failure",
                self.forget_gc_resume_failure(),
            );
            return Ok(None);
        };
        let budget_ms = match startup_budget_ms {
            Some(budget_ms) => budget_ms,
            None => {
                let _span = crate::phase_telemetry::span("open_gc_retention_policy");
                load_retention_policy(self.main_root())?.startup_budget_ms
            }
        };
        self.apply_confirmed_gc_journal(journal, budget_ms)
    }

    /// Clear a remembered resume failure once it can no longer apply: the
    /// journal finished, or `gc abandon` (which opens a read-only snapshot
    /// and cannot write meta) archived it. One meta read per writable open
    /// without a journal; a write only when a record is present.
    fn forget_gc_resume_failure(&mut self) -> Result<(), BrokerOpError> {
        let record = self.store().meta_get(resume_backoff::FAILURE_KEY)?;
        if record.is_some_and(|value| !value.is_empty()) {
            self.store().meta_set(resume_backoff::FAILURE_KEY, "")?;
        }
        Ok(())
    }

    fn apply_confirmed_gc_journal(
        &mut self,
        journal: GcJournal,
        startup_budget_ms: u64,
    ) -> Result<Option<GcApplyReport>, BrokerOpError> {
        self.apply_confirmed_gc_journal_at(journal, startup_budget_ms, now_ms())
    }

    /// Resume a confirmed journal at `now_ms`, unless its last open-time
    /// resume failed deterministically on these exact journal bytes within
    /// the backoff window (`None`). Such a failure is remembered and returned
    /// once, naming the commands that finish or archive the journal; an
    /// unchanged failing journal then costs nothing on the commands that
    /// follow. A failure the next open may not repeat (a held GC lock, a busy
    /// database, I/O) is returned unchanged and arms nothing, as before.
    fn apply_confirmed_gc_journal_at(
        &mut self,
        journal: GcJournal,
        startup_budget_ms: u64,
        now_ms: i64,
    ) -> Result<Option<GcApplyReport>, BrokerOpError> {
        let journal_path = self.main_root().join(".aethyme/gc-journal.json");
        let record = self.store().meta_get(resume_backoff::FAILURE_KEY)?;
        let record = record.filter(|value| !value.is_empty());
        if let Some(fingerprint) = resume_backoff::journal_fingerprint(&journal_path)
            && resume_backoff::active(record.as_deref(), &fingerprint, now_ms)
        {
            crate::phase_telemetry::add("gc_journal_resume_backoff_skipped", Duration::ZERO);
            return Ok(None);
        }
        match self.gc_apply_bounded(&journal.digest, Some(startup_budget_ms)) {
            Ok(report) => {
                if record.is_some() {
                    crate::warn_unrecorded(
                        "clear the remembered GC journal resume failure",
                        self.store().meta_set(resume_backoff::FAILURE_KEY, ""),
                    );
                }
                Ok(Some(report))
            }
            Err(error) => {
                crate::phase_telemetry::add("gc_journal_resume_failed", Duration::ZERO);
                if !resume_backoff::is_deterministic(&error) {
                    return Err(error);
                }
                crate::phase_telemetry::add("gc_journal_resume_backoff_armed", Duration::ZERO);
                // Fingerprint the bytes left now: a partial run rewrites the
                // journal before it fails.
                if let Some(fingerprint) = resume_backoff::journal_fingerprint(&journal_path) {
                    let value = resume_backoff::failure_record(&fingerprint, now_ms);
                    crate::warn_unrecorded(
                        "remember the failed GC journal resume",
                        self.store().meta_set(resume_backoff::FAILURE_KEY, &value),
                    );
                }
                Err(BrokerOpError::GcJournalResumeFailed {
                    digest: journal.digest,
                    reason: error.to_string(),
                    retry_after_minutes: resume_backoff::RETRY_AFTER_MINUTES,
                })
            }
        }
    }

    fn request_recovery_for_rotation_debt(&mut self) -> Result<(), BrokerOpError> {
        let storage = self.storage_context();
        let cache_root_bindings = self.preparation_cache_root_bindings_for_maintenance()?;
        let probe_deadline = Instant::now() + PREPARATION_ROTATION_DEBT_PROBE_BUDGET;
        let probe = if let Some(resource_db_path) = storage.host_resource_db_path.as_deref() {
            if cache_root_bindings.is_empty() {
                crate::preparation::rotation_debt::DebtProbe::Unknown
            } else {
                let mut aggregate = crate::preparation::rotation_debt::DebtProbe::NoDebt;
                for binding in &cache_root_bindings {
                    let current = if binding.validate().is_ok() {
                        crate::preparation::probe_rotation_recovery(
                            &binding.path,
                            binding.identity.as_deref(),
                            resource_db_path,
                            PREPARATION_ROTATION_DEBT_PROBE_MAX_ENTRIES,
                            probe_deadline,
                        )
                    } else {
                        crate::preparation::rotation_debt::DebtProbe::Unknown
                    };
                    aggregate = match (aggregate, current) {
                        (_, crate::preparation::rotation_debt::DebtProbe::Unknown)
                        | (crate::preparation::rotation_debt::DebtProbe::Unknown, _) => {
                            crate::preparation::rotation_debt::DebtProbe::Unknown
                        }
                        (_, crate::preparation::rotation_debt::DebtProbe::Pending)
                        | (crate::preparation::rotation_debt::DebtProbe::Pending, _) => {
                            crate::preparation::rotation_debt::DebtProbe::Pending
                        }
                        _ => crate::preparation::rotation_debt::DebtProbe::NoDebt,
                    };
                    if aggregate == crate::preparation::rotation_debt::DebtProbe::Unknown {
                        break;
                    }
                }
                aggregate
            }
        } else {
            crate::preparation::rotation_debt::DebtProbe::Unknown
        };
        if probe == crate::preparation::rotation_debt::DebtProbe::NoDebt
            || self.artifact_sweep_recovery_requested()?
        {
            return Ok(());
        }
        // Keep one durable request pending while the root is Pending or
        // Unknown. Do not bump its generation on every ordinary open: a
        // previous worker may have intentionally set retry backoff after
        // making no progress.
        self.persist_artifact_sweep_recovery_request()
    }

    /// Run the autonomous artifact sweep now with the full policy budget,
    /// scaled by disk pressure, regardless of cadence. Safety rules are the
    /// ones broker open applies; only the budget and the schedule differ.
    pub fn gc_sweep_artifacts(&mut self) -> Result<ArtifactSweepReport, BrokerOpError> {
        let policy = load_retention_policy(self.main_root())?;
        // An explicit sweep (an operator's, or the scheduled service's tick)
        // confirms the checkout trash entries no process table can: their
        // mover's start time was unreadable (a sandboxed command), so the
        // paced deleter would keep them forever. The proofs are those of
        // `gc apply`, which applies them whatever plan it is given: the entry
        // still has its recorded identity, it is over a day old, and no open
        // session uses its path. Nothing is deleted here; the paced host
        // deleter removes confirmed entries with its own checks.
        // A read-only snapshot (`--read-only-snapshot`) writes nothing.
        let reconcile = if self.store_ref().is_read_only() {
            crate::broker::StaleTrashReconcile::default()
        } else {
            let _span = crate::phase_telemetry::span("gc_sweep_confirm_stale_trash");
            self.reconcile_stale_pending_trash_rows()
        };
        // A rebound confirmed row is deletable again: the paced deleter
        // takes it with its usual checks.
        if reconcile.confirmed > 0 || reconcile.rebound > 0 {
            self.request_checkout_retirement_run();
        }
        let (budget_ms, urgency) = self.artifact_sweep_budget(&policy, ArtifactSweepScope::Drain);
        let outcome = self.sweep_artifacts_autonomously(&policy, ArtifactSweepScope::Drain)?;
        let artifact_lane = last_artifact_sweep_lane();
        let checkout_trash = CheckoutTrashBacklog {
            confirmed_this_pass: reconcile.confirmed,
            dropped_missing_this_pass: reconcile.dropped_missing,
            kept_too_young: reconcile.too_young,
            kept_identity_changed: reconcile.identity_changed,
            kept_session_in_use: reconcile.session_in_use,
            kept_trash_unavailable: reconcile.trash_unavailable,
            confirmed_dropped_missing_this_pass: reconcile.confirmed_dropped_missing,
            rebound_this_pass: reconcile.rebound,
            rebind_refused_this_pass: reconcile.rebind_refused,
            rebind_proven_old_devices_mixed_this_pass: reconcile.rebind_proven_old_devices_mixed,
            ..self.checkout_trash_backlog_summary()
        };
        crate::phase_telemetry::attach(
            "gc_sweep_pass",
            serde_json::json!({
                "artifact_lane": artifact_lane.as_str(),
                "artifact_complete": outcome.complete,
                "directories_reclaimed": outcome.directories_reclaimed,
                "trash_confirmed": checkout_trash.confirmed_this_pass,
                "trash_deletable": checkout_trash.deletable,
                "trash_pending": checkout_trash.pending,
                "trash_stale_pending": checkout_trash.stale_pending,
                "trash_dropped_missing": checkout_trash.dropped_missing_this_pass,
                "trash_confirmed_dropped_missing": checkout_trash.confirmed_dropped_missing_this_pass,
                "trash_identity_changed": checkout_trash.identity_changed,
                "trash_rebound": checkout_trash.rebound_this_pass,
                "trash_rebind_refused": checkout_trash.rebind_refused_this_pass,
                "trash_rebind_proven_old_devices_mixed": checkout_trash
                    .rebind_proven_old_devices_mixed_this_pass,
                "trash_failing": checkout_trash.failing,
                "trash_in_use": checkout_trash.in_use,
            }),
        );
        // The launcher admits artifact, checkout-cleanup and compaction work.
        // A compact-only backlog must not depend on a checkout-cleanup request.
        crate::warn_unrecorded(
            "start deferred artifact or checkout recovery worker",
            self.maybe_start_artifact_sweep_worker(false),
        );
        Ok(ArtifactSweepReport {
            at_ms: now_ms(),
            scope: ArtifactSweepScope::Drain.label(),
            directories_reclaimed: outcome.directories_reclaimed,
            entries_reclaimed: outcome.entries_reclaimed,
            observed_logical_file_bytes: outcome.observed_logical_file_bytes,
            preparation_cache_bytes_reclaimed: outcome.preparation_cache_bytes_reclaimed,
            bytes_accounting_complete: outcome.bytes_accounting_complete,
            blockers: outcome.blockers,
            headroom_threshold_bytes: artifact_sweep_headroom_threshold(
                policy.artifact_sweep_headroom_bytes,
            ),
            complete: outcome.complete,
            budget_ms,
            disk_pressured: urgency == crate::disk_headroom::SweepUrgency::Pressured,
            legacy_unscoped_state: self.legacy_artifact_sweep_state(),
            artifact_lane,
            checkout_trash,
            auto_cleanup: outcome.auto_cleanup,
        })
    }

    /// Continue an unfinished artifact sweep with the full budget, if one is pending.
    /// `finish` pays the deferred artifact work while leaving the separate
    /// whole-checkout cleanup lane to the general sweep scopes.
    pub(crate) fn continue_artifact_sweep_backlog(
        &mut self,
    ) -> Result<Option<ArtifactSweepOutcome>, BrokerOpError> {
        if !self.artifact_sweep_backlog_pending()? {
            return Ok(None);
        }
        let policy = load_retention_policy(self.main_root())?;
        self.sweep_artifacts_autonomously(&policy, ArtifactSweepScope::FinishDrain)
            .map(Some)
    }

    /// Persist an automatic recovery request when an admission failure or an
    /// unfinished bounded sweep has exposed durable cache backlog. The marker
    /// is intentionally separate from the cadence/cursor state: normal broker
    /// opens can request a worker without pretending that the foreground pass
    /// finished or resetting its resume point.
    /// Record the durable request without launching the detached process.
    /// Preparation uses this while holding its shared-cache lease, then starts
    /// the worker only after the lease has been released successfully.
    pub(crate) fn persist_artifact_sweep_recovery_request(&mut self) -> Result<(), BrokerOpError> {
        let prior = self
            .artifact_sweep_meta_get(ARTIFACT_SWEEP_RECOVERY_REQUESTED_KEY)?
            .and_then(|value| value.parse::<i64>().ok())
            .unwrap_or(0);
        // Treat every pressure refusal as a fresh generation. The worker
        // compares this token before clearing its request, so a new refusal
        // racing the end of a complete lap cannot disappear.
        let requested_at = now_ms().max(prior.saturating_add(1)).max(1);
        self.artifact_sweep_meta_set(
            ARTIFACT_SWEEP_RECOVERY_REQUESTED_KEY,
            &requested_at.to_string(),
        )?;
        self.artifact_sweep_meta_set(ARTIFACT_SWEEP_RETRY_AFTER_KEY, "")?;
        // Someone found work or needs space now: the worker's cache lane does
        // not rest, and a lap in progress may have passed that session.
        self.artifact_sweep_meta_set(ARTIFACT_SWEEP_REST_UNTIL_KEY, "")?;
        self.artifact_sweep_meta_set(ARTIFACT_SWEEP_EMPTY_LAP_KEY, "")?;
        Ok(())
    }

    /// Persist a whole-checkout cleanup generation for an atomically queued
    /// terminal obligation. This is used after the close transaction and
    /// tries the GC lock itself, without waiting.
    ///
    /// A held GC lock is the expected case, not a failure: the background
    /// worker holds it for most of a run. The cleanup request is already
    /// committed in the close transaction's outbox, and whoever holds the
    /// lock is followed by an outbox reconcile that queues it (the running
    /// worker before its requested-cleanup lane, every broker open, every
    /// worker start), so nothing waits and nothing warns.
    pub(crate) fn request_checkout_cleanup_after_close(
        &mut self,
        session_id: i64,
    ) -> Result<PostCloseCleanupWake, BrokerOpError> {
        let root = self.main_root().to_path_buf();
        let _lock = match GcLock::acquire(&root) {
            Ok(lock) => lock,
            Err(BrokerOpError::GcLocked { pid }) => {
                crate::phase_telemetry::add("post_close_cleanup_wake_deferred", Duration::ZERO);
                return Ok(PostCloseCleanupWake::DeferredToHolder { pid });
            }
            Err(error) => return Err(error),
        };
        self.request_checkout_cleanup_after_close_under_gc_lock(session_id)?;
        Ok(PostCloseCleanupWake::Queued)
    }

    /// Under-lock half of [`Self::request_checkout_cleanup_after_close`].
    /// Callers already holding `GcLock` must use this method to avoid
    /// recursive lock acquisition.
    pub(crate) fn request_checkout_cleanup_after_close_under_gc_lock(
        &mut self,
        session_id: i64,
    ) -> Result<(), BrokerOpError> {
        let Some(request) = self.store().pending_checkout_cleanup_request(session_id)? else {
            return Ok(());
        };
        if request.completed_at_ms.is_some() {
            return Ok(());
        }
        let session = self.store().session(session_id)?;
        if session.origin != crate::SessionOrigin::Spawned
            || !session.status.is_closed()
            || session.cleanup_state != crate::SessionCleanupState::Closed
        {
            return Ok(());
        }
        let cleanup_allowed =
            crate::AutoCleanupPolicy::load(self.main_root()).is_ok_and(|policy| {
                policy.auto_remove && !policy.is_pinned(Path::new(&session.worktree_path))
            });
        if !cleanup_allowed {
            return Ok(());
        }
        self.queue_pending_checkout_cleanup_generation(request.not_before_ms)
    }

    fn queue_pending_checkout_cleanup_generation(
        &mut self,
        not_before_ms: i64,
    ) -> Result<(), BrokerOpError> {
        let requested = self
            .artifact_sweep_meta_get(AUTO_CHECKOUT_CLEANUP_REQUESTED_KEY)?
            .and_then(|value| value.parse::<i64>().ok())
            .unwrap_or(0);
        let completed = self
            .artifact_sweep_meta_get(AUTO_CHECKOUT_CLEANUP_COMPLETED_KEY)?
            .and_then(|value| value.parse::<i64>().ok())
            .unwrap_or(0);
        let generation = if requested > completed {
            requested
        } else {
            now_ms()
                .max(requested.saturating_add(1))
                .max(completed.saturating_add(1))
                .max(1)
        };
        if generation != requested {
            self.artifact_sweep_meta_set(
                AUTO_CHECKOUT_CLEANUP_REQUESTED_KEY,
                &generation.to_string(),
            )?;
        }
        let next_due = self
            .store()
            .next_pending_checkout_cleanup_at()?
            .unwrap_or(not_before_ms)
            .min(not_before_ms);
        // Routine outbox reconciliation must not clear a retained target's
        // cooldown merely because its original grace period has elapsed.
        let now = now_ms();
        let existing_retry = self
            .artifact_sweep_meta_get(AUTO_CHECKOUT_CLEANUP_RETRY_AFTER_KEY)?
            .and_then(|value| value.parse::<i64>().ok())
            .filter(|retry| *retry > now)
            .unwrap_or(0);
        let retry_after = if next_due > now {
            next_due.max(existing_retry)
        } else {
            existing_retry
        };
        self.artifact_sweep_meta_set(
            AUTO_CHECKOUT_CLEANUP_RETRY_AFTER_KEY,
            &if retry_after > now {
                retry_after.to_string()
            } else {
                String::new()
            },
        )?;
        Ok(())
    }

    /// Recover a crash between the session-close transaction and its worker
    /// wake-up. The outbox is small and indexed by due time; it does not scan
    /// session history.
    fn reconcile_checkout_cleanup_outbox(&mut self) -> Result<(), BrokerOpError> {
        let Some(next_due) = self.store().next_pending_checkout_cleanup_at()? else {
            return Ok(());
        };
        let root = self.main_root().to_path_buf();
        let Ok(_lock) = GcLock::acquire(&root) else {
            return Ok(());
        };
        if !crate::AutoCleanupPolicy::load(self.main_root()).is_ok_and(|policy| policy.auto_remove)
        {
            return Ok(());
        }
        self.queue_pending_checkout_cleanup_generation(next_due)
    }

    fn is_session_retirement_state_unavailable(error: &BrokerOpError) -> bool {
        matches!(
            error,
            BrokerOpError::Store(
                crate::BrokerError::SessionRetirementDatabaseBusy
                    | crate::BrokerError::InvalidSessionRetirementState(_)
            )
        )
    }

    fn note_invalid_session_retirement_state(&mut self, error: &BrokerOpError) {
        if matches!(
            error,
            BrokerOpError::Store(crate::BrokerError::InvalidSessionRetirementState(_))
        ) {
            match self
                .store()
                .meta_get_for_session_retirement(ARTIFACT_SWEEP_WORKER_STATUS_KEY)
            {
                Ok(current) if current.as_deref() == Some("session_retirement_state_invalid") => {}
                Ok(current) => crate::warn_unrecorded(
                    "record invalid session-retirement state",
                    self.store()
                        .meta_compare_and_set_for_session_retirement(
                            ARTIFACT_SWEEP_WORKER_STATUS_KEY,
                            current.as_deref(),
                            "session_retirement_state_invalid",
                        )
                        .map(|_| ()),
                ),
                Err(crate::BrokerError::SessionRetirementDatabaseBusy) => {}
                Err(error) => crate::warn_unrecorded(
                    "record invalid session-retirement state",
                    Err::<(), _>(error),
                ),
            }
        }
    }

    fn note_session_retirement_state_unavailable(&mut self, error: &BrokerOpError) {
        match error {
            BrokerOpError::Store(crate::BrokerError::SessionRetirementDatabaseBusy) => {
                crate::warn_unrecorded(
                    "read or update durable session-retirement state",
                    Err::<(), _>(crate::BrokerError::SessionRetirementDatabaseBusy),
                );
            }
            BrokerOpError::Store(crate::BrokerError::InvalidSessionRetirementState(_)) => {
                self.note_invalid_session_retirement_state(error);
                // Keep the diagnostic stable and avoid echoing persisted bytes.
                crate::warn_unrecorded(
                    "read durable session-retirement state",
                    Err::<(), _>("invalid versioned state"),
                );
            }
            _ => {}
        }
    }

    fn load_session_retirement_state(
        &mut self,
    ) -> Result<(Option<String>, SessionRetirementRequestState), BrokerOpError> {
        let raw = self
            .store()
            .meta_get_for_session_retirement(SESSION_RETIREMENT_STATE_KEY)?;
        let Some(encoded) = raw.as_deref() else {
            return Ok((raw, SessionRetirementRequestState::default()));
        };
        let state =
            serde_json::from_str::<SessionRetirementRequestState>(encoded).map_err(|error| {
                crate::BrokerError::InvalidSessionRetirementState(format!(
                    "malformed versioned state: {error}"
                ))
            })?;
        if state.version != SESSION_RETIREMENT_STATE_VERSION
            || state.requested_generation < 0
            || state.completed_generation < 0
            || state.completed_generation > state.requested_generation
            || state.retry_after_ms < 0
        {
            return Err(crate::BrokerError::InvalidSessionRetirementState(
                "unsupported or inconsistent versioned state".into(),
            )
            .into());
        }
        Ok((raw, state))
    }

    fn store_session_retirement_state(
        &mut self,
        expected: Option<&str>,
        state: &SessionRetirementRequestState,
    ) -> Result<bool, BrokerOpError> {
        let encoded = serde_json::to_string(state).map_err(|error| {
            crate::BrokerError::InvalidSessionRetirementState(format!(
                "could not encode versioned state: {error}"
            ))
        })?;
        self.store()
            .meta_compare_and_set_for_session_retirement(
                SESSION_RETIREMENT_STATE_KEY,
                expected,
                &encoded,
            )
            .map_err(Into::into)
    }

    fn next_session_retirement_generation(
        state: &SessionRetirementRequestState,
    ) -> Result<i64, BrokerOpError> {
        let requested = state.requested_generation.checked_add(1).ok_or_else(|| {
            crate::BrokerError::InvalidSessionRetirementState("request generation overflow".into())
        })?;
        let completed = state.completed_generation.checked_add(1).ok_or_else(|| {
            crate::BrokerError::InvalidSessionRetirementState(
                "completion generation overflow".into(),
            )
        })?;
        Ok(now_ms().max(requested).max(completed).max(1))
    }

    fn session_retirement_request_state(&mut self) -> Result<(i64, i64), BrokerOpError> {
        let (_, state) = self.load_session_retirement_state()?;
        Ok((state.requested_generation, state.completed_generation))
    }

    fn session_retirement_recovery_state(&mut self) -> Result<Option<bool>, BrokerOpError> {
        match self.session_retirement_request_state() {
            Ok((requested, completed)) => Ok(Some(requested > completed)),
            Err(error) if Self::is_session_retirement_state_unavailable(&error) => {
                self.note_session_retirement_state_unavailable(&error);
                Ok(None)
            }
            Err(error) => Err(error),
        }
    }

    fn session_retirement_recovery_requested(&mut self) -> Result<bool, BrokerOpError> {
        Ok(self.session_retirement_recovery_state()?.unwrap_or(false))
    }

    fn session_retirement_due_generation(
        &mut self,
        now: i64,
    ) -> Result<Option<i64>, BrokerOpError> {
        match self.load_session_retirement_state() {
            Ok((_, state))
                if state.requested_generation > state.completed_generation
                    && state.retry_after_ms <= now =>
            {
                Ok(Some(state.requested_generation))
            }
            Ok(_) => Ok(None),
            Err(error) if Self::is_session_retirement_state_unavailable(&error) => {
                self.note_session_retirement_state_unavailable(&error);
                Ok(None)
            }
            Err(error) => Err(error),
        }
    }

    /// The detached worker's own retirement request: queued (one CAS row
    /// update, as a foreground pass queues it) when the abandonment window is
    /// enabled, nothing is pending and the pause after the last completed
    /// lap is over. Best effort: an unreadable policy or a busy state row
    /// leaves the run's other lanes untouched. Counted as
    /// `artifact_worker_retirement_requested` when this run queued it.
    fn request_worker_session_retirement(&mut self) {
        let Ok(policy) = load_retention_policy(self.main_root()) else {
            return;
        };
        let pending_before = matches!(
            self.session_retirement_request_state(),
            Ok((requested, completed)) if requested > completed
        );
        match self.request_session_retirement_if_due(&policy, ArtifactSweepScope::Drain) {
            Ok(Some(_)) if !pending_before => {
                crate::phase_telemetry::add("artifact_worker_retirement_requested", Duration::ZERO);
            }
            Ok(_) => {}
            Err(error) => crate::warn_unrecorded(
                "queue the worker's session-retirement request",
                Err::<(), _>(error),
            ),
        }
    }

    /// A foreground `agents` view found stale sessions due for retirement and
    /// left them to the shared detached worker: queue its request (one CAS
    /// row update; nothing waits). Best effort, counted as
    /// `agents_view_retirement_requested` when this call queued it.
    pub(crate) fn request_session_retirement_for_due_sessions(&mut self) {
        let Ok(policy) = load_retention_policy(self.main_root()) else {
            return;
        };
        let pending_before = matches!(
            self.session_retirement_request_state(),
            Ok((requested, completed)) if requested > completed
        );
        match self.request_session_retirement_if_due(&policy, ArtifactSweepScope::Inline) {
            Ok(Some(_)) if !pending_before => {
                crate::phase_telemetry::add("agents_view_retirement_requested", Duration::ZERO);
            }
            Ok(_) => {}
            Err(error) => crate::warn_unrecorded(
                "queue a session-retirement request for due sessions",
                Err::<(), _>(error),
            ),
        }
    }

    fn request_session_retirement_if_due(
        &mut self,
        policy: &RetentionPolicy,
        scope: ArtifactSweepScope,
    ) -> Result<Option<i64>, BrokerOpError> {
        if !scope_runs_checkout_cleanup(scope) || policy.session_abandoned_after_hours == 0 {
            return Ok(None);
        }
        for _ in 0..SESSION_RETIREMENT_STATE_CAS_ATTEMPTS {
            let (raw, mut state) = match self.load_session_retirement_state() {
                Ok(value) => value,
                Err(error) if Self::is_session_retirement_state_unavailable(&error) => {
                    self.note_session_retirement_state_unavailable(&error);
                    return Ok(None);
                }
                Err(error) => return Err(error),
            };
            if state.requested_generation > state.completed_generation {
                return Ok(Some(state.requested_generation));
            }
            if state.retry_after_ms > now_ms() {
                return Ok(None);
            }
            let generation = Self::next_session_retirement_generation(&state)?;
            state.requested_generation = generation;
            state.retry_after_ms = 0;
            match self.store_session_retirement_state(raw.as_deref(), &state) {
                Ok(true) => return Ok(Some(generation)),
                Ok(false) => {}
                Err(error) if Self::is_session_retirement_state_unavailable(&error) => {
                    self.note_session_retirement_state_unavailable(&error);
                    return Ok(None);
                }
                Err(error) => return Err(error),
            }
        }
        crate::warn_unrecorded(
            "enqueue durable session-retirement request",
            Err::<(), _>("compare-and-set contention"),
        );
        Ok(None)
    }

    fn persist_session_retirement_request(
        &mut self,
        report: &crate::AutoCleanupReport,
    ) -> Result<(), BrokerOpError> {
        if report.retirement_deferred_reasons.is_empty() {
            return Ok(());
        }
        for _ in 0..SESSION_RETIREMENT_STATE_CAS_ATTEMPTS {
            let (raw, mut state) = match self.load_session_retirement_state() {
                Ok(value) => value,
                Err(error) if Self::is_session_retirement_state_unavailable(&error) => {
                    self.note_session_retirement_state_unavailable(&error);
                    return Ok(());
                }
                Err(error) => return Err(error),
            };
            if state.requested_generation > state.completed_generation
                || state.retry_after_ms > now_ms()
            {
                return Ok(());
            }
            state.requested_generation = Self::next_session_retirement_generation(&state)?;
            state.retry_after_ms = 0;
            match self.store_session_retirement_state(raw.as_deref(), &state) {
                Ok(true) => return Ok(()),
                Ok(false) => {}
                Err(error) if Self::is_session_retirement_state_unavailable(&error) => {
                    self.note_session_retirement_state_unavailable(&error);
                    return Ok(());
                }
                Err(error) => return Err(error),
            }
        }
        crate::warn_unrecorded(
            "persist deferred session-retirement request",
            Err::<(), _>("compare-and-set contention"),
        );
        Ok(())
    }

    /// Complete only the generation whose retirement pass still owns GcLock.
    /// The request, completion and retry deadline share one CAS state row, so
    /// completion can advance only while the captured request is still current.
    fn complete_session_retirement_request(
        &mut self,
        request_generation: i64,
    ) -> Result<(), BrokerOpError> {
        for _ in 0..SESSION_RETIREMENT_STATE_CAS_ATTEMPTS {
            let (raw, mut state) = self.load_session_retirement_state()?;
            if state.requested_generation != request_generation
                || state.requested_generation <= state.completed_generation
            {
                return Ok(());
            }
            state.completed_generation = request_generation;
            state.retry_after_ms = now_ms().saturating_add(SESSION_RETIREMENT_WORKER_RETRY_MS);
            if self.store_session_retirement_state(raw.as_deref(), &state)? {
                return Ok(());
            }
        }
        Err(crate::BrokerError::SessionRetirementDatabaseBusy.into())
    }

    fn defer_session_retirement_request(
        &mut self,
        request_generation: i64,
        reason: &str,
    ) -> Result<(), BrokerOpError> {
        self.defer_session_retirement_request_for(
            request_generation,
            reason,
            SESSION_RETIREMENT_WORKER_RETRY_MS,
        )
    }

    /// [`Self::defer_session_retirement_request`] with its own retry: a
    /// busy host deleter slot retries after a minute, not ten.
    fn defer_session_retirement_request_for(
        &mut self,
        request_generation: i64,
        reason: &str,
        retry_ms: i64,
    ) -> Result<(), BrokerOpError> {
        for _ in 0..SESSION_RETIREMENT_STATE_CAS_ATTEMPTS {
            let (raw, mut state) = self.load_session_retirement_state()?;
            if state.requested_generation != request_generation
                || state.requested_generation <= state.completed_generation
            {
                return Ok(());
            }
            state.retry_after_ms = now_ms().saturating_add(retry_ms);
            if self.store_session_retirement_state(raw.as_deref(), &state)? {
                return self.write_artifact_sweep_worker_status(reason);
            }
        }
        Err(crate::BrokerError::SessionRetirementDatabaseBusy.into())
    }

    /// Record a separate continuation request only when a general automatic
    /// checkout-cleanup pass deferred work. This is called under the sweep's
    /// GC lock; cache backlog alone and FinishDrain never create cleanup
    /// authority.
    fn persist_auto_checkout_cleanup_request(
        &mut self,
        scope: ArtifactSweepScope,
        report: &crate::auto_cleanup::AutoCleanupReport,
    ) -> Result<(), BrokerOpError> {
        if !matches!(
            scope,
            ArtifactSweepScope::Inline | ArtifactSweepScope::Drain
        ) {
            return Ok(());
        }
        let retirement_deferred = !report.retirement_deferred_reasons.is_empty();
        self.persist_session_retirement_request(report)?;
        let checkout_deferred = report.deferred > report.retirement_deferred_reasons.len();
        if (!report.enabled && !retirement_deferred) || !checkout_deferred {
            return Ok(());
        }
        let requested = self
            .artifact_sweep_meta_get(AUTO_CHECKOUT_CLEANUP_REQUESTED_KEY)?
            .and_then(|value| value.parse::<i64>().ok())
            .unwrap_or(0);
        let completed = self
            .artifact_sweep_meta_get(AUTO_CHECKOUT_CLEANUP_COMPLETED_KEY)?
            .and_then(|value| value.parse::<i64>().ok())
            .unwrap_or(0);
        // Keep an existing incomplete generation idempotent. The worker
        // completes it while holding the same lock as this ordinary pass, so
        // a later deferral necessarily creates a fresh generation.
        if requested > completed {
            return Ok(());
        }
        let generation = now_ms()
            .max(requested.saturating_add(1))
            .max(completed.saturating_add(1))
            .max(1);
        self.artifact_sweep_meta_set(AUTO_CHECKOUT_CLEANUP_REQUESTED_KEY, &generation.to_string())?;
        self.artifact_sweep_meta_set(AUTO_CHECKOUT_CLEANUP_RETRY_AFTER_KEY, "")?;
        Ok(())
    }

    /// Whether a durable whole-checkout cleanup request remains incomplete.
    fn auto_checkout_cleanup_recovery_requested(&mut self) -> Result<bool, BrokerOpError> {
        let requested = self
            .artifact_sweep_meta_get(AUTO_CHECKOUT_CLEANUP_REQUESTED_KEY)?
            .and_then(|value| value.parse::<i64>().ok())
            .unwrap_or(0);
        let completed = self
            .artifact_sweep_meta_get(AUTO_CHECKOUT_CLEANUP_COMPLETED_KEY)?
            .and_then(|value| value.parse::<i64>().ok())
            .unwrap_or(0);
        let automatic_removal_enabled =
            crate::AutoCleanupPolicy::load(self.main_root()).is_ok_and(|policy| policy.auto_remove);
        Ok(requested > completed
            || (automatic_removal_enabled
                && self.store().next_pending_checkout_cleanup_at()?.is_some()))
    }

    fn auto_checkout_cleanup_retry_pending(&mut self, now: i64) -> Result<bool, BrokerOpError> {
        let metadata_retry = self
            .artifact_sweep_meta_get(AUTO_CHECKOUT_CLEANUP_RETRY_AFTER_KEY)?
            .and_then(|value| value.parse::<i64>().ok())
            .is_some_and(|retry_after| retry_after > now);
        let outbox_retry = self
            .store()
            .next_pending_checkout_cleanup_at()?
            .is_some_and(|retry_after| retry_after > now);
        Ok(metadata_retry || outbox_retry)
    }

    /// Detect the opt-in edge and queue a durable one-time stock backfill.
    /// This is metadata-only on broker open; path enumeration stays in the
    /// detached worker.
    fn reconcile_compact_checkout_backfill(&mut self) -> Result<bool, BrokerOpError> {
        let policy = load_retention_policy(self.main_root())?;
        let enabled_marker = self.artifact_sweep_meta_get(AUTO_COMPACT_POLICY_ENABLED_KEY)?;
        if !policy.compact_closed_worktrees {
            if enabled_marker.as_deref() != Some("0") {
                self.artifact_sweep_meta_set(AUTO_COMPACT_POLICY_ENABLED_KEY, "0")?;
            }
            return Ok(false);
        }

        let requested = self
            .artifact_sweep_meta_get(AUTO_COMPACT_BACKFILL_REQUESTED_KEY)?
            .and_then(|value| value.parse::<i64>().ok())
            .unwrap_or(0);
        let completed = self
            .artifact_sweep_meta_get(AUTO_COMPACT_BACKFILL_COMPLETED_KEY)?
            .and_then(|value| value.parse::<i64>().ok())
            .unwrap_or(0);
        if enabled_marker.as_deref() != Some("1") && requested <= completed {
            let generation = now_ms()
                .max(requested.saturating_add(1))
                .max(completed.saturating_add(1))
                .max(1);
            // Reset the cursor first. If the process stops before the request
            // write, the next opt-in observation repeats these harmless
            // resets; a durable generation can never inherit a completed
            // cursor from the prior opt-in.
            self.artifact_sweep_meta_set(AUTO_COMPACT_BACKFILL_CURSOR_KEY, "0")?;
            self.artifact_sweep_meta_set(AUTO_COMPACT_BACKFILL_HIGH_WATER_KEY, "")?;
            self.artifact_sweep_meta_set(AUTO_COMPACT_BACKFILL_RETRY_AFTER_KEY, "")?;
            self.artifact_sweep_meta_set(
                AUTO_COMPACT_BACKFILL_REQUESTED_KEY,
                &generation.to_string(),
            )?;
        }
        if enabled_marker.as_deref() != Some("1") {
            self.artifact_sweep_meta_set(AUTO_COMPACT_POLICY_ENABLED_KEY, "1")?;
        }
        let requested = self
            .artifact_sweep_meta_get(AUTO_COMPACT_BACKFILL_REQUESTED_KEY)?
            .and_then(|value| value.parse::<i64>().ok())
            .unwrap_or(0);
        let completed = self
            .artifact_sweep_meta_get(AUTO_COMPACT_BACKFILL_COMPLETED_KEY)?
            .and_then(|value| value.parse::<i64>().ok())
            .unwrap_or(0);
        Ok(requested > completed)
    }

    fn compact_checkout_backfill_pending(&mut self) -> Result<bool, BrokerOpError> {
        let requested = self
            .artifact_sweep_meta_get(AUTO_COMPACT_BACKFILL_REQUESTED_KEY)?
            .and_then(|value| value.parse::<i64>().ok())
            .unwrap_or(0);
        let completed = self
            .artifact_sweep_meta_get(AUTO_COMPACT_BACKFILL_COMPLETED_KEY)?
            .and_then(|value| value.parse::<i64>().ok())
            .unwrap_or(0);
        Ok(requested > completed)
    }

    fn compact_checkout_work_pending(&mut self) -> Result<bool, BrokerOpError> {
        let policy = load_retention_policy(self.main_root())?;
        if !policy.compact_closed_worktrees {
            return Ok(false);
        }
        Ok(self.compact_checkout_backfill_pending()?
            || self
                .store()
                .next_pending_checkout_compaction_at()?
                .is_some())
    }

    fn compact_checkout_work_due(&mut self, now: i64) -> Result<bool, BrokerOpError> {
        let policy = load_retention_policy(self.main_root())?;
        if !policy.compact_closed_worktrees {
            return Ok(false);
        }
        let retry_after = self
            .artifact_sweep_meta_get(AUTO_COMPACT_BACKFILL_RETRY_AFTER_KEY)?
            .and_then(|value| value.parse::<i64>().ok());
        let next_outbox_due = self.store().next_pending_checkout_compaction_at()?;
        Ok(compact_checkout_pending_is_due(
            self.compact_checkout_backfill_pending()?,
            retry_after,
            next_outbox_due,
            now,
        ))
    }

    /// Apply bounded backoff to both the stock seed and currently due rows.
    /// The request rows remain durable and are still subject to fresh proof.
    fn defer_auto_compact_checkout_worker(
        &mut self,
        reason: &str,
        retry_ms: i64,
    ) -> Result<(), BrokerOpError> {
        let now = now_ms();
        let retry_after = now.saturating_add(retry_ms);
        if self.compact_checkout_backfill_pending()? {
            self.artifact_sweep_meta_set(
                AUTO_COMPACT_BACKFILL_RETRY_AFTER_KEY,
                &retry_after.to_string(),
            )?;
        }
        // Store limits each batch to 128 rows. Repeating a bounded number of
        // times also cools down the current stock burst without walking
        // session history on an ordinary broker open.
        for _ in 0..8 {
            let due = self.store().due_checkout_cleanup_compactions(now, 128)?;
            if due.is_empty() {
                break;
            }
            self.store()
                .defer_checkout_cleanup_compactions(&due, retry_after, now)?;
        }
        self.write_artifact_sweep_worker_status(reason)
    }

    /// Reconcile the crash window after a verified checkout removal and the
    /// terminal session-row update. This never removes paths: only an exact
    /// terminal row whose recorded path is now absent can have its outbox
    /// obligations acknowledged.
    fn reconcile_terminal_checkout_cleanup_requests(
        &mut self,
        now: i64,
    ) -> Result<usize, BrokerOpError> {
        let terminal_ids = self.store().pending_terminal_checkout_cleanup_ids(
            now,
            0,
            AUTO_COMPACT_BACKFILL_PAGE_SIZE,
        )?;
        let mut completed = 0usize;
        for session_id in terminal_ids {
            let session = match self.store().session(session_id) {
                Ok(session)
                    if session.status == crate::SessionStatus::Cleaned
                        && session.cleanup_state == crate::SessionCleanupState::Cleaned =>
                {
                    session
                }
                _ => {
                    self.store()
                        .defer_terminal_checkout_cleanup_reconciliation(&[session_id], now)?;
                    continue;
                }
            };
            let path = Path::new(&session.worktree_path);
            match std::fs::symlink_metadata(path) {
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                    completed = completed.saturating_add(
                        self.store()
                            .complete_checkout_cleanup_requests_after_removal(&[session_id], now)?,
                    );
                }
                Ok(_) | Err(_) => {
                    self.store()
                        .defer_terminal_checkout_cleanup_reconciliation(&[session_id], now)?;
                }
            }
        }
        Ok(completed)
    }

    /// Seed witnessed legacy Spawned rows from the complete bounded path
    /// index. The Store rechecks origin, terminal state, cleanup state and
    /// ownership witness transactionally before it creates any request.
    fn seed_compact_checkout_backfill_pagewise(
        &mut self,
        request_generation: i64,
        high_water_session_id: i64,
        deadline: Instant,
        grace_hours: u32,
    ) -> Result<(bool, usize), BrokerOpError> {
        let requested = self
            .artifact_sweep_meta_get(AUTO_COMPACT_BACKFILL_REQUESTED_KEY)?
            .and_then(|value| value.parse::<i64>().ok())
            .unwrap_or(0);
        let completed = self
            .artifact_sweep_meta_get(AUTO_COMPACT_BACKFILL_COMPLETED_KEY)?
            .and_then(|value| value.parse::<i64>().ok())
            .unwrap_or(0);
        if requested != request_generation || completed >= request_generation {
            return Ok((false, 0));
        }

        let stored_high_water = self
            .artifact_sweep_meta_get(AUTO_COMPACT_BACKFILL_HIGH_WATER_KEY)?
            .and_then(|value| value.parse::<i64>().ok());
        let high_water = stored_high_water.unwrap_or(high_water_session_id);
        if stored_high_water.is_none() {
            self.artifact_sweep_meta_set(
                AUTO_COMPACT_BACKFILL_HIGH_WATER_KEY,
                &high_water.to_string(),
            )?;
        }
        let mut after = self
            .artifact_sweep_meta_get(AUTO_COMPACT_BACKFILL_CURSOR_KEY)?
            .and_then(|value| value.parse::<i64>().ok())
            .unwrap_or(0);
        let mut scheduled = 0usize;
        while after < high_water && Instant::now() < deadline {
            let rows = self.store().cleanup_cohort_indexed_rows_page(
                crate::store::cleanup_cohort::CLEANUP_COHORT_NAMESPACE,
                after,
                AUTO_COMPACT_BACKFILL_PAGE_SIZE,
            )?;
            let rows = rows
                .into_iter()
                .take_while(|row| row.session_id <= high_water)
                .collect::<Vec<_>>();
            let Some(last) = rows.last().map(|row| row.session_id) else {
                after = high_water;
                self.artifact_sweep_meta_set(AUTO_COMPACT_BACKFILL_CURSOR_KEY, &after.to_string())?;
                break;
            };
            let closed_ids = rows
                .iter()
                .filter(|row| row.cleanup_state == "closed")
                .map(|row| row.session_id)
                .collect::<Vec<_>>();
            if !closed_ids.is_empty() {
                scheduled = scheduled.saturating_add(
                    self.store().request_closed_spawned_checkout_compactions(
                        &closed_ids,
                        grace_hours,
                        now_ms(),
                    )?,
                );
            }
            after = last;
            self.artifact_sweep_meta_set(AUTO_COMPACT_BACKFILL_CURSOR_KEY, &after.to_string())?;
        }

        if after >= high_water {
            let current_requested = self
                .artifact_sweep_meta_get(AUTO_COMPACT_BACKFILL_REQUESTED_KEY)?
                .and_then(|value| value.parse::<i64>().ok())
                .unwrap_or(0);
            let current_completed = self
                .artifact_sweep_meta_get(AUTO_COMPACT_BACKFILL_COMPLETED_KEY)?
                .and_then(|value| value.parse::<i64>().ok())
                .unwrap_or(0);
            if current_requested == request_generation
                && current_completed < request_generation
                && load_retention_policy(self.main_root())?.compact_closed_worktrees
            {
                self.artifact_sweep_meta_set(
                    AUTO_COMPACT_BACKFILL_COMPLETED_KEY,
                    &request_generation.to_string(),
                )?;
                self.artifact_sweep_meta_set(AUTO_COMPACT_BACKFILL_RETRY_AFTER_KEY, "")?;
                return Ok((true, scheduled));
            }
        }
        Ok((false, scheduled))
    }

    /// The cleanup cohort index the compaction lane works from.
    ///
    /// A complete index is reused as it is. Database changes reach it through
    /// the session triggers' dirty rows, which are re-walked alone; rows whose
    /// path did not resolve are marked dirty and re-walked alone. A full
    /// filesystem re-verification lap is rewound at most once per
    /// [`CLEANUP_COHORT_FULL_LAP_INTERVAL`], so a symlink or mount change
    /// that leaves SQLite untouched is still seen eventually. This is safe
    /// because the index never authorizes a removal on its own: every
    /// checkout this lane removes goes through
    /// `cleanup_after_recovery_archive_for_retirement`, which takes the
    /// lifecycle claim and, before removing, re-resolves every indexed raw
    /// path from the filesystem (`cleanup_cohort_filesystem_aliases_match`)
    /// and refuses on any difference, unresolved row or pending dirty row.
    /// A stale index can therefore only defer a removal.
    ///
    /// Each page is paced by the worker's unattended pacer; the walk stops at
    /// `deadline` or for critical memory pressure and resumes next pass.
    fn compaction_cleanup_cohort_index(
        &mut self,
        deadline: Instant,
    ) -> Result<Option<crate::store::cleanup_cohort::CleanupCohortScanState>, BrokerOpError> {
        let _span = crate::phase_telemetry::span("auto_compact_cohort_index");
        let namespace = crate::store::cleanup_cohort::CLEANUP_COHORT_NAMESPACE;
        let current = self.store().cleanup_cohort_scan_state(namespace)?;
        #[cfg(test)]
        if let Some(hook) = AFTER_COHORT_INDEX_READ_FOR_TEST.with(|hook| hook.borrow_mut().take()) {
            hook(self);
        }
        let walk_time = Instant::now() < deadline;
        let now = now_ms();
        // Only an elapsed re-verification interval may start a new lap; every
        // other reason catches the stored lap up and keeps it, even if a
        // foreground walker completed it since `current` was read.
        let (reason, may_rewind) = match current {
            Some(state)
                if walk_time
                    && state.complete
                    && state.unresolved_rows > 0
                    && self.retry_unresolved_cleanup_cohort_rows(now)? > 0 =>
            {
                ("auto_compact_cohort_index_walk_unresolved_rows", false)
            }
            Some(state) if state.complete => {
                let verified_at =
                    self.cleanup_cohort_lap_verified_at(state.alias_refresh_generation, now)?;
                let due = interval_elapsed(verified_at, now, cleanup_cohort_full_lap_interval_ms());
                if !due || !walk_time {
                    if !walk_time && (due || state.unresolved_rows > 0) {
                        crate::phase_telemetry::add(
                            "auto_compact_cohort_index_catch_up_skipped_no_time",
                            Duration::ZERO,
                        );
                    }
                    crate::phase_telemetry::add("auto_compact_cohort_index_reused", Duration::ZERO);
                    return Ok(Some(state));
                }
                ("auto_compact_cohort_index_walk_interval_elapsed", true)
            }
            Some(state) if state.pending_dirty_rows > 0 => {
                ("auto_compact_cohort_index_walk_dirty_rows", false)
            }
            _ => ("auto_compact_cohort_index_walk_incomplete", false),
        };
        if !walk_time {
            crate::phase_telemetry::add(
                "auto_compact_cohort_index_catch_up_skipped_no_time",
                Duration::ZERO,
            );
            return Ok(current);
        }
        crate::phase_telemetry::add(reason, Duration::ZERO);
        let mut latest = current;
        let mut last_progress_sequence = None;
        let mut first = true;
        loop {
            if Instant::now() >= deadline {
                break;
            }
            // A rewind starts at most one lap; later calls resume it.
            let progress =
                self.refresh_cleanup_cohort_aliases_paced(Some(deadline), may_rewind && first)?;
            first = false;
            latest = progress.state;
            let Some(state) = progress.state else {
                break;
            };
            if state.complete
                || progress.pressure_stopped
                || last_progress_sequence == Some(state.progress_sequence)
            {
                break;
            }
            last_progress_sequence = Some(state.progress_sequence);
        }
        if let Some(state) = latest.filter(|state| state.complete) {
            self.cleanup_cohort_lap_verified_at(state.alias_refresh_generation, now_ms())?;
        }
        Ok(latest)
    }

    /// Queue unresolved index rows for re-resolution, each at most once per
    /// [`CLEANUP_COHORT_UNRESOLVED_RETRY_INTERVAL`] and at most
    /// [`CLEANUP_COHORT_UNRESOLVED_RETRY_ROWS`] per pass, so a path that
    /// stays unresolvable does not bump the cleanup revision (which makes
    /// concurrent alias checks refuse) on every pass. A row whose session is
    /// gone is queued for removal, as the session delete trigger would have
    /// done; no discovery lap would ever remove it. Rows are read in a window
    /// of [`CLEANUP_COHORT_UNRESOLVED_SCAN_ROWS`] that rotates from a stored
    /// cursor, so every unresolved row is eventually considered however many
    /// there are; only retries still inside their interval are remembered.
    /// Returns the rows queued; `0` means there is nothing to walk.
    fn retry_unresolved_cleanup_cohort_rows(&mut self, now: i64) -> Result<usize, BrokerOpError> {
        let namespace = crate::store::cleanup_cohort::CLEANUP_COHORT_NAMESPACE;
        let cursor = self
            .artifact_sweep_meta_get(CLEANUP_COHORT_UNRESOLVED_CURSOR_KEY)?
            .and_then(|value| value.parse::<i64>().ok())
            .unwrap_or(0);
        let mut window = self.store().cleanup_cohort_unresolved_rows(
            namespace,
            cursor,
            CLEANUP_COHORT_UNRESOLVED_SCAN_ROWS,
        )?;
        if window.len() < CLEANUP_COHORT_UNRESOLVED_SCAN_ROWS && cursor > 0 {
            // Wrap around to the rows before the cursor.
            let wrapped = self.store().cleanup_cohort_unresolved_rows(
                namespace,
                0,
                CLEANUP_COHORT_UNRESOLVED_SCAN_ROWS - window.len(),
            )?;
            window.extend(wrapped.into_iter().filter(|(id, _)| *id <= cursor));
        }
        let interval =
            i64::try_from(CLEANUP_COHORT_UNRESOLVED_RETRY_INTERVAL.as_millis()).unwrap_or(i64::MAX);
        let recorded = self
            .artifact_sweep_meta_get(CLEANUP_COHORT_UNRESOLVED_RETRIED_KEY)?
            .and_then(|value| serde_json::from_str::<BTreeMap<i64, i64>>(&value).ok())
            .unwrap_or_default();
        // A retry time only matters while its interval runs; one in the
        // future (the clock stepped back) has expired.
        let mut retried: BTreeMap<i64, i64> = recorded
            .iter()
            .filter(|(_, at)| !interval_elapsed(**at, now, interval))
            .map(|(id, at)| (*id, *at))
            .collect();
        let mut live = Vec::new();
        let mut orphaned = Vec::new();
        let mut next_cursor = window.last().map_or(0, |(id, _)| *id);
        for (session_id, session_exists) in &window {
            if !session_exists {
                orphaned.push(*session_id);
            } else if retried.contains_key(session_id) {
                crate::phase_telemetry::add(
                    "auto_compact_cohort_index_unresolved_retry_skipped",
                    Duration::ZERO,
                );
            } else if live.len() < CLEANUP_COHORT_UNRESOLVED_RETRY_ROWS {
                live.push(*session_id);
                if live.len() == CLEANUP_COHORT_UNRESOLVED_RETRY_ROWS {
                    // Start the next window right after the last row queued.
                    next_cursor = *session_id;
                }
            }
        }
        let marked = self
            .store()
            .mark_cleanup_cohort_rows_dirty(namespace, &live)?;
        for session_id in &live {
            retried.insert(*session_id, now);
            crate::phase_telemetry::add(
                "auto_compact_cohort_index_unresolved_retried",
                Duration::ZERO,
            );
        }
        let removed = self
            .store()
            .mark_orphaned_cleanup_cohort_rows_dirty(namespace, &orphaned)?;
        for _ in 0..removed {
            crate::phase_telemetry::add("auto_compact_cohort_index_orphaned_rows", Duration::ZERO);
        }
        if retried != recorded {
            let value = serde_json::to_string(&retried).map_err(|error| {
                BrokerOpError::InvalidStorageContext {
                    reason: format!("cannot encode cohort index retry times: {error}").into(),
                }
            })?;
            self.artifact_sweep_meta_set(CLEANUP_COHORT_UNRESOLVED_RETRIED_KEY, &value)?;
        }
        if next_cursor != cursor {
            self.artifact_sweep_meta_set(
                CLEANUP_COHORT_UNRESOLVED_CURSOR_KEY,
                &next_cursor.to_string(),
            )?;
        }
        Ok(marked.saturating_add(removed))
    }

    /// When the compaction lane first saw the complete lap
    /// `alias_refresh_generation`, recording `now` when it is a lap it has
    /// not seen. A lap another lane completed counts from when this lane
    /// first saw it.
    fn cleanup_cohort_lap_verified_at(
        &mut self,
        alias_refresh_generation: i64,
        now: i64,
    ) -> Result<i64, BrokerOpError> {
        let recorded = self
            .artifact_sweep_meta_get(CLEANUP_COHORT_LAP_VERIFIED_KEY)?
            .and_then(|value| {
                let (generation, at) = value.split_once(':')?;
                Some((generation.parse::<i64>().ok()?, at.parse::<i64>().ok()?))
            });
        if let Some((generation, at)) = recorded
            && generation == alias_refresh_generation
        {
            return Ok(at);
        }
        self.artifact_sweep_meta_set(
            CLEANUP_COHORT_LAP_VERIFIED_KEY,
            &format!("{alias_refresh_generation}:{now}"),
        )?;
        Ok(now)
    }

    /// Catch the cohort index up for a compaction pass that must end by
    /// `deadline`, leaving that pass its archive reserve and the time to
    /// take the host deleter pin. Called with neither the pin nor the GC
    /// lock held, so its paced waits hold back no other deleter and no
    /// foreground GC: the walk deletes nothing (the pin serializes deletions
    /// across repositories), and every index write is its own SQLite
    /// transaction that checks the cleanup revision, generation, alias lap
    /// and cursor (or a dirty row's revision) it read, so a concurrent writer
    /// makes it start over rather than corrupt the index. The pass then
    /// re-reads the index state under the GC lock and defers unless it is
    /// still complete.
    ///
    /// It has its own `budget` (at most [`COMPACT_INDEX_CATCH_UP_BUDGET`]),
    /// taken before the pass's own budget rather than out of it.
    fn compact_checkout_index_catch_up(&mut self, budget: Duration) -> Result<(), BrokerOpError> {
        if !load_retention_policy(self.main_root())?.compact_closed_worktrees {
            return Ok(());
        }
        let budget = budget.min(COMPACT_INDEX_CATCH_UP_BUDGET);
        self.compaction_cleanup_cohort_index(Instant::now() + budget)?;
        Ok(())
    }

    /// One compact-maintenance pass without a host deleter pin: catch the
    /// index up within what is left before `deadline`, then run
    /// [`Self::auto_compact_checkout_recovery_pass_indexed`].
    #[cfg(test)]
    fn auto_compact_checkout_recovery_pass(
        &mut self,
        deadline: Instant,
    ) -> Result<(), BrokerOpError> {
        self.compact_checkout_index_catch_up(deadline.saturating_duration_since(Instant::now()))?;
        self.auto_compact_checkout_recovery_pass_indexed(deadline)
    }

    /// Run one detached compact-maintenance pass over the index
    /// [`Self::compact_checkout_index_catch_up`] left. It never walks the
    /// index: an index that is not complete under the GC lock defers the
    /// pass. The indexed inventory and candidate cursor are consumed within
    /// the same reserved pass. Each attempt rebuilds its cohort and keeps the
    /// full archive reserve; the batch and worker lifetime remain bounded
    /// independently.
    fn auto_compact_checkout_recovery_pass_indexed(
        &mut self,
        deadline: Instant,
    ) -> Result<(), BrokerOpError> {
        let retention = load_retention_policy(self.main_root())?;
        if !retention.compact_closed_worktrees {
            return Ok(());
        }
        if deadline.saturating_duration_since(Instant::now())
            < crate::auto_cleanup::AUTO_COMPACTION_MIN_BUDGET
        {
            return self.defer_auto_compact_checkout_worker(
                "compact_checkout_reserve_unavailable",
                AUTO_COMPACT_BACKFILL_RETRY_MS,
            );
        }

        let request_generation = self
            .artifact_sweep_meta_get(AUTO_COMPACT_BACKFILL_REQUESTED_KEY)?
            .and_then(|value| value.parse::<i64>().ok())
            .unwrap_or(0);
        let completed_generation = self
            .artifact_sweep_meta_get(AUTO_COMPACT_BACKFILL_COMPLETED_KEY)?
            .and_then(|value| value.parse::<i64>().ok())
            .unwrap_or(0);
        let backfill_pending = request_generation > completed_generation;
        let root = self.main_root().to_path_buf();
        let Ok(gc_lock) = GcLock::acquire(&root) else {
            return self.defer_auto_compact_checkout_worker(
                "compact_checkout_gc_lock_busy",
                AUTO_COMPACT_BACKFILL_RETRY_MS,
            );
        };

        // Leave the helper's minimum archive/removal reserve untouched while
        // bounded stock pages run.
        let refresh_deadline = deadline
            .checked_sub(crate::auto_cleanup::AUTO_COMPACTION_MIN_BUDGET)
            .unwrap_or(deadline);
        let refreshed_index = self
            .store()
            .cleanup_cohort_scan_state(crate::store::cleanup_cohort::CLEANUP_COHORT_NAMESPACE)?;
        let Some(index_state) = refreshed_index.filter(|state| {
            state.complete && state.unresolved_rows == 0 && state.pending_dirty_rows == 0
        }) else {
            drop(gc_lock);
            return self.defer_auto_compact_checkout_worker(
                "compact_checkout_alias_index_incomplete",
                AUTO_COMPACT_BACKFILL_RETRY_MS,
            );
        };

        let mut scheduled = 0usize;
        let backfill_complete = if backfill_pending {
            let (complete, count) = self.seed_compact_checkout_backfill_pagewise(
                request_generation,
                index_state.high_water_session_id,
                refresh_deadline,
                retention.closed_worktree_grace_hours,
            )?;
            scheduled = scheduled.saturating_add(count);
            complete
        } else {
            true
        };
        drop(gc_lock);

        if !backfill_complete {
            self.artifact_sweep_meta_set(
                AUTO_COMPACT_BACKFILL_RETRY_AFTER_KEY,
                &now_ms()
                    .saturating_add(AUTO_COMPACT_BACKFILL_RETRY_MS)
                    .to_string(),
            )?;
        }
        if deadline.saturating_duration_since(Instant::now())
            < crate::auto_cleanup::AUTO_COMPACTION_MIN_BUDGET
        {
            return self.defer_auto_compact_checkout_worker(
                "compact_checkout_worker_budget_exhausted",
                AUTO_COMPACT_BACKFILL_RETRY_MS,
            );
        }

        let due = self
            .store()
            .due_checkout_cleanup_compactions(now_ms(), AUTO_COMPACT_CHECKOUT_BATCH_SIZE)?;
        if due.is_empty() {
            let status = if backfill_complete {
                format!("compact_checkout_seeded={scheduled} no_due_candidates")
            } else {
                format!("compact_checkout_seed_progress={scheduled}")
            };
            self.write_artifact_sweep_worker_status(&status)?;
            return Ok(());
        }

        let complete = run_compact_checkout_candidates(
            &due,
            || deadline.saturating_duration_since(Instant::now()),
            |session_id| match self.auto_compact_checkout_candidate(*session_id, deadline) {
                Ok(()) => Ok(()),
                Err(error @ BrokerOpError::Store(_)) => Err(error),
                Err(error) => {
                    self.store().defer_checkout_cleanup_compactions(
                        &[*session_id],
                        now_ms().saturating_add(AUTO_COMPACT_CHECKOUT_RETRY_MS),
                        now_ms(),
                    )?;
                    self.write_artifact_sweep_worker_status(&format!(
                        "compact_checkout_candidate_failed session={session_id}: {error}"
                    ))
                }
            },
        )?;
        if !complete {
            self.defer_auto_compact_checkout_worker(
                "compact_checkout_batch_budget_exhausted",
                AUTO_COMPACT_BACKFILL_RETRY_MS,
            )?;
        }
        Ok(())
    }

    /// Rebuild and verify ownership for each candidate; never reuse a prior
    /// checkout's cohort, liveness result, archive proof or lifecycle claim.
    fn auto_compact_checkout_candidate(
        &mut self,
        session_id: i64,
        deadline: Instant,
    ) -> Result<(), BrokerOpError> {
        let session = self.store().session(session_id)?;
        if session.origin != crate::SessionOrigin::Spawned
            || !session.status.is_closed()
            || session.cleanup_state != crate::SessionCleanupState::Closed
        {
            self.store().defer_checkout_cleanup_compactions(
                &[session_id],
                now_ms().saturating_add(AUTO_COMPACT_CHECKOUT_RETRY_MS),
                now_ms(),
            )?;
            return self.write_artifact_sweep_worker_status("compact_checkout_candidate_changed");
        }
        let worktree = PathBuf::from(&session.worktree_path);
        let cohort = match self.closed_artifact_checkout_cohort_for_session_detailed(
            session_id,
            &worktree,
            Some(deadline),
        )? {
            crate::auto_cleanup::ClosedArtifactCheckoutCohortResolution::Available(cohort) => {
                cohort
            }
            crate::auto_cleanup::ClosedArtifactCheckoutCohortResolution::Unavailable(reason) => {
                self.store().defer_checkout_cleanup_compactions(
                    &[session_id],
                    now_ms().saturating_add(AUTO_COMPACT_CHECKOUT_RETRY_MS),
                    now_ms(),
                )?;
                return self.write_artifact_sweep_worker_status(&format!(
                    "compact_checkout_cohort_unavailable session={session_id} reason={}",
                    reason.code()
                ));
            }
        };
        if cohort.owner_session_id() != session_id || cohort.owner_witness().is_none() {
            self.store().defer_checkout_cleanup_compactions(
                &[session_id],
                now_ms().saturating_add(AUTO_COMPACT_CHECKOUT_RETRY_MS),
                now_ms(),
            )?;
            return self.write_artifact_sweep_worker_status("compact_checkout_owner_unverified");
        }
        let cleanup_policy = match crate::AutoCleanupPolicy::load(self.main_root()) {
            Ok(policy) => policy,
            Err(reason) => {
                self.store().defer_checkout_cleanup_compactions(
                    &[session_id],
                    now_ms().saturating_add(AUTO_COMPACT_CHECKOUT_RETRY_MS),
                    now_ms(),
                )?;
                return self.write_artifact_sweep_worker_status(&format!(
                    "compact_checkout_cleanup_policy_unavailable: {reason}"
                ));
            }
        };
        if !cleanup_policy.auto_remove || cleanup_policy.is_pinned(&worktree) {
            self.store().defer_checkout_cleanup_compactions(
                &[session_id],
                now_ms().saturating_add(AUTO_COMPACT_CHECKOUT_RETRY_MS),
                now_ms(),
            )?;
            return self.write_artifact_sweep_worker_status(if cleanup_policy.auto_remove {
                "compact_checkout_pinned_by_cleanup_policy"
            } else {
                "compact_checkout_auto_remove_disabled"
            });
        }

        match self.compact_closed_checkout(&cohort, deadline)? {
            Some(outcome) if outcome.worktree_removed => {
                self.store()
                    .complete_checkout_cleanup_requests_after_removal(
                        &cohort.session_ids(),
                        now_ms(),
                    )?;
                // A removal the shared ownership re-proof authorized says so.
                match cohort.ownership_reproof() {
                    Some(reproof) => self.write_artifact_sweep_worker_status(&format!(
                        "compact_checkout_removed ownership_reproof={reproof}; next due rows remain wakeable"
                    ))?,
                    None => self.write_artifact_sweep_worker_status(
                        "compact_checkout_removed; next due rows remain wakeable",
                    )?,
                }
            }
            Some(_) | None => {
                self.store().defer_checkout_cleanup_compactions(
                    &cohort.session_ids(),
                    now_ms().saturating_add(AUTO_COMPACT_CHECKOUT_RETRY_MS),
                    now_ms(),
                )?;
                self.write_artifact_sweep_worker_status(
                    "compact_checkout_deferred; request retained",
                )?;
            }
        }
        Ok(())
    }

    /// Launch recovery after the request is durable and any conflicting
    /// preparation lease has been released.
    pub(crate) fn start_artifact_sweep_recovery_worker(&mut self) -> Result<(), BrokerOpError> {
        self.maybe_start_artifact_sweep_worker(true)?;
        Ok(())
    }

    /// Build the continuation command without changing which database it opens.
    /// The private worker rejects test database overrides, so omit the pin only
    /// after the child's real no-override resolver proves the same database.
    pub(crate) fn artifact_sweep_worker_command(
        &mut self,
        router: &Path,
        canonical_root: &Path,
        gate_scope: Option<&std::ffi::OsStr>,
    ) -> Result<Command, BrokerOpError> {
        self.detached_worker_command(
            router,
            canonical_root,
            gate_scope,
            &["broker", "gc", "__continue-artifacts"],
        )
    }

    /// A detached worker process (`args`, then the repository root) bound
    /// to the same broker database as this one.
    fn detached_worker_command(
        &mut self,
        router: &Path,
        canonical_root: &Path,
        gate_scope: Option<&std::ffi::OsStr>,
        args: &[&str],
    ) -> Result<Command, BrokerOpError> {
        let child_database = crate::gate_database::resolve(canonical_root, None, gate_scope)
            .map_err(|reason| BrokerOpError::InvalidStorageContext {
                reason: reason.into(),
            })?;
        if self.store().db_path() != child_database {
            return Err(BrokerOpError::InvalidStorageContext {
                reason: "automatic recovery cannot omit a non-default broker database binding"
                    .into(),
            });
        }
        let mut command = Command::new(router);
        command
            .args(args)
            .arg(canonical_root)
            .current_dir(canonical_root)
            .env(ARTIFACT_SWEEP_WORKER_ENV, "1")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        self.configure_storage_context_for_child(&mut command)?;
        command.env_remove(crate::BROKER_DB_ENV);
        // Pass the same scope snapshot used by the equality proof.
        match gate_scope {
            Some(scope) => command.env(crate::gate_database::SCOPE_ENV, scope),
            None => command.env_remove(crate::gate_database::SCOPE_ENV),
        };
        Ok(command)
    }

    /// Launch the installed router as a detached, request-scoped continuation.
    /// The OS advisory lock is the singleton; its file stays content-free.
    fn maybe_start_artifact_sweep_worker(
        &mut self,
        pressure_request: bool,
    ) -> Result<(), BrokerOpError> {
        #[cfg(test)]
        tests::ARTIFACT_WORKER_ADMISSION_ATTEMPTS
            .with(|attempts| attempts.borrow_mut().push(pressure_request));
        {
            let _span = crate::phase_telemetry::span("worker_admission_cleanup_outbox");
            self.reconcile_checkout_cleanup_outbox()?;
        }
        let root = self.main_root().to_path_buf();
        if crate::host_state::path_is_ephemeral(&root) || artifact_worker_process_is_suppressed() {
            return Ok(());
        }
        {
            let _span = crate::phase_telemetry::span("worker_admission_compact_backfill");
            self.reconcile_compact_checkout_backfill()?;
        }
        self.admit_artifact_sweep_worker(&root, pressure_request)
    }

    /// The admission checks and launch after the process-level suppression
    /// checks: separate so tests reach the due checks and the pacing.
    fn admit_artifact_sweep_worker(
        &mut self,
        root: &Path,
        pressure_request: bool,
    ) -> Result<(), BrokerOpError> {
        let root = root.to_path_buf();
        // A live worker makes the due checks moot: nothing below may start a
        // second one, and a request that is due stays durable for the open
        // after the worker exits. Most opens on a busy repository found the
        // worker running and spent 57 ms (median, 0.8.134) learning so.
        if self.worker_admission_coalesced_into_live_worker(&root)? {
            return Ok(());
        }
        let due_checks = crate::phase_telemetry::span("worker_admission_due_checks");
        let artifact_pending = self.artifact_sweep_backlog_pending()?
            && crate::AutoCleanupPolicy::artifact_sweep_allowed(&root);
        let checkout_cleanup_pending = self.auto_checkout_cleanup_recovery_requested()?;
        let session_retirement_pending = self.session_retirement_recovery_requested()?;
        let compact_pending = self.compact_checkout_work_pending()?;
        // Recorded count only: listing checkouts is too slow for an open.
        let removal_trigger = self.checkout_removal_trigger_due(now_ms())?;
        let capacity_removal_due = removal_trigger.is_some();
        // A worker that cannot start must not be retried for steady removal
        // on every broker open.
        let steady_removal_due = removal_trigger == Some(CheckoutRemovalTrigger::Steady);
        // A queued shared preparation cache measurement (one metadata read).
        let measurement_due = self.shared_cache_measurement_due(now_ms());
        // Closed checkouts to retire or trash to drain (one metadata read).
        let checkout_retirement_due = self.checkout_retirement_due(now_ms());
        // The main-checkout sync timer (one metadata read; claimed at most
        // once per interval, so a worker that cannot start is not retried on
        // every open). A sandboxed worker cannot move the checkout, so a
        // sandboxed command leaves the slot for another one.
        let main_checkout_sync_due = !crate::sandbox_context::current_process_sandboxed()
            && crate::main_checkout_sync::claim_timer_slot(self.store_ref(), &root, now_ms());
        if !(artifact_pending
            || checkout_cleanup_pending
            || session_retirement_pending
            || compact_pending
            || capacity_removal_due
            || measurement_due
            || checkout_retirement_due
            || main_checkout_sync_due)
        {
            return Ok(());
        }
        let now = now_ms();
        let mut artifact_due = artifact_pending;
        let checkout_cleanup_due =
            checkout_cleanup_pending && !self.auto_checkout_cleanup_retry_pending(now)?;
        let session_retirement_due =
            session_retirement_pending && self.session_retirement_due_generation(now)?.is_some();
        let compact_due = compact_pending && self.compact_checkout_work_due(now)?;
        if !pressure_request {
            let namespace = self.artifact_sweep_namespace()?.to_string();
            artifact_due &= !worker_retry_pending(self.store(), &namespace, now)?;
            artifact_due = artifact_due && !self.artifact_sweep_worker_resting(now)?;
        }
        // A pressure request alone never admits a worker: it only marks the
        // trigger list below.
        let due = AdmissionDue {
            pressure_request: false,
            artifact_due,
            checkout_cleanup_due,
            session_retirement_due,
            compact_due,
            removal_trigger,
            measurement_due,
            checkout_retirement_due,
            main_checkout_sync_due,
        };
        if due.triggers().is_empty() {
            return Ok(());
        }
        let triggers = AdmissionDue {
            pressure_request,
            ..due
        }
        .triggers();
        drop(due_checks);
        if self.unattended_pass_paced(&triggers) {
            return Ok(());
        }
        if !pressure_request && self.worker_left_to_unsandboxed_command(now) {
            crate::phase_telemetry::add("worker_admission_left_to_unsandboxed", Duration::ZERO);
            return Ok(());
        }
        let _launch = crate::phase_telemetry::span("worker_admission_launch");
        // One detached worker for the whole host. The request is already
        // durable: the next open after that worker exits serves it.
        // The directory is this broker's own captured host state (unit tests
        // inject theirs through the thread-local seam instead).
        #[cfg(test)]
        let worker_directory = host_deleter_lock_directory();
        #[cfg(not(test))]
        let worker_directory = self
            .storage_context()
            .host_state_dir
            .as_ref()
            .map(|directory| directory.join("run"));
        if host_artifact_worker_is_running_in(worker_directory) {
            crate::phase_telemetry::add("worker_admission_host_worker_running", Duration::ZERO);
            return Ok(());
        }
        let Some((router, _engine)) = artifact_worker_binaries() else {
            if steady_removal_due {
                self.defer_steady_removal(ARTIFACT_WORKER_STEADY_IDLE_RETRY_MS)?;
            }
            if artifact_due {
                self.defer_artifact_sweep_worker("runtime_unverified")?;
            }
            if checkout_cleanup_due {
                self.defer_auto_checkout_cleanup_worker("runtime_unverified")?;
            }
            if session_retirement_due {
                self.defer_session_retirement_worker("session_retirement_runtime_unverified")?;
            }
            if compact_due {
                self.defer_auto_compact_checkout_worker(
                    "compact_checkout_runtime_unverified",
                    AUTO_COMPACT_BACKFILL_RETRY_MS,
                )?;
            }
            return Ok(());
        };
        let Some(lock) = try_artifact_sweep_worker_lock(&root)? else {
            // This repository's worker is alive (running, coalescing or
            // queued for the host deleter). It reads the backlog after this
            // request became durable or re-reads it after its lanes; anything
            // it misses stays durable for the next open. Never start a second.
            crate::warn_unrecorded(
                "count coalesced artifact worker request",
                self.record_coalesced_artifact_worker_request(),
            );
            return Ok(());
        };
        if !artifact_worker_runtime_is_aligned() {
            if steady_removal_due {
                self.defer_steady_removal(ARTIFACT_WORKER_STEADY_IDLE_RETRY_MS)?;
            }
            if artifact_due {
                self.defer_artifact_sweep_worker("runtime_pair_unverified")?;
            }
            if checkout_cleanup_due {
                self.defer_auto_checkout_cleanup_worker("runtime_pair_unverified")?;
            }
            if session_retirement_due {
                self.defer_session_retirement_worker("session_retirement_runtime_pair_unverified")?;
            }
            if compact_due {
                self.defer_auto_compact_checkout_worker(
                    "compact_checkout_runtime_pair_unverified",
                    AUTO_COMPACT_BACKFILL_RETRY_MS,
                )?;
            }
            return Ok(());
        }
        let canonical_root =
            std::fs::canonicalize(&root).map_err(|source| crate::BrokerError::Io {
                path: root.clone(),
                source,
            })?;
        note_continuation_upgrade(&router);
        let gate_scope = std::env::var_os(crate::gate_database::SCOPE_ENV);
        let mut command = match self.artifact_sweep_worker_command(
            &router,
            &canonical_root,
            gate_scope.as_deref(),
        ) {
            Ok(command) => command,
            Err(_) => {
                if steady_removal_due {
                    self.defer_steady_removal(ARTIFACT_WORKER_STEADY_IDLE_RETRY_MS)?;
                }
                if artifact_due {
                    self.defer_artifact_sweep_worker("storage_context_unavailable")?;
                }
                if checkout_cleanup_due {
                    self.defer_auto_checkout_cleanup_worker("storage_context_unavailable")?;
                }
                if session_retirement_due {
                    self.defer_session_retirement_worker(
                        "session_retirement_storage_context_unavailable",
                    )?;
                }
                if compact_due {
                    self.defer_auto_compact_checkout_worker(
                        "compact_checkout_storage_context_unavailable",
                        AUTO_COMPACT_BACKFILL_RETRY_MS,
                    )?;
                }
                return Ok(());
            }
        };
        command.env(pass_pacing::TRIGGER_ENV, triggers.join(","));
        configure_artifact_worker_process_group(&mut command);
        // Under the process-wide spawn lock: the worker lives for minutes and
        // must not inherit a pipe another thread is spawning a child with.
        let _child = match crate::bounded_output::spawn_serialized(&mut command) {
            Ok(child) => child,
            Err(error) => {
                if steady_removal_due {
                    self.defer_steady_removal(ARTIFACT_WORKER_STEADY_IDLE_RETRY_MS)?;
                }
                if artifact_due {
                    self.defer_artifact_sweep_worker(&format!("worker_launch_failed: {error}"))?;
                }
                if checkout_cleanup_due {
                    self.defer_auto_checkout_cleanup_worker(&format!(
                        "worker_launch_failed: {error}"
                    ))?;
                }
                if session_retirement_due {
                    self.defer_session_retirement_worker(&format!(
                        "session_retirement_worker_launch_failed: {error}"
                    ))?;
                }
                if compact_due {
                    self.defer_auto_compact_checkout_worker(
                        &format!("compact_checkout_worker_launch_failed: {error}"),
                        AUTO_COMPACT_BACKFILL_RETRY_MS,
                    )?;
                }
                return Ok(());
            }
        };
        if self.sandboxed_worker_wait().is_some() {
            crate::warn_unrecorded(
                "end the wait for an unsandboxed cleanup worker",
                self.store_ref().meta_set(SANDBOXED_WORKER_WAIT_KEY, ""),
            );
        }
        // The advisory lock is intentionally content-free. Writing a PID
        // here could truncate another file if the lock path were hard-linked
        // between validation and open. Dropping the parent lock lets the
        // child (which already exists and is blocked on the same OS lock) take
        // over without a PID race.
        drop(lock);
        Ok(())
    }

    /// Execute the detached worker's bounded artifact and requested cleanup
    /// lanes. The artifact loop itself remains cache-only. Each lane retains
    /// its own request when a pass is incomplete and backs off after repeated
    /// no-progress passes so open files or concurrent writers cannot keep the
    /// background process alive forever. Checkout candidate discovery currently
    /// scans the full cohort before checking the pass deadline, so the reserved
    /// tranche is cooperative and can overrun on a large cohort; the durable
    /// cursor bounds proof progress after discovery, not discovery time.
    ///
    /// The shared preparation cache measurement reads and never deletes, so
    /// it runs last, after `release_worker_lock` has released this
    /// repository's worker lock: a long walk must not hold back the next
    /// deletion run. A second worker started meanwhile finds the request
    /// marked running and does not walk.
    pub(crate) fn run_artifact_sweep_recovery_worker(
        &mut self,
        release_worker_lock: impl FnOnce(),
    ) -> Result<(), BrokerOpError> {
        // For `broker status`: which `[cleanup]` source this run resolved.
        crate::cleanup_config::record_active(self.store_ref(), self.main_root());
        let worker_started = Instant::now();
        self.record_unattended_pass_triggers();
        let pass_start_fingerprint = self.pass_pacing_fingerprint();
        // The trash catch-up lane starts with the worker, as a process of
        // its own: the volume is usually idle early in a run, which is when
        // deletion is fast, and the other lanes take minutes. A separate
        // process because this worker's disk I/O is throttled (see
        // `lower_artifact_worker_priority`) and a thread cannot lift itself
        // out of a throttled process.
        let lane_started = self.start_checkout_trash_catchup_lane(worker_started, "worker_start");
        // Closed checkouts waiting: the retirement lane process judges them
        // continuously at normal disk priority, instead of this worker's
        // closed lap sharing its throttled 180 s window.
        {
            let _span = crate::phase_telemetry::span("artifact_worker_lane_launch");
            self.start_checkout_retirement_lane();
        }
        let result = self.run_artifact_sweep_recovery_worker_lanes();
        // Recorded before the lock goes back (a worker admitted at once finds
        // it) and before the measurement walk, which can last minutes and
        // would otherwise move the recorded end time past its own work.
        {
            let _span = crate::phase_telemetry::span("artifact_worker_pass_end_record");
            self.record_unattended_pass_end(pass_start_fingerprint);
        }
        release_worker_lock();
        if !lane_started {
            // Entries the lanes moved into the trash during this run.
            self.start_checkout_trash_catchup_lane(worker_started, "worker_end");
        }
        self.run_preparation_cache_measurement_worker_lane();
        // Recorded on every exit, including a busy host deleter, so status
        // shows why a run removed nothing; after the measurement, so its
        // pacer pauses are in the summary and the run's metric row.
        self.persist_unattended_pacing_summary();
        result
    }

    fn pass_pacing_fingerprint(&self) -> Option<pass_pacing::Fingerprint> {
        pass_pacing::read_fingerprint(self.store_ref(), self.remote_tracking_default_tip())
    }

    /// Count why this worker was admitted, from the launcher's trigger list.
    fn record_unattended_pass_triggers(&self) {
        let names = std::env::var(pass_pacing::TRIGGER_ENV).unwrap_or_default();
        let mut counted = false;
        for name in names.split(',') {
            if let Some(counter) = pass_pacing::trigger_counter(name) {
                crate::phase_telemetry::add(counter, Duration::ZERO);
                counted = true;
            }
        }
        if !counted {
            crate::phase_telemetry::add("gc_pass_trigger_unknown", Duration::ZERO);
        }
    }

    /// Whether requests the worker could not finish are still held: they
    /// stay durable across a deadline deferral or an overrun. Compaction is
    /// left out: it is due without an outside cause and would pin the pass as
    /// acting forever.
    fn explicit_requests_held(&mut self) -> bool {
        let artifact = self.artifact_sweep_backlog_pending().unwrap_or(false)
            && crate::AutoCleanupPolicy::artifact_sweep_allowed(self.main_root());
        artifact
            || self
                .auto_checkout_cleanup_recovery_requested()
                .unwrap_or(false)
            || self
                .session_retirement_recovery_requested()
                .unwrap_or(false)
    }

    /// Record how this pass ended, for the next admission's pacing (see
    /// [`pass_pacing::pass_acted`]).
    fn record_unattended_pass_end(&mut self, start: Option<pass_pacing::Fingerprint>) {
        let Some(end) = self.pass_pacing_fingerprint() else {
            return;
        };
        let pacing = unattended_pacing::current_summary(now_ms());
        let held = self.explicit_requests_held();
        let acted = pass_pacing::pass_acted(start.as_ref(), &end, pacing.as_ref(), held);
        pass_pacing::write_last_pass(
            self.store_ref(),
            &pass_pacing::LastPass {
                ended_ms: now_ms(),
                acted,
                fingerprint: end,
            },
        );
    }

    /// The wait recorded by [`Self::worker_left_to_unsandboxed_command`].
    fn sandboxed_worker_wait(&self) -> Option<i64> {
        self.store_ref()
            .meta_get(SANDBOXED_WORKER_WAIT_KEY)
            .ok()
            .flatten()
            .and_then(|since| since.parse().ok())
    }

    /// Whether this command is sandboxed and leaves the due worker to one
    /// that is not. The request stays durable. The wait is bounded, so a
    /// repository used only from sandboxes still gets the lanes that work
    /// there: every launch ends the wait, so one past its bound was ended by
    /// nobody, however long ago it began. One from a later clock starts over.
    fn worker_left_to_unsandboxed_command(&self, now: i64) -> bool {
        if !crate::sandbox_context::current_process_sandboxed() {
            return false;
        }
        match self.sandboxed_worker_wait().map(|since| now - since) {
            Some(waited) if (0..SANDBOXED_WORKER_WAIT_MS).contains(&waited) => true,
            Some(waited) if waited >= SANDBOXED_WORKER_WAIT_MS => false,
            // A wait that cannot be recorded would never end.
            _ => self
                .store_ref()
                .meta_set(SANDBOXED_WORKER_WAIT_KEY, &now.to_string())
                .is_ok(),
        }
    }

    /// Whether pacing skips this admission: only soft lanes asked for it, the
    /// last pass ended recently, and nothing new can have created work.
    fn unattended_pass_paced(&self, triggers: &[&'static str]) -> bool {
        // An empty list means a due lane without a trigger name: not paced.
        if triggers.is_empty() || triggers.iter().copied().any(pass_pacing::is_hard_trigger) {
            crate::phase_telemetry::add("gc_pass_pacing_bypassed_hard_trigger", Duration::ZERO);
            return false;
        }
        let _span = crate::phase_telemetry::span("worker_admission_pacing");
        let last = pass_pacing::read_last_pass(self.store_ref());
        let Some(current) = self.pass_pacing_fingerprint() else {
            return false;
        };
        let verdict = pass_pacing::decide(last.as_ref(), now_ms(), &current);
        crate::phase_telemetry::add(verdict.counter(), Duration::ZERO);
        matches!(verdict, pass_pacing::Verdict::Skip(_))
    }

    /// Whether this detached worker should start the trash catch-up lane:
    /// the worker environment, a durable repository past the post-boot
    /// hold, and `checkout_trash_catchup_needed` (a deletable entry, no lane
    /// process of this repository alive; another repository's live lane is
    /// waited for by ours).
    fn checkout_trash_catchup_wanted(&self, host_dir: Option<&Path>) -> bool {
        if !matches!(std::env::var(ARTIFACT_SWEEP_WORKER_ENV).as_deref(), Ok("1"))
            || crate::host_state::path_is_ephemeral(self.main_root())
            || artifact_worker_post_boot_hold_now().is_some()
        {
            return false;
        }
        self.checkout_trash_catchup_needed(host_dir)
    }

    /// Start the catch-up lane process (`broker gc __trash-catchup`),
    /// detached like this worker, at unthrottled disk I/O (it raises its
    /// own policy). `true` when it was started. `when` names the point of
    /// the worker run, for telemetry.
    fn start_checkout_trash_catchup_lane(
        &mut self,
        worker_started: Instant,
        when: &'static str,
    ) -> bool {
        let host_dir = crate::host_state::resolve_host_state_dir().map(|(dir, _)| dir);
        if !self.checkout_trash_catchup_wanted(host_dir.as_deref()) {
            return false;
        }
        let Some((router, _engine)) = artifact_worker_binaries() else {
            crate::phase_telemetry::add(
                "checkout_trash_catchup_lane_runtime_unverified",
                Duration::ZERO,
            );
            return false;
        };
        let root = self.main_root().to_path_buf();
        let Ok(canonical_root) = std::fs::canonicalize(&root) else {
            return false;
        };
        note_continuation_upgrade(&router);
        let gate_scope = std::env::var_os(crate::gate_database::SCOPE_ENV);
        let Ok(mut command) = self.detached_worker_command(
            &router,
            &canonical_root,
            gate_scope.as_deref(),
            &["broker", "gc", TRASH_CATCHUP_ACTION],
        ) else {
            crate::phase_telemetry::add(
                "checkout_trash_catchup_lane_storage_context",
                Duration::ZERO,
            );
            return false;
        };
        let worker_started_ms = now_ms().saturating_sub(
            i64::try_from(worker_started.elapsed().as_millis()).unwrap_or(i64::MAX),
        );
        command.env(
            TRASH_CATCHUP_WORKER_STARTED_ENV,
            worker_started_ms.to_string(),
        );
        configure_artifact_worker_process_group(&mut command);
        match crate::bounded_output::spawn_serialized(&mut command) {
            Ok(_child) => {
                crate::phase_telemetry::add("checkout_trash_catchup_lane_spawned", Duration::ZERO);
                crate::phase_telemetry::attach(
                    "checkout_trash_catchup_spawn",
                    serde_json::json!({
                        "when": when,
                        "after_worker_start_ms": u64::try_from(worker_started.elapsed().as_millis())
                            .unwrap_or(u64::MAX),
                    }),
                );
                true
            }
            Err(_) => {
                crate::phase_telemetry::add(
                    "checkout_trash_catchup_lane_spawn_failed",
                    Duration::ZERO,
                );
                false
            }
        }
    }

    /// Start the checkout retirement lane process (`broker gc
    /// __retire-lane`), detached like this worker, when this worker may
    /// (the same gates as the trash catch-up lane) and
    /// `checkout_retirement_lane_needed` says closed checkouts wait with no
    /// lane process of this repository alive. `true` when it was started.
    fn start_checkout_retirement_lane(&mut self) -> bool {
        if !matches!(std::env::var(ARTIFACT_SWEEP_WORKER_ENV).as_deref(), Ok("1"))
            || crate::host_state::path_is_ephemeral(self.main_root())
            || artifact_worker_post_boot_hold_now().is_some()
        {
            return false;
        }
        let host_dir = crate::host_state::resolve_host_state_dir().map(|(dir, _)| dir);
        let Some(host_dir) = host_dir else {
            return false;
        };
        if !self.checkout_retirement_lane_needed(&host_dir) {
            return false;
        }
        // A lane started from a worker that cannot list processes (a worker
        // inherited from a sandboxed agent command) would inherit the same
        // sandbox and judge nothing: probe once, and leave the lane to an
        // unsandboxed worker (the managed GC sweep's, or one an operator's
        // command starts). A probe that only ran out of time still starts
        // it: the lane runs at normal disk priority and retries longer.
        if self.checkout_retirement_listing_refused() {
            return false;
        }
        let Some((router, _engine)) = artifact_worker_binaries() else {
            crate::phase_telemetry::add(
                "checkout_retirement_lane_runtime_unverified",
                Duration::ZERO,
            );
            return false;
        };
        let Ok(canonical_root) = std::fs::canonicalize(self.main_root()) else {
            return false;
        };
        note_continuation_upgrade(&router);
        let gate_scope = std::env::var_os(crate::gate_database::SCOPE_ENV);
        let Ok(mut command) = self.detached_worker_command(
            &router,
            &canonical_root,
            gate_scope.as_deref(),
            &["broker", "gc", RETIRE_LANE_ACTION],
        ) else {
            crate::phase_telemetry::add("checkout_retirement_lane_storage_context", Duration::ZERO);
            return false;
        };
        configure_artifact_worker_process_group(&mut command);
        match crate::bounded_output::spawn_serialized(&mut command) {
            Ok(_child) => {
                crate::phase_telemetry::add("checkout_retirement_lane_spawned", Duration::ZERO);
                true
            }
            Err(_) => {
                crate::phase_telemetry::add(
                    "checkout_retirement_lane_spawn_failed",
                    Duration::ZERO,
                );
                false
            }
        }
    }

    /// The detached worker's measurement lane, under the host-wide
    /// measurement slot. Its request stays durable when it cannot finish.
    fn run_preparation_cache_measurement_worker_lane(&mut self) {
        if !matches!(std::env::var(ARTIFACT_SWEEP_WORKER_ENV).as_deref(), Ok("1"))
            || crate::host_state::path_is_ephemeral(self.main_root())
        {
            return;
        }
        crate::warn_unrecorded(
            "measure the shared preparation cache",
            self.run_preparation_cache_measurement_lane(
                measurement_host_lock_directory().as_deref(),
            ),
        );
    }

    /// Start the detached worker for a queued shared preparation cache
    /// measurement. Best effort: the request is durable, and the next broker
    /// open admits the worker if this launch does not happen.
    pub(crate) fn start_preparation_cache_measurement_worker(&mut self) {
        crate::warn_unrecorded(
            "start the shared preparation cache measurement worker",
            self.maybe_start_artifact_sweep_worker(false),
        );
    }

    /// Run `lane` with the host deleter slot pinned for its whole length:
    /// the lane deletes through paths that have no per-deletion gate (Git
    /// checkout removal inside session retirement, checkout archives, the
    /// requested checkout cleanup). `None` when another repository's worker
    /// kept the slot through the pin's bounded wait; the caller defers the
    /// lane with its request durable. Taken with no GC lock held, and the
    /// lane takes its GC lock under the pin: the same order as a
    /// whole-checkout removal, whose GC lock is taken before the slot,
    /// never conflicts, because a pin waits only a bounded time and no
    /// worker waits for another repository's GC lock.
    fn with_host_deleter_pin<T>(
        &mut self,
        lane: impl FnOnce(&mut Self) -> Result<T, BrokerOpError>,
    ) -> Result<Option<T>, BrokerOpError> {
        let Some(pin) = unattended_pacing::pin_host_deleter_slot() else {
            crate::phase_telemetry::add("artifact_worker_host_slot_pin_busy", Duration::ZERO);
            return Ok(None);
        };
        let result = lane(self);
        drop(pin);
        result.map(Some)
    }

    /// The worker run's retirement share: up to
    /// [`SESSION_RETIREMENT_WORKER_RUN_BUDGET`] and never less than the
    /// reserve ([`worker_retirement_run_budget`]). Closing a session deletes
    /// nothing (the missing-checkout lane only records rows), so the share
    /// takes no host deleter slot: another repository's deleting worker no
    /// longer puts it off.
    fn run_worker_retirement_share(
        &mut self,
        request_generation: i64,
        worker_started: Instant,
    ) -> Result<(), BrokerOpError> {
        let remaining = ARTIFACT_SWEEP_WORKER_MAX_DURATION.saturating_sub(worker_started.elapsed());
        let run_budget = worker_retirement_run_budget(remaining);
        crate::phase_telemetry::value("artifact_worker_retirement_share_budget", run_budget);
        if remaining < SESSION_RETIREMENT_WORKER_RESERVE {
            // Removal overran the run: retirement still gets its reserve.
            crate::phase_telemetry::add(
                "artifact_worker_retirement_share_reserve_used",
                Duration::ZERO,
            );
        }
        let started = Instant::now();
        self.run_session_retirement_recovery_worker_loop_isolated(
            request_generation,
            Some(SESSION_RETIREMENT_WORKER_MAX_PASSES),
            Some(run_budget),
        )?;
        crate::phase_telemetry::add("artifact_worker_retirement_share_used", started.elapsed());
        Ok(())
    }

    fn run_artifact_sweep_recovery_worker_lanes(&mut self) -> Result<(), BrokerOpError> {
        // The worker's removal and retirement lanes share one worktree
        // listing for the lookups that re-verify on disk.
        let _inventory = crate::git::WorktreeInventoryRunScope::enter();
        let gates_open_for_test = worker_lane_gates_open_for_test();
        if !gates_open_for_test
            && !matches!(std::env::var(ARTIFACT_SWEEP_WORKER_ENV).as_deref(), Ok("1"))
        {
            self.write_artifact_sweep_worker_status("refused_environment")?;
            return Ok(());
        }
        if !gates_open_for_test && crate::host_state::path_is_ephemeral(self.main_root()) {
            self.write_artifact_sweep_worker_status("refused_ephemeral_repository")?;
            return Ok(());
        }
        self.reconcile_checkout_cleanup_outbox()?;
        self.reconcile_compact_checkout_backfill()?;
        let reconciled_terminal_rows =
            self.reconcile_terminal_checkout_cleanup_requests(now_ms())?;
        if reconciled_terminal_rows > 0 {
            self.write_artifact_sweep_worker_status(&format!(
                "terminal_checkout_requests_reconciled={reconciled_terminal_rows}"
            ))?;
        }
        // Retiring closed checkouts and draining their trash needs no other
        // lane to be due: it runs first in every worker run that finds it
        // due, within its own budget, and never waits for memory pressure.
        if self.checkout_retirement_due(now_ms()) && artifact_worker_post_boot_hold_now().is_none()
        {
            crate::warn_unrecorded(
                "retire closed checkouts and drain their trash",
                self.run_checkout_retirement(Instant::now() + CHECKOUT_RETIREMENT_WORKER_BUDGET)
                    .map(|_| ()),
            );
        }
        // The main-checkout sync timer: one bounded fetch and one
        // fast-forward attempt when a launcher claimed the slot.
        let main_root = self.main_root().to_path_buf();
        crate::main_checkout_sync::run_timer_lane(self.store(), &main_root, now_ms());
        // Local branches of cleaned sessions whose work is merged: one
        // bounded slice per run.
        self.run_merged_branch_lane();
        // Git litter that slows every ref listing: remote-tracking refs of
        // branches deleted on the remote. Gated per rule, bounded per pass.
        self.run_ref_backlog_lane();
        // Closed checkouts that still exist and have no snapshot ref: a few per run.
        self.run_snapshot_backfill_lane();
        // Git's rerere cache, which Git itself prunes only in `git gc`: once an hour.
        self.run_rerere_cache_lane();
        // JJ workspaces whose checkout directory is gone: bounded batches,
        // every 15 minutes while there is work, every 6 hours otherwise.
        self.run_jj_orphan_workspace_lane();
        // Git worktree registrations whose folder is gone: proven dead one
        // by one, at most every hour while there is work.
        self.run_dead_worktree_registration_lane();
        // JJ's operation history, which JJ never trims: keep the newest
        // operations, delete unreachable op-store files. Rare and paced.
        self.run_jj_op_history_lane();
        // Gate logs older than 24 h that no gate result row names: once an hour.
        self.run_gate_log_retention_lane();
        // Aged gate result rows of closed sessions and their logs: once an hour.
        self.run_gate_row_expiry_lane();
        // Old observational events, finished operations and receipts, and the
        // caches of closed sessions: short batches, once an hour when done.
        self.run_record_retention_lane();
        // Lock files of cleaned sessions and old review logs: once an hour.
        self.run_session_run_files_lane();
        // Artifact-use locks and markers left behind by retired or removed
        // checkouts and killed producers: once an hour, capped per run.
        self.run_artifact_use_reconcile_lane();
        let artifact_pending = self.artifact_sweep_backlog_pending()?
            && crate::AutoCleanupPolicy::artifact_sweep_allowed(self.main_root());
        let checkout_cleanup_pending = self.auto_checkout_cleanup_recovery_requested()?;
        let session_retirement_state = self.session_retirement_recovery_state()?;
        let mut session_retirement_pending = session_retirement_state.unwrap_or(false);
        let compact_pending = self.compact_checkout_work_pending()?;
        let removal_trigger = self.checkout_removal_trigger_due(now_ms())?;
        let capacity_removal_due = removal_trigger.is_some();
        let steady_removal_due = removal_trigger == Some(CheckoutRemovalTrigger::Steady);
        if !(artifact_pending
            || checkout_cleanup_pending
            || session_retirement_pending
            || compact_pending
            || capacity_removal_due)
        {
            if session_retirement_state.is_some() {
                self.write_artifact_sweep_worker_status("no_backlog")?;
            }
            return Ok(());
        }
        // Retirement gets its share of every worker run, not only of runs a
        // foreground pass happened to leave a request for: a run started for
        // any lane queues one itself (outside the ten-minute pause after a
        // completed lap).
        if !session_retirement_pending {
            self.request_worker_session_retirement();
            session_retirement_pending = self.session_retirement_recovery_requested()?;
        }
        let namespace = self.artifact_sweep_namespace()?.to_string();
        let now = now_ms();
        let artifact_due = artifact_pending
            && !worker_retry_pending(self.store(), &namespace, now)?
            && !self.artifact_sweep_worker_resting(now)?;
        let checkout_cleanup_due =
            checkout_cleanup_pending && !self.auto_checkout_cleanup_retry_pending(now)?;
        let session_retirement_generation = if session_retirement_pending {
            self.session_retirement_due_generation(now)?
        } else {
            None
        };
        let session_retirement_due = session_retirement_generation.is_some();
        let compact_due = compact_pending && self.compact_checkout_work_due(now)?;
        if !(artifact_due
            || checkout_cleanup_due
            || session_retirement_due
            || compact_due
            || capacity_removal_due)
        {
            self.write_artifact_sweep_worker_status("retry_deferred")?;
            return Ok(());
        }
        if !gates_open_for_test && !artifact_worker_runtime_is_aligned() {
            if steady_removal_due {
                self.defer_steady_removal(ARTIFACT_WORKER_STEADY_IDLE_RETRY_MS)?;
            }
            if artifact_due {
                self.defer_artifact_sweep_worker("runtime_pair_unverified")?;
            }
            if checkout_cleanup_due {
                self.defer_auto_checkout_cleanup_worker("runtime_pair_unverified")?;
            }
            if session_retirement_due {
                self.defer_session_retirement_worker("session_retirement_runtime_pair_unverified")?;
            }
            if compact_due {
                self.defer_auto_compact_checkout_worker(
                    "compact_checkout_runtime_pair_unverified",
                    AUTO_COMPACT_BACKFILL_RETRY_MS,
                )?;
            }
            return Ok(());
        }
        // Right after boot the machine is busy starting everything else: the
        // heavy lanes (checkout removal, compaction and its cohort-index
        // walk, requested checkout cleanup) are not due yet. Their requests
        // stay durable and become due when the hold ends.
        let heavy_lanes_held = match artifact_worker_post_boot_hold_now() {
            Some(remaining) if capacity_removal_due || compact_due || checkout_cleanup_due => {
                self.hold_heavy_artifact_worker_lanes_after_boot(
                    remaining,
                    removal_trigger,
                    compact_due,
                    checkout_cleanup_due,
                )?;
                true
            }
            _ => false,
        };
        let capacity_removal_due = capacity_removal_due && !heavy_lanes_held;
        let compact_due = compact_due && !heavy_lanes_held;
        let checkout_cleanup_due = checkout_cleanup_due && !heavy_lanes_held;
        if heavy_lanes_held && !(artifact_due || session_retirement_due) {
            return Ok(());
        }
        let coalesced = self.take_coalesced_artifact_worker_requests()?;
        unattended_pacing::record_requests_coalesced(coalesced);
        // One unattended deleter per machine: the pacer takes the host
        // deleter slot right before each deletion and gives it back after
        // it, so the run starts judging at once instead of queueing behind
        // another repository's whole run.
        let worker_started = Instant::now();
        // Leaked Git probe directories. Each goes through the pinned tree
        // removal, so it is paced and takes the host deleter slot (with its
        // pressure check) only while it deletes; the fresh Git verdict check
        // runs when the removal opens the tree, before any pacer gate. A slot
        // busy for one directory ends the sweep's waiting for the others;
        // the cache lane starts with a fresh pass either way.
        {
            let _span = crate::phase_telemetry::span("artifact_worker_probe_directory_sweep");
            crate::git_probe_cache::sweep_stale_probe_directories();
        }
        unattended_pacing::clear_host_deleter_busy();
        // Removal is what frees a checkout slot: it goes first, before
        // retirement and cache work, under capacity pressure with the
        // capacity limits and otherwise as the steady removal of landed
        // checkouts (a shorter slice, fewer removals, longer waits). Across
        // the run's slices it may use all of the cache lane but
        // `ARTIFACT_WORKER_CACHE_LANE_MIN`, so the cache lane always keeps
        // that much of the run.
        let cache_lane_reserved = if artifact_due {
            ARTIFACT_WORKER_CACHE_LANE_MIN
        } else {
            Duration::ZERO
        };
        let capacity_allowance = capacity_allowance_per_run(artifact_due.then(|| {
            artifact_worker_cache_lane_duration(
                checkout_cleanup_due,
                compact_due,
                session_retirement_due,
            )
        }));
        let capacity_spent = std::cell::Cell::new(Duration::ZERO);
        let capacity_limits = || CapacitySliceLimits {
            budget: ARTIFACT_WORKER_CAPACITY_REMOVAL_SLICE
                .min(capacity_allowance.saturating_sub(capacity_spent.get())),
            cache_lane_reserved,
            ..CapacitySliceLimits::WORKER
        };
        let capacity_slice_started = Instant::now();
        if capacity_removal_due {
            // Steady removal keeps taking slices while its lap is unfinished
            // and nothing blocks, within the capacity allowance of the run.
            self.run_capacity_removal_slices(
                worker_started,
                capacity_allowance,
                capacity_limits(),
            )?;
        }
        let capacity_slice_used = capacity_slice_started.elapsed();
        capacity_spent.set(capacity_slice_used);
        if let Some(request_generation) = session_retirement_generation {
            self.run_worker_retirement_share(request_generation, worker_started)?;
        } else {
            crate::phase_telemetry::add("artifact_worker_retirement_not_due", Duration::ZERO);
        }
        let cache_lane_result = if artifact_due {
            (|| {
                let policy = load_retention_policy(self.main_root())?;
                if policy.artifact_sweep_budget_ms == 0 {
                    return self.defer_artifact_sweep_worker("artifact_sweep_disabled");
                }
                let request_generation = self
                    .artifact_sweep_meta_get(ARTIFACT_SWEEP_RECOVERY_REQUESTED_KEY)?
                    .and_then(|value| value.parse::<i64>().ok())
                    .unwrap_or(0);
                // Cache discovery/removal shares the singleton process with a
                // separate cleanup lane. It yields a reserved tranche whenever
                // any due lifecycle lane needs time, so a wide cache backlog
                // cannot starve retirement or checkout progress.
                let cache_duration = artifact_worker_cache_lane_duration(
                    checkout_cleanup_due,
                    compact_due,
                    session_retirement_due,
                )
                .saturating_sub(capacity_slice_used);
                let mut cache_passes = 0usize;
                self.run_artifact_sweep_recovery_worker_loop(
                    &policy,
                    request_generation,
                    Some(ARTIFACT_SWEEP_WORKER_MAX_PASSES),
                    Some(cache_duration),
                    |broker, policy, remaining| {
                        let mut remaining = remaining;
                        if cache_passes > 0 {
                            // Each pass releases the GC lock; leave it free
                            // long enough for a waiter, then let checkout
                            // removal take its slice before more cache work
                            // (unless the post-boot hold put removal off).
                            let started = Instant::now();
                            std::thread::sleep(ARTIFACT_WORKER_GC_LOCK_YIELD);
                            if !heavy_lanes_held {
                                broker.run_capacity_removal_slice_isolated(
                                    worker_started,
                                    capacity_limits(),
                                    false,
                                )?;
                            }
                            let used = started.elapsed();
                            capacity_spent.set(capacity_spent.get().saturating_add(used));
                            remaining = remaining.map(|remaining| remaining.saturating_sub(used));
                            if remaining.is_some_and(|remaining| remaining.is_zero()) {
                                return Ok((ArtifactSweepOutcome::no_work(false, None), 0));
                            }
                        }
                        // A cache pass takes the GC lock too: let a waiting
                        // foreground command have it first.
                        let waited = wait_out_foreground_gc_lock_waiter(
                            broker.main_root(),
                            remaining
                                .unwrap_or(GC_LOCK_FOREGROUND_WAIT)
                                .min(GC_LOCK_FOREGROUND_WAIT),
                            "artifact_worker_cache_yielded_to_foreground",
                        );
                        remaining = remaining.map(|remaining| remaining.saturating_sub(waited));
                        if remaining.is_some_and(|remaining| remaining.is_zero()) {
                            return Ok((ArtifactSweepOutcome::no_work(false, None), 0));
                        }
                        cache_passes += 1;
                        crate::phase_telemetry::add("artifact_worker_cache_passes", Duration::ZERO);
                        let deadline =
                            Instant::now() + artifact_worker_cache_pass_budget(remaining);
                        unattended_pacing::clear_host_deleter_busy();
                        let pass = {
                            let _span = crate::phase_telemetry::span("artifact_worker_cache_pass");
                            broker.sweep_artifacts_autonomously_with_deadline(
                                policy,
                                ArtifactSweepScope::AutomaticContinuation,
                                Some(deadline),
                            )
                        };
                        if pass
                            .as_ref()
                            .is_ok_and(|(outcome, _)| outcome.entries_reclaimed == 0)
                        {
                            crate::phase_telemetry::add(
                                "artifact_worker_cache_pass_reclaimed_nothing",
                                Duration::ZERO,
                            );
                        }
                        // Each tree removal gives the deleter slot back when
                        // it returns; nothing of this pass keeps it into the
                        // next one's discovery.
                        unattended_pacing::release_host_deleter_slot();
                        pass
                    },
                )
            })()
        } else {
            Ok(())
        };

        self.run_cleanup_after_cache_lane(cache_lane_result, |broker| {
            // Compact archives run only in this detached worker. A fresh
            // wake may have arrived during the cache lane, so recheck policy,
            // the backfill marker and per-session due times here.
            let compact_pending = !heavy_lanes_held && broker.compact_checkout_work_pending()?;
            let compact_due = compact_pending && broker.compact_checkout_work_due(now_ms())?;
            let cleanup_pending_before_compact = if compact_due {
                broker.auto_checkout_cleanup_recovery_requested()?
            } else {
                false
            };
            let cleanup_due_before_compact = cleanup_pending_before_compact
                && !broker.auto_checkout_cleanup_retry_pending(now_ms())?;
            if compact_due {
                let remaining_for_compact = || {
                    ARTIFACT_SWEEP_WORKER_MAX_DURATION
                        .saturating_sub(worker_started.elapsed())
                        .saturating_sub(SESSION_RETIREMENT_WORKER_RESERVE)
                };
                let cleanup_reserve = if cleanup_due_before_compact {
                    AUTO_CHECKOUT_CLEANUP_WORKER_RESERVE
                } else {
                    Duration::ZERO
                };
                let _span = crate::phase_telemetry::span("artifact_worker_compact_checkout_pass");
                // The index walk paces itself and holds no lock: it runs
                // first, on its own budget within the worker's, before the
                // pin and the GC lock, so its waits block no one and the
                // pass keeps its full budget.
                match broker.compact_checkout_index_catch_up(
                    remaining_for_compact().saturating_sub(cleanup_reserve),
                ) {
                    Err(error @ BrokerOpError::Store(_)) => return Err(error),
                    Err(error) => broker.defer_auto_compact_checkout_worker(
                        &format!("compact_checkout_index_failed: {error}"),
                        AUTO_COMPACT_CHECKOUT_RETRY_MS,
                    )?,
                    Ok(()) => {
                        if let Some(pass_budget) = compact_checkout_worker_pass_budget(
                            remaining_for_compact(),
                            cleanup_due_before_compact,
                        ) {
                            let deadline = Instant::now() + pass_budget;
                            let pass = broker.with_host_deleter_pin(|broker| {
                                Ok(broker.auto_compact_checkout_recovery_pass_indexed(deadline))
                            })?;
                            match pass {
                                None => broker.defer_auto_compact_checkout_worker(
                                    "compact_checkout_host_deleter_busy",
                                    ARTIFACT_WORKER_CAPACITY_REMOVAL_LOCK_BUSY_RETRY_MS,
                                )?,
                                Some(Err(error)) => {
                                    if matches!(error, BrokerOpError::Store(_)) {
                                        return Err(error);
                                    }
                                    broker.defer_auto_compact_checkout_worker(
                                        &format!("compact_checkout_pass_failed: {error}"),
                                        AUTO_COMPACT_CHECKOUT_RETRY_MS,
                                    )?;
                                }
                                Some(Ok(_)) => {}
                            }
                        } else {
                            broker.defer_auto_compact_checkout_worker(
                                "compact_checkout_worker_reserve_unavailable",
                                AUTO_COMPACT_BACKFILL_RETRY_MS,
                            )?;
                        }
                    }
                }
            }

            // A cleanup request may have arrived while the cache lane was
            // working. Re-read its generation instead of letting the worker
            // exit with newly queued work stranded behind its singleton lock.
            // A close that found this worker holding the GC lock left its
            // request in the outbox without a generation: queue it first.
            broker.reconcile_checkout_cleanup_outbox()?;
            let cleanup_pending = broker.auto_checkout_cleanup_recovery_requested()?;
            let cleanup_due = !heavy_lanes_held
                && cleanup_pending
                && !broker.auto_checkout_cleanup_retry_pending(now_ms())?;
            if cleanup_due {
                let request_generation = broker
                    .artifact_sweep_meta_get(AUTO_CHECKOUT_CLEANUP_REQUESTED_KEY)?
                    .and_then(|value| value.parse::<i64>().ok())
                    .unwrap_or(0);
                let remaining =
                    ARTIFACT_SWEEP_WORKER_MAX_DURATION.saturating_sub(worker_started.elapsed());
                let ran = broker.with_host_deleter_pin(|broker| {
                    broker.run_auto_checkout_cleanup_recovery_worker_loop(
                        request_generation,
                        Some(AUTO_CHECKOUT_CLEANUP_WORKER_MAX_PASSES),
                        Some(remaining.saturating_sub(SESSION_RETIREMENT_WORKER_RESERVE)),
                        |broker, generation, pass_budget| {
                            let Some(pass_budget) = pass_budget else {
                                return Ok(None);
                            };
                            let deadline = Instant::now() + pass_budget;
                            broker.auto_checkout_cleanup_recovery_pass(generation, deadline)
                        },
                    )
                })?;
                if ran.is_none() {
                    broker.defer_auto_checkout_cleanup_worker_for(
                        "checkout_cleanup_host_deleter_busy",
                        ARTIFACT_WORKER_CAPACITY_REMOVAL_LOCK_BUSY_RETRY_MS,
                    )?;
                }
            }

            // A request may arrive while this process owns the singleton
            // worker lock and is spending its cache, compaction, or checkout
            // tranche. Re-read it last and use only the reserved time left
            // under the original five-minute worker cap.
            if let Some(request_generation) = broker.session_retirement_due_generation(now_ms())? {
                let remaining =
                    ARTIFACT_SWEEP_WORKER_MAX_DURATION.saturating_sub(worker_started.elapsed());
                if remaining.is_zero() {
                    broker.defer_session_retirement_request(
                        request_generation,
                        "session_retirement_post_cache_reserve_unavailable",
                    )?;
                    broker.write_artifact_sweep_worker_status(
                        "session_retirement_post_cache_reserve_unavailable",
                    )?;
                } else {
                    let started = Instant::now();
                    broker.run_session_retirement_recovery_worker_loop_isolated(
                        request_generation,
                        Some(SESSION_RETIREMENT_WORKER_MAX_PASSES),
                        Some(remaining.min(SESSION_RETIREMENT_WORKER_RUN_BUDGET)),
                    )?;
                    crate::phase_telemetry::add(
                        "artifact_worker_retirement_share_used",
                        started.elapsed(),
                    );
                }
            }
            Ok(())
        })?;
        // How long this run held the host's single-deleter slot is the
        // pacer's `host_slot_held_ms`, recorded with the run's summary as
        // `artifact_worker_host_slot_held`.
        Ok(())
    }

    /// Whether a worker checkout removal slice is due:
    /// [`Self::checkout_removal_trigger_due`] names a trigger.
    #[cfg(test)]
    pub(crate) fn capacity_removal_due(&mut self, now: i64) -> Result<bool, BrokerOpError> {
        Ok(self.checkout_removal_trigger_due(now)?.is_some())
    }

    /// What makes a worker checkout removal slice due now, if anything.
    /// Automatic removal must be on. With the recorded linked-checkout count
    /// at three quarters of the limit configured now it is capacity
    /// pressure, once the last pressure slice's retry time has passed
    /// (unchanged). Otherwise it is the steady removal of landed checkouts
    /// when [`Self::steady_removal_due`] says so. Reads no checkout.
    pub(crate) fn checkout_removal_trigger_due(
        &mut self,
        now: i64,
    ) -> Result<Option<CheckoutRemovalTrigger>, BrokerOpError> {
        if !crate::AutoCleanupPolicy::load(self.main_root()).is_ok_and(|policy| policy.auto_remove)
        {
            return Ok(None);
        }
        if self.recorded_checkout_capacity_pressure_at_current_limit() {
            let pending =
                self.removal_retry_pending(ARTIFACT_WORKER_CAPACITY_REMOVAL_RETRY_AFTER_KEY, now)?;
            return Ok((!pending).then_some(CheckoutRemovalTrigger::Pressure));
        }
        Ok(self
            .steady_removal_due(now)?
            .then_some(CheckoutRemovalTrigger::Steady))
    }

    /// Whether the steady removal of landed checkouts is due, from the
    /// database alone. A closed spawned session must still hold its
    /// checkout (with none, the worker is never woken for it), and no hard
    /// retry may be pending (memory pressure that outlasted the pacer,
    /// failed removals, a held lock, a worker that could not run the
    /// slice). Then it is due once its retry time passed (a minute after a
    /// removal, 5 to 30 minutes after slices that found nothing), or at once
    /// when a closed checkout's cleanup request became due since the last
    /// steady slice, so removal follows a landing within about a minute of
    /// its grace ending instead of waiting out the idle back-off.
    pub(crate) fn steady_removal_due(&mut self, now: i64) -> Result<bool, BrokerOpError> {
        if !self.store().closed_spawned_checkout_pending()?
            || self
                .removal_retry_pending(ARTIFACT_WORKER_STEADY_REMOVAL_HARD_RETRY_AFTER_KEY, now)?
        {
            return Ok(false);
        }
        if !self.removal_retry_pending(ARTIFACT_WORKER_STEADY_REMOVAL_RETRY_AFTER_KEY, now)? {
            return Ok(true);
        }
        let last_run = self
            .artifact_sweep_meta_get(ARTIFACT_WORKER_STEADY_REMOVAL_LAST_RUN_KEY)?
            .and_then(|value| value.parse::<i64>().ok())
            .unwrap_or(0);
        Ok(self
            .store()
            .checkout_cleanup_became_due_between(last_run, now)?)
    }

    /// Whether a worker run may take another steady slice right after one
    /// that stopped with the lap unfinished: a closed spawned session still
    /// holds its checkout and no hard retry is pending. The steady retry
    /// the last slice set is not waited out; it paces broker opens, not a
    /// run that is still going.
    fn steady_removal_continuable(&mut self, now: i64) -> Result<bool, BrokerOpError> {
        Ok(self.store().closed_spawned_checkout_pending()?
            && !self
                .removal_retry_pending(ARTIFACT_WORKER_STEADY_REMOVAL_HARD_RETRY_AFTER_KEY, now)?)
    }

    /// Keep the worker from being woken again for steady removal for
    /// `wait_ms`: a run that was due for it exited before its slice (the
    /// host deleter slot was busy, the runtime could not be verified, the
    /// worker could not start, or no time was left for a slice).
    pub(crate) fn defer_steady_removal(&mut self, wait_ms: i64) -> Result<(), BrokerOpError> {
        crate::phase_telemetry::add("artifact_worker_steady_removal_deferred", Duration::ZERO);
        self.artifact_sweep_meta_set(
            ARTIFACT_WORKER_STEADY_REMOVAL_HARD_RETRY_AFTER_KEY,
            &now_ms().saturating_add(wait_ms).to_string(),
        )
    }

    /// Put the heavy lanes due in this run off until the post-boot hold
    /// ends, `remaining` from now: each keeps its request and gets a retry
    /// time, exactly as a lane deferred for a busy lock does. Nothing is
    /// removed, skipped or completed.
    fn hold_heavy_artifact_worker_lanes_after_boot(
        &mut self,
        remaining: Duration,
        removal_trigger: Option<CheckoutRemovalTrigger>,
        compact_due: bool,
        checkout_cleanup_due: bool,
    ) -> Result<(), BrokerOpError> {
        crate::phase_telemetry::add("artifact_worker_post_boot_hold", remaining);
        let wait_ms = i64::try_from(remaining.as_millis())
            .unwrap_or(i64::MAX)
            .max(1);
        match removal_trigger {
            Some(CheckoutRemovalTrigger::Steady) => self.defer_steady_removal(wait_ms)?,
            Some(CheckoutRemovalTrigger::Pressure) => self.artifact_sweep_meta_set(
                ARTIFACT_WORKER_CAPACITY_REMOVAL_RETRY_AFTER_KEY,
                &now_ms().saturating_add(wait_ms).to_string(),
            )?,
            None => {}
        }
        if compact_due {
            self.defer_auto_compact_checkout_worker("compact_checkout_post_boot_hold", wait_ms)?;
        }
        if checkout_cleanup_due {
            self.defer_auto_checkout_cleanup_worker_for(
                "checkout_cleanup_post_boot_hold",
                wait_ms,
            )?;
        }
        self.write_artifact_sweep_worker_status(&format!("post_boot_hold remaining_ms={wait_ms}"))
    }

    /// Whether the retry time stored under `key` is still ahead of `now`.
    fn removal_retry_pending(&mut self, key: &str, now: i64) -> Result<bool, BrokerOpError> {
        Ok(self
            .artifact_sweep_meta_get(key)?
            .and_then(|value| value.parse::<i64>().ok())
            .is_some_and(|retry_after| retry_after > now))
    }

    /// Test seam: end the steady removal back-off now, as if its wait had
    /// passed, keeping the idle streak.
    #[cfg(test)]
    pub(crate) fn end_steady_removal_back_off_for_test(&mut self) {
        self.artifact_sweep_meta_set(ARTIFACT_WORKER_STEADY_REMOVAL_RETRY_AFTER_KEY, "")
            .unwrap();
    }

    /// Test seam: end a hard steady retry (a held lock, memory pressure,
    /// failures) now, as if its wait had passed.
    #[cfg(test)]
    pub(crate) fn end_steady_removal_hard_retry_for_test(&mut self) {
        self.artifact_sweep_meta_set(ARTIFACT_WORKER_STEADY_REMOVAL_HARD_RETRY_AFTER_KEY, "")
            .unwrap();
    }

    /// Test seam: whether a hard steady retry is pending now.
    #[cfg(test)]
    pub(crate) fn steady_removal_hard_retry_pending_for_test(&mut self) -> bool {
        self.removal_retry_pending(
            ARTIFACT_WORKER_STEADY_REMOVAL_HARD_RETRY_AFTER_KEY,
            now_ms(),
        )
        .unwrap()
    }

    /// Test seam: end the capacity pressure retry now, as if its wait had
    /// passed, keeping the out-of-time streak.
    #[cfg(test)]
    pub(crate) fn end_capacity_removal_back_off_for_test(&mut self) {
        self.artifact_sweep_meta_set(ARTIFACT_WORKER_CAPACITY_REMOVAL_RETRY_AFTER_KEY, "")
            .unwrap();
    }

    /// Test seam: set the steady idle streak, as if that many idle steady
    /// slices had run.
    #[cfg(test)]
    pub(crate) fn set_steady_removal_idle_streak_for_test(&mut self, streak: u32) {
        self.artifact_sweep_meta_set(
            ARTIFACT_WORKER_STEADY_REMOVAL_IDLE_STREAK_KEY,
            &streak.to_string(),
        )
        .unwrap();
    }

    /// [`Self::run_capacity_removal_slice_with`] for the worker: a failure
    /// other than the database's is recorded in the worker status and never
    /// stops the run's other lanes. Returns the slice's summary, `None` when
    /// no slice ran or it failed.
    fn run_capacity_removal_slice_isolated(
        &mut self,
        worker_started: Instant,
        limits: CapacitySliceLimits,
        continuation: bool,
    ) -> Result<Option<CapacitySliceSummary>, BrokerOpError> {
        match self.run_capacity_removal_slice_inner(worker_started, limits, continuation) {
            Ok((_, summary)) => Ok(summary),
            Err(error) if matches!(error, BrokerOpError::Store(_)) => Err(error),
            Err(error) => {
                crate::phase_telemetry::add(
                    "artifact_worker_capacity_removal_failed",
                    Duration::ZERO,
                );
                self.write_artifact_sweep_worker_status(&format!(
                    "capacity_removal_failed: {error}"
                ))?;
                Ok(None)
            }
        }
    }

    /// The worker run's checkout removal slices, within `allowance` of the
    /// run: one slice, then more back to back while each stops with the
    /// steady lap unfinished and nothing blocking
    /// ([`steady_slice_may_continue`]) and at least two minimum slices of
    /// the allowance remain. Each slice's budget is the rest of the
    /// allowance at most; between slices the GC lock stays free for a
    /// waiting command's poll. Returns the time the slices used.
    pub(crate) fn run_capacity_removal_slices(
        &mut self,
        worker_started: Instant,
        allowance: Duration,
        limits: CapacitySliceLimits,
    ) -> Result<Duration, BrokerOpError> {
        let started = Instant::now();
        let mut continuation = false;
        loop {
            let left = allowance.saturating_sub(started.elapsed());
            let slice_limits = CapacitySliceLimits {
                budget: limits.budget.min(left),
                ..limits
            };
            let summary = self.run_capacity_removal_slice_isolated(
                worker_started,
                slice_limits,
                continuation,
            )?;
            let left = allowance.saturating_sub(started.elapsed());
            let run_left = ARTIFACT_SWEEP_WORKER_MAX_DURATION
                .saturating_sub(worker_started.elapsed())
                .saturating_sub(SESSION_RETIREMENT_WORKER_RESERVE);
            let room = ARTIFACT_WORKER_CAPACITY_REMOVAL_MIN_SLICE.saturating_mul(2);
            if !summary.is_some_and(|summary| steady_slice_may_continue(&summary))
                || left < room
                || run_left < room
            {
                break;
            }
            crate::phase_telemetry::add(
                "artifact_worker_capacity_removal_continued",
                Duration::ZERO,
            );
            std::thread::sleep(ARTIFACT_WORKER_GC_LOCK_YIELD);
            #[cfg(test)]
            if HARD_RETRY_BETWEEN_SLICES.with(std::cell::Cell::get) {
                self.defer_steady_removal(ARTIFACT_WORKER_CAPACITY_REMOVAL_LOCK_BUSY_RETRY_MS)?;
            }
            continuation = true;
        }
        Ok(started.elapsed())
    }

    /// One bounded closed-checkout removal slice of the detached worker.
    /// With registered checkouts at three quarters of the limit it runs
    /// with [`CapacitySliceLimits`] as given (trigger `pressure`); otherwise
    /// it is the steady removal of landed checkouts (trigger `steady`): the
    /// priority lane and a short stretch of the lap, within the steady
    /// allowance, and the same proofs. The worker already runs at
    /// background priority. The slice first takes a host-wide judging
    /// permit (ending with a short retry when all are taken); it takes the
    /// host's single-deleter slot only right before Git removes a checkout
    /// (`host_deleter_busy` when another worker keeps it through the
    /// bounded wait) and gives it back after that removal's charge. Before each pass it yields to a foreground
    /// command waiting for the GC lock and checks pressure on the unattended
    /// pacer: memory pressure is waited out and stops the slice when it
    /// outlasts the pacer's pause budget (`memory_backoff`); load (or Linux
    /// I/O pressure) is waited for at most `LOAD_GATE_WAIT`, after which the
    /// pass runs anyway and the slice makes at most
    /// `ARTIFACT_WORKER_LOAD_THROTTLED_REMOVALS` removal (`load_throttled`),
    /// with the next slice at the normal cadence but no sooner than
    /// `ARTIFACT_WORKER_LOAD_THROTTLE_GAP_MS`. Each pass removes at most one
    /// checkout; selection, and revalidation between its steps, honor
    /// `ARTIFACT_WORKER_CAPACITY_REMOVAL_PASS_BUDGET`, while a revalidation
    /// step already running (lease and gate checks, the cleanliness walk)
    /// and Git's removal of the one checkout a pass started run to the end.
    /// After each removal the slice waits out what Git deleted on the pacer
    /// with no GC lock or lifecycle claim held. Between passes it keeps the
    /// GC lock free long enough for a waiting command's poll, and at least
    /// as long as the last pass held it when Git deleted in that pass.
    /// Returns the slice's combined report, `None` when no removal pass ran.
    #[cfg(test)]
    pub(crate) fn run_capacity_removal_slice(
        &mut self,
        worker_started: Instant,
    ) -> Result<Option<crate::AutoCleanupReport>, BrokerOpError> {
        self.run_capacity_removal_slice_with(worker_started, CapacitySliceLimits::WORKER)
    }

    /// The capacity removal slice described on `run_capacity_removal_slice`,
    /// with explicit limits (the worker passes [`CapacitySliceLimits::WORKER`]
    /// within its run allowance).
    #[cfg(test)]
    pub(crate) fn run_capacity_removal_slice_with(
        &mut self,
        worker_started: Instant,
        limits: CapacitySliceLimits,
    ) -> Result<Option<crate::AutoCleanupReport>, BrokerOpError> {
        self.run_capacity_removal_slice_inner(worker_started, limits, false)
            .map(|(report, _)| report)
    }

    /// [`Self::run_capacity_removal_slice_with`], also returning what the
    /// worker needs to decide whether to take another slice right away
    /// (`None` when no slice ran). A `continuation` slice follows one of
    /// the same run that stopped with the steady lap unfinished: it skips
    /// the steady retry that slice set, but not a hard retry, and is due
    /// only while a closed spawned session still holds its checkout.
    fn run_capacity_removal_slice_inner(
        &mut self,
        worker_started: Instant,
        limits: CapacitySliceLimits,
        continuation: bool,
    ) -> Result<CapacitySliceRun, BrokerOpError> {
        let slice_end = |worker_started: Instant| {
            ARTIFACT_SWEEP_WORKER_MAX_DURATION
                .saturating_sub(worker_started.elapsed())
                .saturating_sub(SESSION_RETIREMENT_WORKER_RESERVE)
        };
        let started = Instant::now();
        let mut budget = slice_end(worker_started).min(limits.budget);
        let now = now_ms();
        if !crate::AutoCleanupPolicy::load(self.main_root()).is_ok_and(|policy| policy.auto_remove)
        {
            return Ok((None, None));
        }
        let recorded_pressure = self.recorded_checkout_capacity_pressure_at_current_limit();
        let pressure_retry_pending =
            self.removal_retry_pending(ARTIFACT_WORKER_CAPACITY_REMOVAL_RETRY_AFTER_KEY, now)?;
        // Before counting: under recorded pressure only the pressure retry
        // gates the slice, as it always did; otherwise only the steady
        // trigger can be due, and nothing is counted unless it is.
        let due_before_count = if recorded_pressure {
            !pressure_retry_pending
        } else if continuation {
            self.steady_removal_continuable(now)?
        } else {
            self.steady_removal_due(now)?
        };
        if !due_before_count {
            return Ok((None, None));
        }
        if budget < ARTIFACT_WORKER_CAPACITY_REMOVAL_MIN_SLICE {
            if !recorded_pressure {
                // Due but no time left in this run: do not let the next
                // broker open respawn the worker for it at once.
                self.defer_steady_removal(ARTIFACT_WORKER_CAPACITY_REMOVAL_LOCK_BUSY_RETRY_MS)?;
            }
            return Ok((None, None));
        }
        // The worker can afford a fresh count; it also refreshes the
        // recorded one that broker opens read. Only the registrations are
        // read; under recorded pressure an unreadable registration directory
        // falls back to the full count as before, and without pressure the
        // slice goes on without a count rather than listing every checkout.
        let count_started = Instant::now();
        let usage = match self.registered_checkout_usage() {
            Some(usage) => Ok(usage),
            None if self.recorded_checkout_capacity_pressure() => self.worktree_checkout_usage(),
            None => Ok(None),
        };
        let count_ms = u64::try_from(count_started.elapsed().as_millis()).unwrap_or(u64::MAX);
        crate::phase_telemetry::add(
            "artifact_worker_capacity_removal_count",
            count_started.elapsed(),
        );
        match usage {
            Ok(Some((count, maximum))) => self.record_checkout_usage(count, maximum),
            // No limit configured: there is never pressure, but landed
            // checkouts still go.
            Ok(None) => {}
            Err(_) => {
                if !recorded_pressure {
                    self.defer_steady_removal(ARTIFACT_WORKER_CAPACITY_REMOVAL_LOCK_BUSY_RETRY_MS)?;
                }
                return Ok((None, None));
            }
        }
        // The fresh count, against the limit configured now, picks the
        // trigger; a count recorded against another limit (or with the limit
        // since disabled) never makes a slice `pressure`.
        let trigger = if self.recorded_checkout_capacity_pressure_at_current_limit() {
            CheckoutRemovalTrigger::Pressure
        } else {
            CheckoutRemovalTrigger::Steady
        };
        let due = match trigger {
            CheckoutRemovalTrigger::Pressure => !pressure_retry_pending,
            // Already proved due unless the count just ended pressure.
            CheckoutRemovalTrigger::Steady => {
                !recorded_pressure
                    || if continuation {
                        self.steady_removal_continuable(now)?
                    } else {
                        self.steady_removal_due(now)?
                    }
            }
        };
        if !due {
            return Ok((None, None));
        }
        // At most `HOST_JUDGING_PERMITS` repositories judge at once on this
        // machine. Taken with nothing else held (the deleter slot is given
        // back after every deletion), before the GC lock: permit, then GC
        // lock, then deleter slot, always in that order and every wait
        // bounded. With every permit taken the slice ends with a short retry.
        let permit_started = Instant::now();
        let Some(_judging_permit) = unattended_pacing::take_judging_permit() else {
            crate::phase_telemetry::add(
                "artifact_worker_capacity_removal_judge_permit_busy",
                permit_started.elapsed(),
            );
            let retry_after = now_ms()
                .saturating_add(ARTIFACT_WORKER_CAPACITY_REMOVAL_LOCK_BUSY_RETRY_MS)
                .to_string();
            match trigger {
                CheckoutRemovalTrigger::Pressure => self.artifact_sweep_meta_set(
                    ARTIFACT_WORKER_CAPACITY_REMOVAL_RETRY_AFTER_KEY,
                    &retry_after,
                )?,
                CheckoutRemovalTrigger::Steady => {
                    self.defer_steady_removal(ARTIFACT_WORKER_CAPACITY_REMOVAL_LOCK_BUSY_RETRY_MS)?;
                }
            }
            self.write_artifact_sweep_worker_status(&format!(
                "capacity_removal judge_permit_busy waited_ms={}; retry in {} ms",
                permit_started.elapsed().as_millis(),
                ARTIFACT_WORKER_CAPACITY_REMOVAL_LOCK_BUSY_RETRY_MS
            ))?;
            return Ok((None, None));
        };
        let judge_permit_wait = permit_started.elapsed();
        // Whatever exit the slice takes (a `?` on a failed bookkeeping write
        // included), the deleter slot never outlives it.
        let _slot_release = unattended_pacing::HostDeleterSlotRelease;
        if trigger == CheckoutRemovalTrigger::Steady {
            self.artifact_sweep_meta_set(
                ARTIFACT_WORKER_STEADY_REMOVAL_LAST_RUN_KEY,
                &now.to_string(),
            )?;
        }
        let limits = limits.for_trigger(trigger);
        budget = budget.min(limits.budget);
        crate::phase_telemetry::add(trigger.telemetry_phase(), Duration::ZERO);
        let main_root = self.main_root().to_path_buf();
        // Nothing the slice does, pacer waits included, runs past this.
        let slice_deadline = started + budget;
        let progress_before = self.auto_cleanup_progress_marker()?;
        let mut combined: Option<crate::AutoCleanupReport> = None;
        let mut failure: Option<BrokerOpError> = None;
        let mut paced_wait = Duration::ZERO;
        let mut pressure_wait = Duration::ZERO;
        let mut lock_yield_wait = Duration::ZERO;
        let mut lock_held = Duration::ZERO;
        let mut lock_wait = Duration::ZERO;
        let mut git_removal_time = Duration::ZERO;
        let mut credited_entries = 0u64;
        let mut charged_entries = 0u64;
        let mut unpaid = Duration::ZERO;
        let mut lock_busy = false;
        let mut host_deleter_busy = false;
        // A refusal left by an earlier deletion gate is not this slice's.
        unattended_pacing::take_deletion_refusal();
        let mut passes = 0usize;
        let mut kept_only_passes = 0usize;
        let mut removal_failures = 0usize;
        let mut examined = 0usize;
        let mut selected = 0usize;
        let mut priority_examined = 0usize;
        let mut priority_removed = 0usize;
        let mut lap_removed = 0usize;
        let mut scan_ms = 0u64;
        let mut selection_ms = 0u64;
        let mut apply_ms = 0u64;
        let mut inventory_unavailable = false;
        let mut probe_ms = 0u64;
        let mut gate_checks = crate::auto_cleanup::AutoCleanupGateChecks::default();
        let mut inventory_wait = None;
        let mut memo_skips = 0usize;
        let mut priority_memo_skips = 0usize;
        let mut db_in_grace = 0usize;
        let mut db_session_open = 0usize;
        let mut priority_db_skips = 0usize;
        let mut memo_hits = crate::auto_cleanup::AutoCleanupMemoHits::default();
        let mut check_timings = crate::auto_cleanup::AutoCleanupCheckTimings::default();
        // Steady only: a pass reached the end of the lap, and some pass moved
        // the lap cursor or judged a checkout.
        let mut lap_completed = false;
        let mut lap_progressed = false;
        // A pre-pass check found load still elevated after its bounded wait:
        // the slice runs throttled, one removal at most.
        let mut throttled = false;
        // A pre-pass check found memory at the warning level after its
        // bounded wait: throttled as for load, with the longer gap.
        let mut memory_warning_throttled = false;
        // The budget left when the slice last reached its pre-pass pressure
        // check; `None` when it never did.
        let mut remaining_at_check: Option<Duration> = None;
        // The pacer's memory and load waits so far in this worker run; the
        // slice reports its own share.
        let pacing_before = unattended_pacing::current_summary(0);
        // When the last pass returned, how long it held the GC lock, and
        // whether Git deleted anything in it.
        let mut last_pass: Option<(Instant, Duration, bool)> = None;
        let pre_selection_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
        let stop = loop {
            let removed_so_far = combined.as_ref().map_or(0, |report| report.removed.len());
            if removed_so_far >= limits.removals {
                break CapacitySliceStop::Cap;
            }
            if kept_only_passes >= limits.kept_only_passes {
                break CapacitySliceStop::KeptOnlyLimit;
            }
            if throttled && removed_so_far >= ARTIFACT_WORKER_LOAD_THROTTLED_REMOVALS {
                break if memory_warning_throttled {
                    CapacitySliceStop::MemoryWarningThrottled
                } else {
                    CapacitySliceStop::LoadThrottled
                };
            }
            // Leave the GC lock free long enough for a waiter's poll, and
            // after a pass that deleted, at least as long as it held the
            // lock, pacer wait included.
            if let Some((ended, held, deleted)) = last_pass {
                let rest = capacity_lock_gap(held, deleted).saturating_sub(ended.elapsed());
                let rest = rest.min(slice_deadline.saturating_duration_since(Instant::now()));
                if !rest.is_zero() {
                    std::thread::sleep(rest);
                    lock_yield_wait += rest;
                }
            }
            let remaining = budget.saturating_sub(started.elapsed());
            if let Some(stop) = capacity_slice_stop_before_pass(remaining, || {
                foreground_gc_lock_waiter(&main_root).is_some()
            }) {
                break stop;
            }
            // No removal starts under memory pressure; load only throttles.
            remaining_at_check = Some(remaining);
            let gate_started = Instant::now();
            let verdict = unattended_pacing::unattended_pressure_check(Some(slice_deadline));
            pressure_wait += gate_started.elapsed();
            match verdict {
                // Memory pressure lasted, whether the pacer's pause budget
                // or the slice's deadline ran out first.
                unattended_pacing::PressureVerdict::MemoryBackoff => {
                    break CapacitySliceStop::MemoryBackoff;
                }
                unattended_pacing::PressureVerdict::LoadThrottled => {
                    throttled = true;
                    if removed_so_far >= ARTIFACT_WORKER_LOAD_THROTTLED_REMOVALS {
                        break if memory_warning_throttled {
                            CapacitySliceStop::MemoryWarningThrottled
                        } else {
                            CapacitySliceStop::LoadThrottled
                        };
                    }
                }
                // Warning-level memory slows removal, it does not stop it.
                unattended_pacing::PressureVerdict::MemoryWarningThrottled => {
                    throttled = true;
                    memory_warning_throttled = true;
                    if removed_so_far >= ARTIFACT_WORKER_LOAD_THROTTLED_REMOVALS {
                        break CapacitySliceStop::MemoryWarningThrottled;
                    }
                }
                unattended_pacing::PressureVerdict::Clear => {}
            }
            let remaining = budget.saturating_sub(started.elapsed());
            if remaining < ARTIFACT_WORKER_CAPACITY_REMOVAL_MIN_SLICE {
                break CapacitySliceStop::Budget;
            }
            crate::auto_cleanup::take_git_removal_time();
            let lap_before = if trigger == CheckoutRemovalTrigger::Steady {
                let position = self.capacity_removal_lap_position()?;
                Some((position.after_session_id, position.high_water_session_id))
            } else {
                None
            };
            // Whether this repository's retirement lane process was alive
            // (it inspects one checkout at a time on the volume) while this
            // pass judged: the overlap of the two lanes' Git reads, measured
            // per pass (counter with the pass's time).
            let lane_live = crate::host_state::resolve_host_state_dir()
                .is_some_and(|(host_dir, _)| self.checkout_retirement_lane_present(&host_dir));
            let pass_started = Instant::now();
            let pass = {
                let _span = crate::phase_telemetry::span("artifact_worker_capacity_removal");
                self.auto_cleanup_for_checkout_capacity(
                    Duration::ZERO,
                    remaining.min(limits.pass_budget),
                    Some(1),
                    true,
                    trigger.selection(),
                )
            };
            let pass_elapsed = pass_started.elapsed();
            if lane_live {
                crate::phase_telemetry::add(
                    "artifact_worker_capacity_removal_pass_while_retirement_lane_live",
                    pass_elapsed,
                );
            }
            let pass_git_removal = crate::auto_cleanup::take_git_removal_time();
            git_removal_time += pass_git_removal;
            let pass = match pass {
                Ok(pass) => pass,
                Err(error) => {
                    lock_held += pass_elapsed;
                    failure = Some(error);
                    break CapacitySliceStop::Failed;
                }
            };
            let pass_ms = u64::try_from(pass_elapsed.as_millis()).unwrap_or(u64::MAX);
            let Some(pass) = pass else {
                lock_wait += pass_elapsed;
                lock_busy = true;
                break CapacitySliceStop::LockBusy;
            };
            // The pass took the GC lock first and released it on return.
            lock_held += pass_elapsed;
            last_pass = Some((
                Instant::now(),
                pass_elapsed,
                !pass.removed.is_empty() || !pass_git_removal.is_zero(),
            ));
            passes += 1;
            crate::phase_telemetry::add("artifact_worker_capacity_removal_pass", Duration::ZERO);
            let pass_lanes = pass.lanes.unwrap_or_default();
            memo_skips += pass_lanes.removal_memo_skips;
            priority_memo_skips += pass_lanes.removal_priority_memo_skips;
            db_in_grace += pass_lanes.removal_db_in_grace;
            db_session_open += pass_lanes.removal_db_session_open;
            priority_db_skips += pass_lanes.removal_priority_db_skips;
            memo_hits.absorb(&pass_lanes.removal_memo_hits);
            check_timings.absorb(&pass_lanes.removal_check_timings);
            // Steady: where the lap stands after this pass.
            let mut lap_ended = false;
            let mut cursor_moved = false;
            if let Some(before) = lap_before {
                let after = self.capacity_removal_lap_position()?;
                lap_ended = !pass_lanes.removal_inventory_unavailable
                    && after.index_complete
                    && after.lap_remaining == 0;
                cursor_moved = before != (after.after_session_id, after.high_water_session_id);
                lap_completed |= lap_ended;
                lap_progressed |= cursor_moved || pass_lanes.removal_examined > 0;
            }
            examined += pass_lanes.removal_examined;
            selected += pass_lanes.removal_selected;
            scan_ms = scan_ms.saturating_add(pass_lanes.removal_scan_ms);
            selection_ms = selection_ms.saturating_add(pass_lanes.removal_elapsed_ms);
            apply_ms =
                apply_ms.saturating_add(pass_ms.saturating_sub(pass_lanes.removal_elapsed_ms));
            inventory_unavailable |= pass_lanes.removal_inventory_unavailable;
            probe_ms = probe_ms.saturating_add(pass_lanes.removal_probe_ms);
            gate_checks.absorb(&pass_lanes.removal_gate_checks);
            if pass_lanes.removal_inventory_wait.is_some() {
                inventory_wait = pass_lanes.removal_inventory_wait;
            }
            let removed_now = pass.removed.len();
            priority_examined += pass_lanes.removal_priority_examined;
            // A pass selects one checkout at most: a removal belongs to the
            // lane that selected it.
            if pass_lanes.removal_priority_selected > 0 {
                priority_removed += removed_now;
            } else {
                lap_removed += removed_now;
            }
            // A pass that selected a checkout and removed nothing: it was kept
            // or deferred at the last step.
            if removed_now == 0 && pass_lanes.removal_selected > 0 {
                kept_only_passes += 1;
            }
            let removed_ids = pass
                .removed
                .iter()
                .flat_map(|checkout| checkout.sessions.iter().copied())
                .collect::<Vec<_>>();
            if !removed_ids.is_empty()
                && let Err(error) = self
                    .store()
                    .complete_checkout_cleanup_requests_after_removal(&removed_ids, now_ms())
            {
                failure = Some(error.into());
            }
            // Throttle: no lock is held here. Wait out what Git just deleted,
            // at the configured rate, under the same memory back-off and
            // load throttle, before the next removal. The bucket measures
            // from when Git began deleting, so only Git's own removal time
            // is credited.
            let mut entries = crate::auto_cleanup::estimated_removed_entries(&main_root, &pass);
            if !pass_git_removal.is_zero() {
                // Git spent time deleting a checkout it then failed to
                // remove: what it deleted is paid for like a removal.
                let failed_entries =
                    crate::auto_cleanup::estimated_failed_removal_entries(&main_root, &pass);
                if failed_entries > 0 {
                    removal_failures += 1;
                    entries = entries.saturating_add(failed_entries);
                }
            }
            let paced_started = Instant::now();
            let charge = unattended_pacing::charge_bulk_unattended_removal(
                entries,
                pass_git_removal,
                Some(slice_deadline),
            );
            paced_wait += paced_started.elapsed();
            // The removal and its charge are done: the machine's deleter slot
            // goes back before the lock gap and the next pass's judging.
            unattended_pacing::release_host_deleter_slot();
            credited_entries = credited_entries.saturating_add(charge.credited);
            charged_entries = charged_entries.saturating_add(charge.charged);
            combined = Some(match combined.take() {
                None => pass,
                Some(mut so_far) => {
                    so_far.removed.extend(pass.removed);
                    so_far.kept.extend(pass.kept);
                    so_far.deferred = pass.deferred;
                    so_far.lanes = pass.lanes;
                    so_far
                }
            });
            if failure.is_some() {
                break CapacitySliceStop::Failed;
            }
            // Apply put its removal off at the last step: another
            // repository's worker kept the deleter slot through the bounded
            // wait (the slice ends with a short retry, the group is judged
            // again first), or memory pressure rose (the hard stop).
            match unattended_pacing::take_deletion_refusal() {
                Some(unattended_pacing::DeletionGate::HostDeleterBusy) => {
                    host_deleter_busy = true;
                    break CapacitySliceStop::HostDeleterBusy;
                }
                Some(unattended_pacing::DeletionGate::MemoryBackoff) => {
                    break CapacitySliceStop::MemoryBackoff;
                }
                Some(unattended_pacing::DeletionGate::Proceed) | None => {}
            }
            if charge.memory_backoff {
                break CapacitySliceStop::MemoryBackoff;
            }
            if !charge.unpaid.is_zero() {
                unpaid = charge.unpaid;
                break CapacitySliceStop::SliceDeadline;
            }
            if removal_failures >= ARTIFACT_WORKER_CAPACITY_REMOVAL_FAILURES {
                break CapacitySliceStop::RemovalFailures;
            }
            // A pass that selected a checkout apply then kept (an open file,
            // an artifact-use marker, a failed removal) did not judge the
            // rest: the selected group is remembered or behind the cursor, so
            // the next pass moves on instead of ending the slice on it. A
            // kept checkout costs none of the removal allowance, but such
            // passes are bounded by `kept_only_passes`.
            // A steady pass that selected nothing but moved the lap on is
            // progress, not an empty slice: the slice goes on (within its
            // budget, the lock gap, the foreground yield and the pacer, all
            // checked again before the next pass) until the lap ends.
            if removed_now == 0 && pass_lanes.removal_selected == 0 {
                if lap_before.is_none() {
                    break CapacitySliceStop::NothingSelected;
                }
                if let Some(stop) =
                    steady_pass_continues(lap_ended, cursor_moved, pass_lanes.removal_examined)
                {
                    break stop;
                }
            }
        };
        // Whatever exit the loop took, the slot is not held past it.
        unattended_pacing::release_host_deleter_slot();
        let yielded = stop == CapacitySliceStop::YieldedToForeground;
        // Which pressure the slice saw and how long it waited for each,
        // gates and removal charges together; and its share of the host
        // deleter slot.
        let pacing_after = unattended_pacing::current_summary(0);
        let (memory_wait_ms, load_wait_ms, memory_warning_wait_ms) =
            match (&pacing_before, &pacing_after) {
                (Some(before), Some(after)) => (
                    after.memory_pause_ms.saturating_sub(before.memory_pause_ms),
                    after.load_pause_ms.saturating_sub(before.load_pause_ms),
                    after
                        .memory_warning_pause_ms
                        .saturating_sub(before.memory_warning_pause_ms),
                ),
                _ => (0, 0, 0),
            };
        let host_slot_busy = match (&pacing_before, &pacing_after) {
            (Some(before), Some(after)) => {
                after.host_slot_busy.saturating_sub(before.host_slot_busy)
            }
            _ => 0,
        };
        let (host_slot_wait_ms, host_slot_held_ms, host_slot_deleting_ms) =
            match (&pacing_before, &pacing_after) {
                (Some(before), Some(after)) => (
                    after
                        .host_lock_wait_ms
                        .saturating_sub(before.host_lock_wait_ms),
                    after
                        .host_slot_held_ms
                        .saturating_sub(before.host_slot_held_ms),
                    after
                        .host_slot_deleting_ms
                        .saturating_sub(before.host_slot_deleting_ms),
                ),
                _ => (0, 0, 0),
            };
        let pressure = SlicePressure {
            memory: stop == CapacitySliceStop::MemoryBackoff
                || memory_wait_ms > 0
                || memory_warning_throttled
                || memory_warning_wait_ms > 0,
            load: (throttled && !memory_warning_throttled) || load_wait_ms > 0,
        };
        crate::phase_telemetry::add(
            "artifact_worker_capacity_removal_memory_wait",
            Duration::from_millis(memory_wait_ms),
        );
        crate::phase_telemetry::add(
            "artifact_worker_capacity_removal_load_wait",
            Duration::from_millis(load_wait_ms),
        );
        crate::phase_telemetry::add(
            "artifact_worker_capacity_removal_memory_warning_wait",
            Duration::from_millis(memory_warning_wait_ms),
        );
        if memory_warning_throttled {
            crate::phase_telemetry::add(
                "artifact_worker_capacity_removal_memory_warning_throttled",
                Duration::ZERO,
            );
        }
        if throttled {
            crate::phase_telemetry::add(
                "artifact_worker_capacity_removal_throttled",
                Duration::ZERO,
            );
        }
        crate::phase_telemetry::add("artifact_worker_capacity_removal_paced", paced_wait);
        crate::phase_telemetry::add(
            "artifact_worker_capacity_removal_pressure_wait",
            pressure_wait,
        );
        crate::phase_telemetry::add(
            "artifact_worker_capacity_removal_lock_yield",
            lock_yield_wait,
        );
        crate::phase_telemetry::add("artifact_worker_capacity_removal_lock_held", lock_held);
        crate::phase_telemetry::add("artifact_worker_capacity_removal_lock_wait", lock_wait);
        crate::phase_telemetry::add(
            "artifact_worker_capacity_removal_host_slot_wait",
            Duration::from_millis(host_slot_wait_ms),
        );
        crate::phase_telemetry::add(
            "artifact_worker_capacity_removal_host_slot_held",
            Duration::from_millis(host_slot_held_ms),
        );
        crate::phase_telemetry::add(
            "artifact_worker_capacity_removal_judge_permit_wait",
            judge_permit_wait,
        );
        crate::phase_telemetry::add(
            "artifact_worker_capacity_removal_git_removal",
            git_removal_time,
        );
        crate::phase_telemetry::add(stop.telemetry_phase(), Duration::ZERO);
        if lock_busy {
            crate::phase_telemetry::add(
                "artifact_worker_capacity_removal_lock_busy",
                Duration::ZERO,
            );
        }
        let removed = combined.as_ref().map_or(0, |report| report.removed.len());
        let position = self.capacity_removal_lap_position()?;
        // A selection is progress too: its group is now remembered or behind
        // the cursor, so the next slice judges others.
        let progressed = self.auto_cleanup_progress_marker()? != progress_before || selected > 0;
        let lap_unfinished =
            inventory_unavailable || !position.index_complete || position.lap_remaining > 0;
        // Nothing removable: wait before pressure alone runs another slice.
        // The lock busy (or yielded to a foreground waiter), or a lap that
        // moved but did not end: a short wait, so the rest of the lap is
        // judged soon without broker opens respawning the worker into the
        // same held lock.
        // Another repository's worker keeping the host deleter slot is a
        // held lock too: a short retry, no idle streak.
        let lock_contended = lock_busy || yielded || host_deleter_busy;
        let selection_ran = capacity_slice_selection_ran(passes, lock_contended);
        // A slice that pressure kept from running any pass judged nothing:
        // it is not an idle lap and not an out-of-time slice.
        // A bounded memory-warning wait that left too little budget blocks
        // like a load wait: a short retry, never the critical back-off.
        let blocked_by = capacity_slice_blocked_by_pressure(
            removed,
            selection_ran,
            stop,
            remaining_at_check,
            SlicePressure {
                load: pressure.load || memory_warning_throttled || memory_warning_wait_ms > 0,
                ..pressure
            },
        );
        let mut idle_streak = 0u32;
        // Steady: whether the slice ended the lap (or moved nothing); only
        // then does the idle streak set its retry.
        let lap_idle = steady_slice_lap_idle(lap_completed, lap_progressed);
        // The lap-based retry before the stop's own floor, and the retry.
        let (lap_retry_ms, retry_ms) = match trigger {
            CheckoutRemovalTrigger::Pressure => {
                let mut retry_ms = capacity_removal_retry_ms(
                    removed,
                    lock_contended,
                    lap_unfinished,
                    progressed,
                    selection_ran,
                );
                // Consecutive slices that never reached selection back off
                // (1, 2, 4, 8, then 10 minutes); any slice that reaches
                // selection resets it.
                let streak = self
                    .artifact_sweep_meta_get(
                        ARTIFACT_WORKER_CAPACITY_REMOVAL_OUT_OF_TIME_STREAK_KEY,
                    )?
                    .and_then(|value| value.parse::<u32>().ok())
                    .unwrap_or(0);
                if let Some(blocked_by) = blocked_by {
                    // Pressure, not time, kept it from selection: the streak
                    // neither grows nor resets.
                    retry_ms = Some(pressure_blocked_retry_ms(blocked_by));
                } else if stop != CapacitySliceStop::MemoryBackoff
                    && slice_made_no_progress(
                        removed,
                        selection_ran,
                        inventory_unavailable,
                        progressed,
                    )
                {
                    let streak = streak.saturating_add(1);
                    retry_ms = Some(out_of_time_retry_ms(streak));
                    self.artifact_sweep_meta_set(
                        ARTIFACT_WORKER_CAPACITY_REMOVAL_OUT_OF_TIME_STREAK_KEY,
                        &streak.to_string(),
                    )?;
                } else if streak != 0 {
                    self.artifact_sweep_meta_set(
                        ARTIFACT_WORKER_CAPACITY_REMOVAL_OUT_OF_TIME_STREAK_KEY,
                        "",
                    )?;
                }
                (
                    retry_ms,
                    capacity_stop_retry_ms(stop, retry_ms, removed, kept_only_passes, unpaid),
                )
            }
            CheckoutRemovalTrigger::Steady => {
                // Removing nothing, for whatever reason short of a held
                // lock, lengthens the wait (5, 10, 20, then 30 minutes); a
                // removal resets it.
                let previous = self
                    .artifact_sweep_meta_get(ARTIFACT_WORKER_STEADY_REMOVAL_IDLE_STREAK_KEY)?
                    .and_then(|value| value.parse::<u32>().ok())
                    .unwrap_or(0);
                // Only a lap that ended (or could not move) with nothing
                // removed counts toward the idle back-off; an unfinished lap
                // that moved is judged on a minute later.
                idle_streak = if removed > 0 {
                    0
                } else if lock_contended || !lap_idle || blocked_by.is_some() {
                    previous
                } else {
                    previous.saturating_add(1)
                };
                if idle_streak != previous {
                    self.artifact_sweep_meta_set(
                        ARTIFACT_WORKER_STEADY_REMOVAL_IDLE_STREAK_KEY,
                        &idle_streak.to_string(),
                    )?;
                }
                let base = match blocked_by {
                    Some(blocked_by) => pressure_blocked_retry_ms(blocked_by),
                    None => steady_removal_retry_ms(
                        removed,
                        lock_contended,
                        lap_idle,
                        idle_streak.max(1),
                    ),
                };
                let retry =
                    capacity_stop_retry_ms(stop, Some(base), removed, kept_only_passes, unpaid);
                // A wait a stop forced is not shortened by a new landing.
                let hard = lock_contended
                    || matches!(
                        stop,
                        CapacitySliceStop::MemoryBackoff
                            | CapacitySliceStop::MemoryWarningThrottled
                            | CapacitySliceStop::RemovalFailures
                            | CapacitySliceStop::Failed
                            | CapacitySliceStop::SliceDeadline
                    );
                let hard_retry_after = retry
                    .filter(|_| hard)
                    .map(|wait| now_ms().saturating_add(wait).to_string())
                    .unwrap_or_default();
                self.artifact_sweep_meta_set(
                    ARTIFACT_WORKER_STEADY_REMOVAL_HARD_RETRY_AFTER_KEY,
                    &hard_retry_after,
                )?;
                (Some(base), retry)
            }
        };
        // How much the load throttle lengthened the wait (a pressure slice
        // that removed would otherwise run again at once).
        let throttle_gap_ms = if matches!(
            stop,
            CapacitySliceStop::LoadThrottled | CapacitySliceStop::MemoryWarningThrottled
        ) {
            u64::try_from(
                retry_ms
                    .unwrap_or(0)
                    .saturating_sub(lap_retry_ms.unwrap_or(0))
                    .max(0),
            )
            .unwrap_or(0)
        } else {
            0
        };
        let retry_after_ms = retry_ms.map(|wait| now_ms().saturating_add(wait));
        self.artifact_sweep_meta_set(
            match trigger {
                CheckoutRemovalTrigger::Pressure => {
                    ARTIFACT_WORKER_CAPACITY_REMOVAL_RETRY_AFTER_KEY
                }
                CheckoutRemovalTrigger::Steady => ARTIFACT_WORKER_STEADY_REMOVAL_RETRY_AFTER_KEY,
            },
            &retry_after_ms.map(|at| at.to_string()).unwrap_or_default(),
        )?;
        crate::phase_telemetry::value(
            "artifact_worker_capacity_removal_retry",
            Duration::from_millis(retry_ms.map_or(0, |wait| u64::try_from(wait).unwrap_or(0))),
        );
        // The worker run so far: its slices, removals, and how much of its
        // wall time went on Git deleting versus waiting, so back-to-back
        // slices and runs can be read from the slice record and the run's
        // metrics row (slices: `_slice` count; removals:
        // `artifact_worker_capacity_removed` count; deleting: `_git_removal`;
        // waiting: `_waiting`; the throttle gap: `_throttle_gap`).
        let slice_waiting = paced_wait
            .saturating_add(pressure_wait)
            .saturating_add(lock_yield_wait)
            .saturating_add(lock_wait);
        let run = tally_worker_run_slice(worker_started, removed, git_removal_time, slice_waiting);
        let run_elapsed = worker_started.elapsed();
        crate::phase_telemetry::add("artifact_worker_capacity_removal_slice", Duration::ZERO);
        crate::phase_telemetry::add("artifact_worker_capacity_removal_waiting", slice_waiting);
        if throttle_gap_ms > 0 {
            crate::phase_telemetry::add(
                "artifact_worker_capacity_removal_throttle_gap",
                Duration::from_millis(throttle_gap_ms),
            );
        }
        for _ in 0..removed.min(4096) {
            crate::phase_telemetry::add("artifact_worker_capacity_removed", Duration::ZERO);
        }
        let lap_examined = examined.saturating_sub(priority_examined);
        for (phase, count) in [
            (
                "artifact_worker_capacity_removal_priority_examined",
                priority_examined,
            ),
            (
                "artifact_worker_capacity_removal_priority_removed",
                priority_removed,
            ),
            (
                "artifact_worker_capacity_removal_lap_examined",
                lap_examined,
            ),
            ("artifact_worker_capacity_removal_lap_removed", lap_removed),
            (
                "artifact_worker_capacity_removal_priority_memo_skips",
                priority_memo_skips,
            ),
            ("artifact_worker_capacity_removal_memo_skips", memo_skips),
            (
                "artifact_worker_capacity_removal_lap_completed",
                usize::from(lap_completed),
            ),
        ] {
            for _ in 0..count.min(4096) {
                crate::phase_telemetry::add(phase, Duration::ZERO);
            }
        }
        let outcome = if removed > 0 {
            "removed"
        } else if lock_contended {
            "lock_busy"
        } else if blocked_by.is_some() {
            "pressure_before_selection"
        } else if !selection_ran {
            "out_of_time_before_selection"
        } else if inventory_unavailable {
            "inventory_unavailable"
        } else if lap_unfinished {
            "lap_unfinished"
        } else {
            "nothing_removable"
        };
        let telemetry_outcome = match outcome {
            "removed" => "artifact_worker_capacity_removal_outcome_removed",
            "lock_busy" => "artifact_worker_capacity_removal_outcome_lock_busy",
            "inventory_unavailable" => {
                "artifact_worker_capacity_removal_outcome_inventory_unavailable"
            }
            "lap_unfinished" => "artifact_worker_capacity_removal_outcome_lap_unfinished",
            "out_of_time_before_selection" => {
                "artifact_worker_capacity_removal_outcome_out_of_time_before_selection"
            }
            "pressure_before_selection" => {
                "artifact_worker_capacity_removal_outcome_pressure_before_selection"
            }
            _ => "artifact_worker_capacity_removal_outcome_nothing_removable",
        };
        crate::phase_telemetry::add(telemetry_outcome, Duration::ZERO);
        crate::phase_telemetry::add(
            "artifact_worker_capacity_removal_scan",
            Duration::from_millis(scan_ms),
        );
        crate::phase_telemetry::add(
            "artifact_worker_capacity_removal_selection",
            Duration::from_millis(selection_ms),
        );
        crate::phase_telemetry::add(
            "artifact_worker_capacity_removal_apply",
            Duration::from_millis(apply_ms),
        );
        crate::phase_telemetry::value(
            "artifact_worker_capacity_removal_cache_lane_reserved",
            limits.cache_lane_reserved,
        );
        let duration_ms =
            |duration: Duration| u64::try_from(duration.as_millis()).unwrap_or(u64::MAX);
        let mut slice = crate::auto_cleanup::CapacityRemovalSlice::from_report(combined.as_ref());
        slice.evaluated_at_ms = now_ms();
        slice.trigger = trigger.as_str().to_string();
        slice.priority_examined = priority_examined;
        slice.priority_removed = priority_removed;
        slice.lap_examined = lap_examined;
        slice.lap_removed = lap_removed;
        // The streak only sets the retry of a slice that ended the lap (or
        // moved nothing); while the lap is unfinished and moving the next
        // slice is due a minute later whatever it says.
        slice.empty_laps = idle_streak;
        slice.idle_streak = if trigger == CheckoutRemovalTrigger::Steady && !lap_idle {
            0
        } else {
            idle_streak
        };
        slice.lap_completed = lap_completed;
        slice.priority_memo_skips = priority_memo_skips;
        slice.memo_skips = memo_skips;
        slice.db_in_grace = db_in_grace;
        slice.db_session_open = db_session_open;
        slice.priority_db_skips = priority_db_skips;
        slice.memo_hits = memo_hits;
        slice.check_timings = check_timings;
        slice.continued = continuation;
        let judged = u64::try_from(
            examined
                .saturating_add(db_in_grace)
                .saturating_add(db_session_open),
        )
        .unwrap_or(u64::MAX);
        slice.groups_judged_per_min = judged
            .saturating_mul(60_000)
            .checked_div(selection_ms)
            .unwrap_or(0);
        slice.outcome = outcome.to_string();
        slice.stop_reason = Some(stop.as_str().to_string());
        slice.removal_cap = limits.removals;
        slice.pass_budget_ms = duration_ms(limits.pass_budget);
        slice.examined = examined;
        slice.selected = selected;
        slice.index_complete = position.index_complete;
        slice.lap_remaining = position.lap_remaining;
        slice.cursor_after_session_id = position.after_session_id;
        slice.cursor_high_water_session_id = position.high_water_session_id;
        slice.passes = passes;
        slice.kept_only_passes = kept_only_passes;
        slice.removal_failures = removal_failures;
        slice.budget_ms = duration_ms(budget);
        slice.scan_ms = scan_ms;
        slice.selection_ms = selection_ms;
        slice.apply_ms = apply_ms;
        slice.git_removal_ms = duration_ms(git_removal_time);
        slice.paced_ms = duration_ms(paced_wait);
        slice.pressure_wait_ms = duration_ms(pressure_wait);
        slice.memory_wait_ms = memory_wait_ms;
        slice.load_wait_ms = load_wait_ms;
        slice.pressure_seen = pressure.as_str().map(str::to_string);
        slice.throttled = throttled;
        slice.throttle_gap_ms = throttle_gap_ms;
        slice.run_slices = run.slices;
        slice.run_removed = run.removed;
        slice.run_elapsed_ms = duration_ms(run_elapsed);
        slice.run_deleting_ms = duration_ms(run.deleting);
        slice.run_waiting_ms = duration_ms(run.waiting);
        slice.run_deleting_pct = percent_of(run.deleting, run_elapsed);
        slice.run_waiting_pct = percent_of(run.waiting, run_elapsed);
        slice.lock_yield_ms = duration_ms(lock_yield_wait);
        slice.lock_held_ms = duration_ms(lock_held);
        slice.lock_wait_ms = duration_ms(lock_wait);
        slice.host_slot_wait_ms = host_slot_wait_ms;
        slice.host_slot_held_ms = host_slot_held_ms;
        slice.host_slot_deleting_ms = host_slot_deleting_ms;
        slice.host_slot_busy = host_slot_busy;
        slice.judge_permit_wait_ms = duration_ms(judge_permit_wait);
        slice.pacer_credited_entries = credited_entries;
        slice.pacer_charged_entries = charged_entries;
        slice.pacer_unpaid_ms = duration_ms(unpaid);
        slice.cache_lane_reserved_ms = duration_ms(limits.cache_lane_reserved);
        slice.elapsed_ms = duration_ms(started.elapsed());
        slice.retry_after_ms = retry_after_ms;
        slice.retry_in_ms = retry_ms;
        slice.count_ms = count_ms;
        slice.pre_selection_ms = pre_selection_ms;
        slice.probe_ms = probe_ms;
        slice.gate_checks = gate_checks;
        slice.waiting_on = inventory_wait.map(|wait| wait.as_str().to_string());
        slice.index_after_session_id = position.index_after_session_id;
        slice.index_high_water_session_id = position.index_high_water_session_id;
        if outcome == "out_of_time_before_selection" {
            // Name what used the budget: the checkout count, or the other
            // checks before selection (retry gate, policy, progress marker).
            slice.budget_consumed_by = Some(
                if count_ms.saturating_mul(2) >= pre_selection_ms {
                    "checkout_count"
                } else {
                    "pre_selection"
                }
                .to_string(),
            );
        }
        self.record_capacity_removal_slice(&slice)?;
        self.write_artifact_sweep_worker_status(&format!(
            "capacity_removal removed={removed} kept={} deferred={} examined={examined} lock_busy={lock_busy} paced_ms={} elapsed_ms={} outcome={outcome} stop={} trigger={} passes={passes} lap_completed={lap_completed} pressure={} throttled={throttled} throttle_gap_ms={throttle_gap_ms} run_slices={} run_removed={} run_deleting_pct={} run_waiting_pct={}",
            slice.kept,
            slice.deferred,
            slice.paced_ms,
            slice.elapsed_ms,
            stop.as_str(),
            trigger.as_str(),
            pressure.as_str().unwrap_or("none"),
            slice.run_slices,
            slice.run_removed,
            slice.run_deleting_pct,
            slice.run_waiting_pct
        ))?;
        let summary = CapacitySliceSummary {
            trigger,
            stop,
            lap_unfinished,
            inventory_unavailable,
            selection_ran: passes > 0,
            blocked: blocked_by.is_some(),
        };
        match failure {
            Some(error) => Err(error),
            None => Ok((combined, Some(summary))),
        }
    }

    fn run_cleanup_after_cache_lane(
        &mut self,
        cache_lane_result: Result<(), BrokerOpError>,
        cleanup_lane: impl FnOnce(&mut Self) -> Result<(), BrokerOpError>,
    ) -> Result<(), BrokerOpError> {
        match cache_lane_result {
            Ok(()) => {}
            Err(error) if matches!(error, BrokerOpError::Store(_)) => return Err(error),
            Err(error) => {
                self.defer_artifact_sweep_worker(&format!("cache_lane_failed: {error}"))?
            }
        }
        cleanup_lane(self)
    }

    /// One retirement pass under the GC lock, which it waits for at most
    /// [`SESSION_RETIREMENT_GC_LOCK_WAIT`]. `None` when it did not run;
    /// `yielded` is then set when a foreground command announced it waits
    /// for the lock: the pass never takes the lock ahead of such a waiter,
    /// which would make it refuse after `GC_LOCK_FOREGROUND_WAIT`.
    fn session_retirement_recovery_pass(
        &mut self,
        request_generation: i64,
        deadline: Instant,
        yielded: &mut bool,
    ) -> Result<Option<(crate::AutoCleanupReport, GcLock)>, BrokerOpError> {
        let root = self.main_root().to_path_buf();
        let lock_started = Instant::now();
        let lock_deadline = deadline.min(lock_started + SESSION_RETIREMENT_GC_LOCK_WAIT);
        let lock = loop {
            if foreground_gc_lock_waiter(&root).is_some() {
                crate::phase_telemetry::add(
                    "session_retirement_gc_lock_yielded_to_foreground",
                    Duration::ZERO,
                );
                *yielded = true;
                break None;
            }
            if let Ok(lock) = GcLock::acquire(&root) {
                break Some(lock);
            }
            let now = Instant::now();
            if now >= lock_deadline {
                break None;
            }
            std::thread::sleep(SESSION_RETIREMENT_GC_LOCK_POLL.min(lock_deadline - now));
        };
        crate::phase_telemetry::add("session_retirement_gc_lock_wait", lock_started.elapsed());
        let Some(_lock) = lock else {
            if !*yielded {
                crate::phase_telemetry::add("session_retirement_gc_lock_busy", Duration::ZERO);
            }
            return Ok(None);
        };
        let (requested, completed) = self.session_retirement_request_state()?;
        if requested != request_generation || completed >= request_generation {
            return Ok(None);
        }
        self.retire_abandoned_sessions_for_recovery(Some(deadline))
            .map(|report| Some((report, _lock)))
    }

    fn run_session_retirement_recovery_worker_loop(
        &mut self,
        request_generation: i64,
        max_passes: Option<usize>,
        max_duration: Option<Duration>,
    ) -> Result<(), BrokerOpError> {
        let started_at = Instant::now();
        let mut passes = 0usize;
        let mut aggregate = crate::AutoCleanupReport::default();
        let mut has_unresolved_retirement_reasons = false;
        let mut continuation_reason = None;
        loop {
            let remaining = max_duration.map(|limit| limit.saturating_sub(started_at.elapsed()));
            if remaining.is_some_and(|remaining| remaining.is_zero()) {
                if let Some(reason) = continuation_reason.take() {
                    aggregate.deferred = aggregate.deferred.saturating_add(1);
                    aggregate.retirement_deferred_reasons.push(reason);
                }
                self.record_auto_cleanup_report(&aggregate)?;
                self.defer_session_retirement_request(
                    request_generation,
                    &format!("session_retirement_time_limit passes={passes}"),
                )?;
                return Ok(());
            }
            if max_passes.is_some_and(|limit| passes >= limit) {
                if let Some(reason) = continuation_reason.take() {
                    aggregate.deferred = aggregate.deferred.saturating_add(1);
                    aggregate.retirement_deferred_reasons.push(reason);
                }
                self.record_auto_cleanup_report(&aggregate)?;
                self.defer_session_retirement_request(
                    request_generation,
                    &format!("session_retirement_pass_limit passes={passes}"),
                )?;
                return Ok(());
            }
            // A retirement pass takes the GC lock too: let a waiting
            // foreground command (`start` at the checkout limit, `gc apply`)
            // have it first, and give up the rest of this tranche when it is
            // still waiting.
            let root = self.main_root().to_path_buf();
            let waited = wait_out_foreground_gc_lock_waiter(
                &root,
                remaining
                    .unwrap_or(GC_LOCK_FOREGROUND_WAIT)
                    .min(GC_LOCK_FOREGROUND_WAIT),
                "session_retirement_yielded_to_foreground",
            );
            if !waited.is_zero() && foreground_gc_lock_waiter(&root).is_some() {
                if let Some(reason) = continuation_reason.take() {
                    aggregate.deferred = aggregate.deferred.saturating_add(1);
                    aggregate.retirement_deferred_reasons.push(reason);
                }
                self.record_auto_cleanup_report(&aggregate)?;
                self.defer_session_retirement_request(
                    request_generation,
                    &format!("session_retirement_yielded_to_foreground passes={passes}"),
                )?;
                return Ok(());
            }
            let remaining = remaining.map(|remaining| remaining.saturating_sub(waited));
            // Critical memory pressure stops the run between passes,
            // resumably; a memory warning and load only slow it (the pacer's
            // bounded wait).
            if passes > 0
                && unattended_pacing::unattended_pressure_check(
                    remaining.map(|remaining| Instant::now() + remaining),
                ) == unattended_pacing::PressureVerdict::MemoryBackoff
            {
                crate::phase_telemetry::add("session_retirement_memory_backoff", Duration::ZERO);
                if let Some(reason) = continuation_reason.take() {
                    aggregate.deferred = aggregate.deferred.saturating_add(1);
                    aggregate.retirement_deferred_reasons.push(reason);
                }
                self.record_auto_cleanup_report(&aggregate)?;
                self.defer_session_retirement_request(
                    request_generation,
                    &format!("session_retirement_memory_backoff passes={passes}"),
                )?;
                return Ok(());
            }
            passes = passes.saturating_add(1);
            let pass_budget = remaining
                .map(|remaining| remaining.min(SESSION_RETIREMENT_WORKER_PASS_BUDGET))
                .unwrap_or(SESSION_RETIREMENT_WORKER_PASS_BUDGET);
            let deadline = Instant::now() + pass_budget;
            let mut yielded = false;
            let pass =
                self.session_retirement_recovery_pass(request_generation, deadline, &mut yielded)?;
            let (report, pass_lock) = match pass {
                Some(pass) => pass,
                None => {
                    let (requested, completed) = self.session_retirement_request_state()?;
                    if requested == request_generation && completed < request_generation {
                        if let Some(reason) = continuation_reason.take() {
                            aggregate.deferred = aggregate.deferred.saturating_add(1);
                            aggregate.retirement_deferred_reasons.push(reason);
                        }
                        self.record_auto_cleanup_report(&aggregate)?;
                        if yielded {
                            // As the yield before the pass: the waiter is a
                            // foreground command, the request waits for it.
                            self.defer_session_retirement_request(
                                request_generation,
                                &format!(
                                    "session_retirement_yielded_to_foreground passes={passes}"
                                ),
                            )?;
                        } else {
                            self.defer_session_retirement_request_for(
                                request_generation,
                                "session_retirement_lock_busy",
                                SESSION_RETIREMENT_LOCK_BUSY_RETRY_MS,
                            )?;
                        }
                    }
                    return Ok(());
                }
            };
            let process_table_denied =
                crate::stale_session_policy::last_pass_process_table_denied();
            // Sessions whose verdict did not need the process listing were
            // judged anyway: a closed or landed session, or a keep for any
            // other reason. Only the holder checks were deferred.
            let judged_without_listing = report.sessions_retired > 0
                || report.landed_sessions_examined > 0
                || report.abandonment_sessions_closed > 0
                || report
                    .abandonment_sessions_kept
                    .values()
                    .any(|count| *count > 0);
            if process_table_denied && judged_without_listing {
                // Keep going: the next pass judges the sessions after these.
                // Only the sessions kept as `holder_process_table_denied`
                // wait for a worker that can list processes.
                crate::phase_telemetry::add(
                    "session_retirement_continued_process_table_denied",
                    Duration::ZERO,
                );
            }
            if process_table_denied && !judged_without_listing {
                // This worker inherited a sandboxed caller's sandbox and
                // cannot list processes, and this pass judged nothing else:
                // another pass would only defer every session again. Stop
                // the lane with the request pending (the refusal is recorded
                // for `broker status`), so the next worker, started by a
                // command that can list processes or by the managed sweep,
                // judges them.
                crate::phase_telemetry::add(
                    "session_retirement_stopped_process_table_denied",
                    Duration::ZERO,
                );
                aggregate.absorb_landed_report(&report);
                self.record_auto_cleanup_report(&aggregate)?;
                self.defer_session_retirement_request_for(
                    request_generation,
                    "session_retirement_process_table_denied",
                    SESSION_RETIREMENT_LOCK_BUSY_RETRY_MS,
                )?;
                drop(pass_lock);
                return Ok(());
            }
            aggregate.enabled = report.enabled;
            aggregate.config_error = report.config_error.clone();
            aggregate.evaluated_at_ms = report.evaluated_at_ms;
            aggregate.sessions_retired = aggregate
                .sessions_retired
                .saturating_add(report.sessions_retired);
            aggregate.absorb_landed_report(&report);
            let pagination_reasons = report
                .retirement_deferred_reasons
                .iter()
                .filter(|reason| {
                    matches!(
                        reason,
                        SessionRetirementDeferredReason::MoreSessionsRemain { .. }
                    )
                })
                .count();
            aggregate.deferred = aggregate
                .deferred
                .saturating_add(report.deferred.saturating_sub(pagination_reasons));
            // A pass that ran out of time after judging or closing sessions
            // continues in the next pass of this run, as a paged lap does;
            // it used to end the run and wait for the next request, so each
            // run judged one pass's worth of sessions.
            let deadline_after_progress = (report.landed_sessions_examined > 0
                || report.sessions_retired > 0
                || report.abandonment_sessions_examined > 0)
                && report.retirement_deferred_reasons.iter().any(|reason| {
                    matches!(
                        reason,
                        SessionRetirementDeferredReason::DeadlineExceeded { .. }
                    )
                });
            if deadline_after_progress {
                crate::phase_telemetry::add(
                    "session_retirement_continued_after_deadline",
                    Duration::ZERO,
                );
            }
            let has_more_sessions = deadline_after_progress
                || report.retirement_deferred_reasons.iter().any(|reason| {
                    matches!(
                        reason,
                        SessionRetirementDeferredReason::MoreSessionsRemain { .. }
                    )
                });
            continuation_reason = report
                .retirement_deferred_reasons
                .iter()
                .find(|reason| {
                    matches!(
                        reason,
                        SessionRetirementDeferredReason::MoreSessionsRemain { .. }
                    )
                })
                .cloned();
            has_unresolved_retirement_reasons |=
                report.retirement_deferred_reasons.iter().any(|reason| {
                    !matches!(
                        reason,
                        SessionRetirementDeferredReason::MoreSessionsRemain { .. }
                    )
                });
            aggregate.retirement_deferred_reasons.extend(
                report
                    .retirement_deferred_reasons
                    .into_iter()
                    .filter(|reason| {
                        !matches!(
                            reason,
                            SessionRetirementDeferredReason::MoreSessionsRemain { .. }
                        )
                    }),
            );
            if has_more_sessions {
                drop(pass_lock);
                continue;
            }
            self.record_auto_cleanup_report(&aggregate)?;
            if !has_unresolved_retirement_reasons {
                self.complete_session_retirement_request(request_generation)?;
                self.write_artifact_sweep_worker_status(&format!(
                    "session_retirement_complete passes={passes} retired={}",
                    aggregate.sessions_retired
                ))?;
            } else {
                self.defer_session_retirement_request(
                    request_generation,
                    &format!("session_retirement_deferred passes={passes}"),
                )?;
            }
            drop(pass_lock);
            return Ok(());
        }
    }

    fn run_session_retirement_recovery_worker_loop_isolated(
        &mut self,
        request_generation: i64,
        max_passes: Option<usize>,
        max_duration: Option<Duration>,
    ) -> Result<(), BrokerOpError> {
        match self.run_session_retirement_recovery_worker_loop(
            request_generation,
            max_passes,
            max_duration,
        ) {
            Ok(()) => Ok(()),
            Err(error) if Self::is_session_retirement_state_unavailable(&error) => {
                self.note_session_retirement_state_unavailable(&error);
                Ok(())
            }
            Err(error) => Err(error),
        }
    }

    /// The request and completed generation are read and updated while holding
    /// the same GC lock as the existing auto-cleanup plan/apply operation.
    /// No operator journal or cache request can enter this path.
    fn auto_checkout_cleanup_recovery_pass(
        &mut self,
        request_generation: i64,
        deadline: Instant,
    ) -> Result<Option<(crate::auto_cleanup::AutoCleanupReport, bool)>, BrokerOpError> {
        let root = self.main_root().to_path_buf();
        let Ok(_lock) = GcLock::acquire(&root) else {
            return Ok(None);
        };
        let requested = self
            .artifact_sweep_meta_get(AUTO_CHECKOUT_CLEANUP_REQUESTED_KEY)?
            .and_then(|value| value.parse::<i64>().ok())
            .unwrap_or(0);
        let completed = self
            .artifact_sweep_meta_get(AUTO_CHECKOUT_CLEANUP_COMPLETED_KEY)?
            .and_then(|value| value.parse::<i64>().ok())
            .unwrap_or(0);
        if completed >= request_generation {
            return Ok(Some((
                crate::auto_cleanup::AutoCleanupReport::default(),
                true,
            )));
        }
        if requested != request_generation {
            // This pass was scheduled for a stale generation. Leave the
            // newer request and its completion marker untouched.
            return Ok(Some((
                crate::auto_cleanup::AutoCleanupReport::default(),
                false,
            )));
        }
        let report = self.auto_remove_disposable_checkouts_in_worker(Some(deadline))?;
        let removed_ids = report
            .removed
            .iter()
            .flat_map(|checkout| checkout.sessions.iter().copied())
            .collect::<Vec<_>>();
        if !removed_ids.is_empty() {
            self.store()
                .complete_checkout_cleanup_requests_after_removal(&removed_ids, now_ms())?;
        }
        let policy_valid = report.config_error.is_none();
        let no_deferred_work = report.deferred == 0;
        let mut generation_completed = false;
        if policy_valid && no_deferred_work {
            let latest_request = self
                .artifact_sweep_meta_get(AUTO_CHECKOUT_CLEANUP_REQUESTED_KEY)?
                .and_then(|value| value.parse::<i64>().ok())
                .unwrap_or(0);
            if latest_request == request_generation {
                self.artifact_sweep_meta_set(
                    AUTO_CHECKOUT_CLEANUP_COMPLETED_KEY,
                    &request_generation.to_string(),
                )?;
                let now = now_ms();
                let retained_due = report.enabled
                    && self
                        .store()
                        .next_pending_checkout_cleanup_at()?
                        .is_some_and(|due| due <= now);
                let retry_after = if retained_due {
                    now.saturating_add(ARTIFACT_SWEEP_WORKER_RETRY_MS)
                        .to_string()
                } else {
                    String::new()
                };
                self.artifact_sweep_meta_set(AUTO_CHECKOUT_CLEANUP_RETRY_AFTER_KEY, &retry_after)?;
                // Completing a scan generation grants no removal authority.
                // Retained per-session obligations remain pending and cooled.
                generation_completed = true;
            }
        }
        Ok(Some((report, generation_completed)))
    }

    fn run_auto_checkout_cleanup_recovery_worker_loop(
        &mut self,
        request_generation: i64,
        max_passes: Option<usize>,
        max_duration: Option<Duration>,
        mut cleanup_pass: impl FnMut(
            &mut Self,
            i64,
            Option<Duration>,
        ) -> Result<
            Option<(crate::auto_cleanup::AutoCleanupReport, bool)>,
            BrokerOpError,
        >,
    ) -> Result<(), BrokerOpError> {
        let started_at = Instant::now();
        let mut passes = 0usize;
        let mut no_progress_passes = 0usize;
        let mut removed_checkouts = 0usize;
        let mut seen_progress_markers = BTreeSet::new();
        loop {
            let remaining = max_duration.map(|limit| limit.saturating_sub(started_at.elapsed()));
            if remaining.is_some_and(|remaining| remaining.is_zero()) {
                self.defer_auto_checkout_cleanup_worker(&format!(
                    "checkout_cleanup_time_limit passes={passes} removed={removed_checkouts}"
                ))?;
                return Ok(());
            }
            passes = passes.saturating_add(1);
            let pass_budget = remaining
                .map(|remaining| remaining.min(AUTO_CHECKOUT_CLEANUP_WORKER_PASS_BUDGET))
                .or(Some(AUTO_CHECKOUT_CLEANUP_WORKER_PASS_BUDGET));
            let progress_before = self.auto_cleanup_progress_marker()?;
            seen_progress_markers.insert(progress_before);
            let pass = match cleanup_pass(self, request_generation, pass_budget) {
                Ok(pass) => pass,
                Err(error) => {
                    self.defer_auto_checkout_cleanup_worker(&format!(
                        "checkout_cleanup_failed: {error}"
                    ))?;
                    return Ok(());
                }
            };
            let progress_after = self.auto_cleanup_progress_marker()?;
            let discovery_progressed =
                progress_after != progress_before && seen_progress_markers.insert(progress_after);
            let Some((report, generation_completed)) = pass else {
                no_progress_passes = no_progress_passes.saturating_add(1);
                if no_progress_passes >= ARTIFACT_SWEEP_WORKER_NO_PROGRESS_PASSES {
                    self.defer_auto_checkout_cleanup_worker(&format!(
                        "checkout_cleanup_lock_busy passes={passes}"
                    ))?;
                    return Ok(());
                }
                let sleep = Duration::from_millis(1_000);
                let remaining = max_duration
                    .map(|limit| limit.saturating_sub(started_at.elapsed()))
                    .unwrap_or(sleep);
                std::thread::sleep(sleep.min(remaining));
                continue;
            };
            removed_checkouts = removed_checkouts.saturating_add(report.removed.len());
            if max_duration.is_some_and(|limit| started_at.elapsed() >= limit) {
                self.defer_auto_checkout_cleanup_worker(&format!(
                    "checkout_cleanup_time_limit passes={passes} removed={removed_checkouts}"
                ))?;
                return Ok(());
            }
            if generation_completed {
                self.write_artifact_sweep_worker_status(&format!(
                    "checkout_cleanup_complete passes={passes} removed={removed_checkouts}"
                ))?;
                return Ok(());
            }
            if max_passes.is_some_and(|limit| passes >= limit) {
                self.defer_auto_checkout_cleanup_worker(&format!(
                    "checkout_cleanup_pass_limit passes={passes} removed={removed_checkouts}"
                ))?;
                return Ok(());
            }
            if report.removed.is_empty() && !discovery_progressed {
                no_progress_passes = no_progress_passes.saturating_add(1);
                if no_progress_passes >= ARTIFACT_SWEEP_WORKER_NO_PROGRESS_PASSES {
                    self.defer_auto_checkout_cleanup_worker(&format!(
                        "checkout_cleanup_no_progress passes={passes} removed={removed_checkouts}"
                    ))?;
                    return Ok(());
                }
                let sleep = Duration::from_millis(1_000);
                let remaining = max_duration
                    .map(|limit| limit.saturating_sub(started_at.elapsed()))
                    .unwrap_or(sleep);
                std::thread::sleep(sleep.min(remaining));
            } else {
                no_progress_passes = 0;
            }
        }
    }

    fn defer_auto_checkout_cleanup_worker(&mut self, reason: &str) -> Result<(), BrokerOpError> {
        self.defer_auto_checkout_cleanup_worker_for(reason, ARTIFACT_SWEEP_WORKER_RETRY_MS)
    }

    /// [`Self::defer_auto_checkout_cleanup_worker`] with its own retry.
    fn defer_auto_checkout_cleanup_worker_for(
        &mut self,
        reason: &str,
        retry_ms: i64,
    ) -> Result<(), BrokerOpError> {
        let retry_after = now_ms().saturating_add(retry_ms);
        self.artifact_sweep_meta_set(
            AUTO_CHECKOUT_CLEANUP_RETRY_AFTER_KEY,
            &retry_after.to_string(),
        )?;
        self.write_artifact_sweep_worker_status(reason)
    }

    fn defer_session_retirement_worker(&mut self, reason: &str) -> Result<(), BrokerOpError> {
        let (requested, completed) = match self.session_retirement_request_state() {
            Ok(state) => state,
            Err(error) if Self::is_session_retirement_state_unavailable(&error) => {
                self.note_session_retirement_state_unavailable(&error);
                return Ok(());
            }
            Err(error) => return Err(error),
        };
        if requested > completed {
            self.defer_session_retirement_request(requested, reason)?;
        }
        Ok(())
    }

    /// The durable worker loop is separated from the installed-runtime gate
    /// so child-process tests can drive its real generation/cursor behavior
    /// with the test harness binary. Production always calls it through
    /// `run_artifact_sweep_recovery_worker` after runtime validation.
    fn run_artifact_sweep_recovery_worker_loop(
        &mut self,
        policy: &RetentionPolicy,
        mut request_generation: i64,
        max_passes: Option<usize>,
        max_duration: Option<Duration>,
        mut sweep_pass: impl FnMut(
            &mut Self,
            &RetentionPolicy,
            Option<Duration>,
        ) -> Result<(ArtifactSweepOutcome, usize), BrokerOpError>,
    ) -> Result<(), BrokerOpError> {
        let started_at = Instant::now();
        let mut passes = 0usize;
        let mut no_progress_passes = 0usize;
        let mut entries_reclaimed = 0usize;
        loop {
            let remaining = max_duration.map(|limit| limit.saturating_sub(started_at.elapsed()));
            if remaining.is_some_and(|remaining| remaining.is_zero()) {
                self.defer_artifact_sweep_worker(&format!(
                    "time_limit passes={passes} entries={entries_reclaimed}"
                ))?;
                return Ok(());
            }
            passes = passes.saturating_add(1);
            let cursor_before = self.artifact_sweep_cursor()?;
            let requested_before =
                self.artifact_sweep_meta_get(ARTIFACT_SWEEP_RECOVERY_REQUESTED_KEY)?;
            let (outcome, pass_entries_reclaimed) = match sweep_pass(self, policy, remaining) {
                Ok(outcome) => outcome,
                Err(error) => {
                    self.defer_artifact_sweep_worker(&format!("sweep_failed: {error}"))?;
                    return Ok(());
                }
            };
            entries_reclaimed = entries_reclaimed.saturating_add(pass_entries_reclaimed);
            if self.note_artifact_sweep_lap(
                &outcome,
                pass_entries_reclaimed,
                cursor_before,
                requested_before.as_deref(),
            )? {
                self.defer_artifact_sweep_worker(&format!(
                    "empty_lap_rest passes={passes} entries={entries_reclaimed}"
                ))?;
                return Ok(());
            }
            if max_duration.is_some_and(|limit| started_at.elapsed() >= limit) {
                self.defer_artifact_sweep_worker(&format!(
                    "time_limit passes={passes} entries={entries_reclaimed}"
                ))?;
                return Ok(());
            }
            if outcome.complete {
                // A request that arrived during this lap, such as build output
                // a finish could not reclaim while this worker held the GC
                // lock, may name a session this lap's pages never reached:
                // they stop at the newest session seen when the lap began.
                // Lap again for it now instead of leaving it to a later open.
                let latest_generation = self
                    .artifact_sweep_meta_get(ARTIFACT_SWEEP_RECOVERY_REQUESTED_KEY)?
                    .and_then(|value| value.parse::<i64>().ok())
                    .unwrap_or(0);
                if latest_generation > request_generation
                    && max_passes.is_none_or(|limit| passes < limit)
                {
                    request_generation = latest_generation;
                    no_progress_passes = 0;
                    continue;
                }
                // Preserve request history and advance only the generation
                // this pass actually covered. A pressure refusal arriving
                // between this write and the next open remains pending.
                self.artifact_sweep_meta_set(
                    ARTIFACT_SWEEP_RECOVERY_COMPLETED_KEY,
                    &request_generation.to_string(),
                )?;
                self.artifact_sweep_meta_set(ARTIFACT_SWEEP_RETRY_AFTER_KEY, "")?;
                self.write_artifact_sweep_worker_status(&format!(
                    "complete passes={passes} entries={entries_reclaimed}"
                ))?;
                return Ok(());
            }
            if max_passes.is_some_and(|limit| passes >= limit) {
                // Keep the request and cursor pending for a later normal open
                // after bounded positive work. A test can set a smaller limit
                // to exercise process restart at this same checkpoint.
                self.defer_artifact_sweep_worker(&format!(
                    "pass_limit passes={passes} entries={entries_reclaimed}"
                ))?;
                return Ok(());
            }
            if pass_entries_reclaimed == 0 && outcome.lap_exhausted {
                // Every session was examined and nothing was unlinked: the
                // rest is queued or blocked work that only time or a new
                // request changes. A second pass would walk the same
                // sessions for the same result; wait for the retry time.
                crate::phase_telemetry::add(
                    "artifact_worker_cache_pass_lap_exhausted_stop",
                    Duration::ZERO,
                );
                self.defer_artifact_sweep_worker(&format!(
                    "lap_exhausted_no_progress passes={passes} entries={entries_reclaimed}"
                ))?;
                return Ok(());
            }
            if pass_entries_reclaimed == 0 {
                no_progress_passes = no_progress_passes.saturating_add(1);
                if no_progress_passes >= ARTIFACT_SWEEP_WORKER_NO_PROGRESS_PASSES {
                    self.defer_artifact_sweep_worker(&format!(
                        "no_progress passes={passes} entries={entries_reclaimed}"
                    ))?;
                    return Ok(());
                }
                let sleep = Duration::from_millis(1_000);
                let remaining = max_duration
                    .map(|limit| limit.saturating_sub(started_at.elapsed()))
                    .unwrap_or(sleep);
                std::thread::sleep(sleep.min(remaining));
            } else {
                no_progress_passes = 0;
            }
        }
    }

    fn artifact_sweep_cursor(&mut self) -> Result<i64, BrokerOpError> {
        Ok(self
            .artifact_sweep_meta_get(ARTIFACT_SWEEP_CURSOR_KEY)?
            .and_then(|value| value.parse::<i64>().ok())
            .unwrap_or(0))
    }

    /// Follow the worker's lap over the closed sessions across passes and
    /// runs (one pass rarely covers all of them). Returns whether this pass
    /// ended a whole lap that reclaimed nothing; the lane then rests for
    /// [`ARTIFACT_SWEEP_EMPTY_LAP_REST_MS`]. Any reclaimed entry, or a lap
    /// that completed, starts the count again, and so does a removal that was
    /// only put off ([`ARTIFACT_SWEEP_POSTPONED_REASONS`]) and a recovery
    /// request newer than `requested_before`, read before the pass: a closing
    /// session finds the GC lock held exactly while a pass runs.
    fn note_artifact_sweep_lap(
        &mut self,
        outcome: &ArtifactSweepOutcome,
        pass_entries_reclaimed: usize,
        cursor_before: i64,
        requested_before: Option<&str>,
    ) -> Result<bool, BrokerOpError> {
        let stored = self
            .artifact_sweep_meta_get(ARTIFACT_SWEEP_EMPTY_LAP_KEY)?
            .filter(|value| !value.is_empty());
        let postponed = ARTIFACT_SWEEP_POSTPONED_REASONS
            .iter()
            .any(|reason| outcome.blockers.by_reason.contains_key(*reason));
        let requested = self.artifact_sweep_requested_since(requested_before)?;
        if pass_entries_reclaimed > 0 || outcome.complete || postponed || requested {
            if postponed {
                crate::phase_telemetry::add(
                    "artifact_worker_cache_lap_restarted_postponed",
                    Duration::ZERO,
                );
            }
            if requested {
                crate::phase_telemetry::add(
                    "artifact_worker_cache_lap_restarted_requested",
                    Duration::ZERO,
                );
            }
            if stored.is_some() {
                self.artifact_sweep_meta_set(ARTIFACT_SWEEP_EMPTY_LAP_KEY, "")?;
            }
            return Ok(false);
        }
        let lap = stored.as_deref().and_then(|value| {
            let mut fields = value.split(':');
            let start = fields.next()?.parse::<i64>().ok()?;
            let wrapped = fields.next()? == "1";
            Some(((start, wrapped), fields.next()?.parse::<i64>().ok()?))
        });
        let cursor_after = self.artifact_sweep_cursor()?;
        // Broker opens move the cursor on between worker passes.
        let (lap, whole_between) = match lap {
            Some((lap, last)) => empty_lap_step(lap, last, cursor_before),
            None => ((cursor_before, false), false),
        };
        let ((start, wrapped), whole) = empty_lap_step(lap, cursor_before, cursor_after);
        if !(whole || whole_between || outcome.lap_exhausted) {
            let next = format!("{start}:{}:{cursor_after}", u8::from(wrapped));
            if stored.as_deref() != Some(next.as_str()) {
                self.artifact_sweep_meta_set(ARTIFACT_SWEEP_EMPTY_LAP_KEY, &next)?;
            }
            return Ok(false);
        }
        self.artifact_sweep_meta_set(ARTIFACT_SWEEP_EMPTY_LAP_KEY, "")?;
        let until = now_ms().saturating_add(ARTIFACT_SWEEP_EMPTY_LAP_REST_MS);
        self.artifact_sweep_meta_set(ARTIFACT_SWEEP_REST_UNTIL_KEY, &until.to_string())?;
        // A request writes its generation before it ends the rest, so one that
        // raced the write above is seen here.
        if self.artifact_sweep_requested_since(requested_before)? {
            self.artifact_sweep_meta_set(ARTIFACT_SWEEP_REST_UNTIL_KEY, "")?;
            return Ok(false);
        }
        crate::phase_telemetry::add("artifact_worker_cache_empty_lap_rest", Duration::ZERO);
        Ok(true)
    }

    /// Whether a recovery request came in after `before` was read.
    fn artifact_sweep_requested_since(
        &mut self,
        before: Option<&str>,
    ) -> Result<bool, BrokerOpError> {
        let now = self.artifact_sweep_meta_get(ARTIFACT_SWEEP_RECOVERY_REQUESTED_KEY)?;
        Ok(now.as_deref() != before)
    }

    /// Whether the worker's cache lane still rests after an empty lap. Free
    /// space below the sweep headroom ends the rest. Otherwise the lane's
    /// retry time is set, so broker opens sample free space at most once per
    /// [`ARTIFACT_SWEEP_WORKER_RETRY_MS`], not on every command.
    fn artifact_sweep_worker_resting(&mut self, now: i64) -> Result<bool, BrokerOpError> {
        let until = self
            .artifact_sweep_meta_get(ARTIFACT_SWEEP_REST_UNTIL_KEY)?
            .and_then(|value| value.parse::<i64>().ok())
            .unwrap_or(0);
        // A stamp further away than one rest was written under another clock.
        if until <= now || until > now.saturating_add(ARTIFACT_SWEEP_EMPTY_LAP_REST_MS) {
            return Ok(false);
        }
        let _span = crate::phase_telemetry::span("artifact_worker_cache_rest_check");
        let policy = load_retention_policy(self.main_root())?;
        let (_, urgency) = self.artifact_sweep_budget(&policy, ArtifactSweepScope::Inline);
        if urgency == crate::disk_headroom::SweepUrgency::Pressured {
            crate::phase_telemetry::add(
                "artifact_worker_cache_rest_ended_by_pressure",
                Duration::ZERO,
            );
            self.artifact_sweep_meta_set(ARTIFACT_SWEEP_REST_UNTIL_KEY, "")?;
            return Ok(false);
        }
        crate::phase_telemetry::add("artifact_worker_cache_resting", Duration::ZERO);
        let retry_after = until.min(now.saturating_add(ARTIFACT_SWEEP_WORKER_RETRY_MS));
        self.artifact_sweep_meta_set(ARTIFACT_SWEEP_RETRY_AFTER_KEY, &retry_after.to_string())?;
        Ok(true)
    }

    fn defer_artifact_sweep_worker(&mut self, reason: &str) -> Result<(), BrokerOpError> {
        let retry_after = now_ms().saturating_add(ARTIFACT_SWEEP_WORKER_RETRY_MS);
        self.artifact_sweep_meta_set(ARTIFACT_SWEEP_RETRY_AFTER_KEY, &retry_after.to_string())?;
        self.write_artifact_sweep_worker_status(reason)
    }

    fn write_artifact_sweep_worker_status(&mut self, status: &str) -> Result<(), BrokerOpError> {
        // The value is intentionally bounded and replaced rather than logged
        // to a file that could itself grow without limit.
        let bounded = status.chars().take(160).collect::<String>();
        self.artifact_sweep_meta_set(ARTIFACT_SWEEP_WORKER_STATUS_KEY, &bounded)?;
        Ok(())
    }

    /// Whether a recovery request remains durable. The worker advances a
    /// separate completed generation only after a complete cache-only lap;
    /// interruptions retain this marker and the existing sweep cursor/tree.
    pub(crate) fn artifact_sweep_recovery_requested(&mut self) -> Result<bool, BrokerOpError> {
        let requested = self
            .artifact_sweep_meta_get(ARTIFACT_SWEEP_RECOVERY_REQUESTED_KEY)?
            .and_then(|value| value.parse::<i64>().ok())
            .unwrap_or(0);
        let completed = self
            .artifact_sweep_meta_get(ARTIFACT_SWEEP_RECOVERY_COMPLETED_KEY)?
            .and_then(|value| value.parse::<i64>().ok())
            .unwrap_or(0);
        Ok(requested > completed)
    }

    /// An earlier pass stopped at its budget and has not finished a lap since.
    fn artifact_sweep_backlog_pending(&mut self) -> Result<bool, BrokerOpError> {
        let cursor = self
            .artifact_sweep_meta_get(ARTIFACT_SWEEP_CURSOR_KEY)?
            .and_then(|value| value.parse::<i64>().ok())
            .unwrap_or(0);
        let partial = self
            .artifact_sweep_meta_get(ARTIFACT_SWEEP_PROGRESS_KEY)?
            .and_then(|value| value.parse::<i64>().ok())
            .unwrap_or(0);
        Ok(cursor != 0 || partial != 0 || self.artifact_sweep_recovery_requested()?)
    }

    /// Whether the millisecond stamp under `key` is set and younger than
    /// `window_ms`.
    fn meta_stamp_within(
        &mut self,
        key: &str,
        now: i64,
        window_ms: i64,
    ) -> Result<bool, BrokerOpError> {
        Ok(self
            .artifact_sweep_meta_get(key)?
            .and_then(|value| value.parse::<i64>().ok())
            .is_some_and(|last| last > 0 && now.saturating_sub(last) < window_ms))
    }

    fn inline_artifact_sweep_is_spaced(
        &mut self,
        policy: &RetentionPolicy,
        now: i64,
        urgency: crate::disk_headroom::SweepUrgency,
    ) -> Result<bool, BrokerOpError> {
        let divisor = urgency.interval_divisor().max(1);
        let interval_ms = i64::from(policy.artifact_sweep_interval_hours) * 3_600_000 / divisor;
        let spacing_ms = INLINE_PARTIAL_PASS_SPACING_MS / divisor;
        Ok(
            self.meta_stamp_within(ARTIFACT_SWEEP_STAMP_KEY, now, interval_ms)?
                || self.meta_stamp_within(ARTIFACT_SWEEP_PROGRESS_KEY, now, spacing_ms)?,
        )
    }

    fn sweep_artifacts_on_open(&mut self, policy: &RetentionPolicy) -> Result<(), BrokerOpError> {
        // Pressure uses the shortest cadence. A stamp still within that
        // window spaces out the foreground pass at any current headroom.
        // Recovery and worker admission run independently of this check.
        if policy.artifact_sweep_budget_ms != 0
            && self.inline_artifact_sweep_is_spaced(
                policy,
                now_ms(),
                crate::disk_headroom::SweepUrgency::Pressured,
            )?
        {
            crate::phase_telemetry::add("open_gc_inline_cadence_skip", Duration::ZERO);
            return Ok(());
        }
        self.sweep_artifacts_autonomously(policy, ArtifactSweepScope::Inline)?;
        Ok(())
    }

    fn artifact_sweep_budget(
        &mut self,
        policy: &RetentionPolicy,
        scope: ArtifactSweepScope,
    ) -> (u64, crate::disk_headroom::SweepUrgency) {
        let main_root = self.main_root().to_path_buf();
        let roots = self.artifact_sweep_budget_roots(scope);
        let required_headroom_bytes =
            artifact_sweep_headroom_threshold(policy.artifact_sweep_headroom_bytes);
        // One free-space sample per filesystem: many hundreds of session
        // roots may share the same mounted volume.
        let mut sampled_devices = BTreeSet::new();
        let mut urgency = crate::disk_headroom::SweepUrgency::Routine;
        for path in roots {
            let Some(existing) = path.ancestors().find(|ancestor| ancestor.exists()) else {
                continue;
            };
            #[cfg(unix)]
            let device = {
                use std::os::unix::fs::MetadataExt;
                let Ok(metadata) = std::fs::metadata(existing) else {
                    continue;
                };
                metadata.dev()
            };
            #[cfg(not(unix))]
            let device = existing.to_path_buf();
            if !sampled_devices.insert(device) {
                continue;
            }
            let headroom =
                crate::disk_headroom::available_headroom_at_or_above_for(&main_root, &path);
            if crate::disk_headroom::sweep_urgency_with_inodes(
                headroom.map(|value| value.bytes),
                required_headroom_bytes,
                headroom.and_then(|value| value.inodes),
                crate::disk_headroom::MIN_GATE_HEADROOM_INODES,
            ) == crate::disk_headroom::SweepUrgency::Pressured
            {
                urgency = crate::disk_headroom::SweepUrgency::Pressured;
                break;
            }
        }
        (
            artifact_sweep_budget_ms(policy.artifact_sweep_budget_ms, scope, urgency),
            urgency,
        )
    }

    fn artifact_sweep_budget_roots(&mut self, scope: ArtifactSweepScope) -> BTreeSet<PathBuf> {
        let main_root = self.main_root().to_path_buf();
        let bounded_worktree_roots = match scope {
            ArtifactSweepScope::Inline
            | ArtifactSweepScope::Drain
            | ArtifactSweepScope::FinishDrain => {
                let context = self.storage_context();
                let plan = crate::broker::lifecycle::plan_worktree_root_with_context(
                    &main_root,
                    context.git_common_dir.as_deref(),
                    context,
                );
                artifact_sweep_worktree_roots_from_plan(&plan)
            }
            ArtifactSweepScope::AutomaticContinuation | ArtifactSweepScope::ClosedSession(_) => {
                Vec::new()
            }
        };
        let session_worktree_roots = if scope == ArtifactSweepScope::AutomaticContinuation {
            self.store()
                .session_worktree_paths()
                .unwrap_or_default()
                .into_iter()
                .map(PathBuf::from)
                .collect::<Vec<_>>()
        } else {
            Vec::new()
        };
        let preparation_cache_roots = if matches!(scope, ArtifactSweepScope::ClosedSession(_)) {
            Vec::new()
        } else if scope == ArtifactSweepScope::AutomaticContinuation {
            self.preparation_cache_root_bindings_for_maintenance()
                .unwrap_or_default()
                .into_iter()
                .map(|binding| binding.path)
                .collect::<Vec<_>>()
        } else {
            self.storage_context()
                .preparation_cache_root_binding()
                .ok()
                .flatten()
                .map(|binding| vec![binding.path])
                .unwrap_or_default()
        };
        let closed_session_worktree_root = match scope {
            ArtifactSweepScope::ClosedSession(session_id) => self
                .store()
                .session(session_id)
                .ok()
                .map(|session| PathBuf::from(session.worktree_path)),
            _ => None,
        };
        artifact_sweep_budget_roots_for_scope(
            scope,
            &main_root,
            &bounded_worktree_roots,
            &session_worktree_roots,
            &preparation_cache_roots,
            closed_session_worktree_root.as_deref(),
        )
    }

    /// Reclaim build caches from one just-closed session while retaining its
    /// checkout and branch. The periodic sweep cadence does not delay this
    /// targeted pass.
    pub(crate) fn reclaim_closed_session_artifacts(
        &mut self,
        session_id: i64,
    ) -> Result<ArtifactSweepOutcome, BrokerOpError> {
        let policy = load_retention_policy(self.main_root())?;
        self.sweep_artifacts_autonomously(&policy, ArtifactSweepScope::ClosedSession(session_id))
    }

    /// Reclaim build caches from long-idle closed worktrees without operator
    /// confirmation. Every autonomous scope is closed-session-only: an open
    /// session can have a build process that outlives its agent, and shallow
    /// directory timestamps cannot prove that a deeply nested cache is idle.
    /// The reviewed `gc reclaim` lane remains available for open-session
    /// caches.
    ///
    /// Deliberately avoids [`Broker::cleanup_plan`]: sizing every retained
    /// worktree is a full stat walk over tens of gigabytes, far too expensive
    /// for a path that runs on every broker open. Discovery here is a bounded
    /// `read_dir` scan and sizes are never computed; the operator-invoked
    /// `gc plan` remains the surface that reports bytes.
    ///
    /// The budget bounds the work, not the number of directories attempted.
    /// A single `target/` can hold several gigabytes and take minutes to
    /// unlink, so removal stops at the deadline and records each in-progress
    /// path before unlinking. Later passes resume those exact paths and rotate
    /// the session cursor past incomplete worktrees so a wide or blocked
    /// checkout cannot starve the rest of the backlog (#222).
    #[expect(
        clippy::too_many_arguments,
        reason = "Keep cleanup evidence, queue state and output accumulators explicit at this private boundary"
    )]
    fn reclaim_ignored_directory_roots_under_claims(
        &mut self,
        root: &Path,
        expected_cohort: Option<&crate::auto_cleanup::ClosedArtifactCheckoutCohort>,
        candidates: &BTreeSet<PathBuf>,
        namespace: &str,
        queued_paths: &mut Vec<String>,
        queue_valid: &mut bool,
        cleanup_policy: &crate::AutoCleanupPolicy,
        deadline: Instant,
        blocked: &mut Vec<BlockedInterruptedPath>,
        removed: &mut Vec<String>,
    ) -> Result<ArtifactSweepRemovalProgress, BrokerOpError> {
        if candidates.is_empty() {
            return Ok(ArtifactSweepRemovalProgress::no_work(true));
        }
        if crate::git::ensure_fresh_git_verdict().is_err() {
            blocked.extend(candidates.iter().map(|path| BlockedInterruptedPath {
                path: Some(path.to_string_lossy().into_owned()),
                reason: "git_verdict_unconfirmed",
            }));
            return Ok(ArtifactSweepRemovalProgress::no_work(false));
        }
        let Some(expected_cohort) = expected_cohort else {
            for path in candidates {
                blocked.push(BlockedInterruptedPath {
                    path: Some(path.to_string_lossy().into_owned()),
                    reason: "closed_checkout_cohort_unavailable",
                });
            }
            return Ok(ArtifactSweepRemovalProgress::no_work(false));
        };
        let owner_session_id = expected_cohort.owner_session_id();
        let _lifecycle_claim = match self.try_claim_worktree_lifecycle("gc") {
            Ok(Some(claim)) => claim,
            Ok(None) => {
                for path in candidates {
                    blocked.push(BlockedInterruptedPath {
                        path: Some(path.to_string_lossy().into_owned()),
                        reason: "worktree_lifecycle_contended",
                    });
                }
                return Ok(ArtifactSweepRemovalProgress::no_work(false));
            }
            Err(_) => {
                for path in candidates {
                    blocked.push(BlockedInterruptedPath {
                        path: Some(path.to_string_lossy().into_owned()),
                        reason: "worktree_lifecycle_unavailable",
                    });
                }
                return Ok(ArtifactSweepRemovalProgress::no_work(false));
            }
        };
        if check_deadline(Some(deadline)) {
            return Ok(ArtifactSweepRemovalProgress::no_work(false));
        }
        if crate::AutoCleanupPolicy::load(self.main_root())
            .ok()
            .as_ref()
            != Some(cleanup_policy)
            || !ignored_directory_sweep_policy_allows_checkout(cleanup_policy, root)
        {
            for path in candidates {
                blocked.push(BlockedInterruptedPath {
                    path: Some(path.to_string_lossy().into_owned()),
                    reason: "ignored_directory_policy_changed",
                });
            }
            return Ok(ArtifactSweepRemovalProgress::no_work(false));
        }

        let artifact_use_reclaimer =
            match crate::file_lock::artifact_use::try_artifact_use_reclaimer(self.main_root(), root)
            {
                Ok(crate::file_lock::artifact_use::ArtifactUseReclaimTry::Acquired(reclaimer)) => {
                    reclaimer
                }
                Ok(crate::file_lock::artifact_use::ArtifactUseReclaimTry::Blocked(block)) => {
                    let reason = match block {
                        crate::file_lock::artifact_use::ArtifactUseReclaimBlock::Contended => {
                            "artifact_use_contended"
                        }
                        crate::file_lock::artifact_use::ArtifactUseReclaimBlock::UnknownProducer {
                            ..
                        } => "artifact_use_unknown_producer",
                        crate::file_lock::artifact_use::ArtifactUseReclaimBlock::ProtocolUnavailable => {
                            "artifact_use_protocol_unavailable"
                        }
                    };
                    for path in candidates {
                        blocked.push(BlockedInterruptedPath {
                            path: Some(path.to_string_lossy().into_owned()),
                            reason,
                        });
                    }
                    return Ok(ArtifactSweepRemovalProgress::no_work(false));
                }
                Err(_) => {
                    for path in candidates {
                        blocked.push(BlockedInterruptedPath {
                            path: Some(path.to_string_lossy().into_owned()),
                            reason: "artifact_use_inventory_unavailable",
                        });
                    }
                    return Ok(ArtifactSweepRemovalProgress::no_work(false));
                }
            };
        if check_deadline(Some(deadline)) {
            return Ok(ArtifactSweepRemovalProgress::no_work(false));
        }
        let current_cohort =
            self.closed_artifact_checkout_cohort_snapshot(owner_session_id, root, Some(deadline))?;
        if current_cohort.as_ref() != Some(expected_cohort) {
            for path in candidates {
                blocked.push(BlockedInterruptedPath {
                    path: Some(path.to_string_lossy().into_owned()),
                    reason: "closed_checkout_cohort_changed",
                });
            }
            return Ok(ArtifactSweepRemovalProgress::no_work(false));
        }
        if self
            .refuse_live_checkout_until(owner_session_id, root, deadline)
            .is_err()
        {
            for path in candidates {
                blocked.push(BlockedInterruptedPath {
                    path: Some(path.to_string_lossy().into_owned()),
                    reason: "live_checkout_or_alias_detected",
                });
            }
            return Ok(ArtifactSweepRemovalProgress::no_work(false));
        }
        let checkout_result = {
            let _git_deadline = crate::git::limit_git_until(deadline);
            GitRepo::discover(root)
        };
        let checkout = match checkout_result {
            Ok(checkout) => checkout,
            Err(_) => {
                for path in candidates {
                    blocked.push(BlockedInterruptedPath {
                        path: Some(path.to_string_lossy().into_owned()),
                        reason: "ignored_directory_git_discovery_unavailable",
                    });
                }
                return Ok(ArtifactSweepRemovalProgress::no_work(false));
            }
        };

        let _artifact_use_reclaimer = artifact_use_reclaimer;
        let mut entries_reclaimed = 0usize;
        let mut observed_logical_file_bytes = 0u64;
        let mut bytes_accounting_complete = true;
        let mut complete = true;
        for path in candidates {
            if check_deadline(Some(deadline)) {
                blocked.push(BlockedInterruptedPath {
                    path: Some(path.to_string_lossy().into_owned()),
                    reason: "removal_budget_expired_before_admission",
                });
                complete = false;
                break;
            }
            let Some(relative) = repo_relative(root, path) else {
                blocked.push(BlockedInterruptedPath {
                    path: Some(path.to_string_lossy().into_owned()),
                    reason: "path_not_repository_relative",
                });
                complete = false;
                continue;
            };
            let current_policy = crate::AutoCleanupPolicy::load(self.main_root()).ok();
            if current_policy.as_ref() != Some(cleanup_policy)
                || !ignored_directory_sweep_policy_allows_checkout(cleanup_policy, root)
            {
                blocked.push(BlockedInterruptedPath {
                    path: Some(path.to_string_lossy().into_owned()),
                    reason: "ignored_directory_policy_changed",
                });
                complete = false;
                continue;
            }
            let current_entries = {
                let _git_deadline = crate::git::limit_git_until(deadline);
                checkout.ignored_paths_readonly_until(deadline)
            };
            let current_entries = match current_entries {
                Ok(entries) => entries,
                Err(_) => {
                    blocked.push(BlockedInterruptedPath {
                        path: Some(path.to_string_lossy().into_owned()),
                        reason: "ignored_directory_listing_unavailable",
                    });
                    complete = false;
                    continue;
                }
            };
            if !ignored_listing_has_directory_root(&current_entries, &relative) {
                // A lost ignore match, protected path, symlink, or changed
                // root shape revokes this plan. Keep both data and a typed
                // queue witness for later review/revalidation.
                blocked.push(BlockedInterruptedPath {
                    path: Some(path.to_string_lossy().into_owned()),
                    reason: "ignored_directory_not_currently_opaque",
                });
                complete = false;
                continue;
            }
            match std::fs::symlink_metadata(path) {
                Ok(metadata)
                    if metadata.file_type().is_dir() && !metadata.file_type().is_symlink() => {}
                Ok(_) => {
                    blocked.push(BlockedInterruptedPath {
                        path: Some(path.to_string_lossy().into_owned()),
                        reason: "ignored_directory_root_replaced",
                    });
                    complete = false;
                    continue;
                }
                Err(_) => {
                    blocked.push(BlockedInterruptedPath {
                        path: Some(path.to_string_lossy().into_owned()),
                        reason: "ignored_directory_metadata_unavailable",
                    });
                    complete = false;
                    continue;
                }
            }
            if !*queue_valid {
                blocked.push(BlockedInterruptedPath {
                    path: Some(path.to_string_lossy().into_owned()),
                    reason: "ignored_directory_queue_unavailable",
                });
                complete = false;
                continue;
            }
            let path_key = path.to_string_lossy().into_owned();
            let resuming = queued_paths.iter().any(|queued| queued == &path_key);
            if !resuming {
                let mut updated_paths = queued_paths.clone();
                updated_paths.push(path_key.clone());
                if encode_interrupted_ignored_directories(&updated_paths).is_none()
                    || !persist_interrupted_ignored_directories(
                        self.store(),
                        namespace,
                        &updated_paths,
                    )?
                {
                    *queue_valid = false;
                    blocked.push(BlockedInterruptedPath {
                        path: Some(path_key),
                        reason: "ignored_directory_queue_update_unavailable",
                    });
                    complete = false;
                    continue;
                }
                *queued_paths = updated_paths;
            }
            let removal_result = {
                let mut final_revalidation_complete = false;
                let mut before_mutation = || {
                    #[cfg(test)]
                    tests::before_gc_artifact_removal_mutation(path)?;
                    if final_revalidation_complete {
                        return Ok(());
                    }
                    let policy_current = crate::AutoCleanupPolicy::load(self.main_root())
                        .map_err(|error| std::io::Error::other(error.to_string()))?;
                    if &policy_current != cleanup_policy
                        || !ignored_directory_sweep_policy_allows_checkout(&policy_current, root)
                    {
                        return Err(std::io::Error::other(
                            "ignored-directory cleanup policy changed before unlink",
                        ));
                    }
                    let current_checkout = {
                        let _git_deadline = crate::git::limit_git_until(deadline);
                        GitRepo::discover(root)
                    }
                    .map_err(|error| std::io::Error::other(error.to_string()))?;
                    if !expected_cohort.matches_checkout_instance(&current_checkout) {
                        return Err(std::io::Error::other(
                            "closed checkout root identity changed before unlink",
                        ));
                    }
                    let current_entries = {
                        let _git_deadline = crate::git::limit_git_until(deadline);
                        current_checkout.ignored_paths_readonly_until(deadline)
                    }
                    .map_err(|error| std::io::Error::other(error.to_string()))?;
                    if !ignored_listing_has_directory_root(&current_entries, &relative) {
                        return Err(std::io::Error::other(
                            "ignored directory is no longer a current opaque Git directory",
                        ));
                    }
                    match std::fs::symlink_metadata(path) {
                        Ok(metadata)
                            if metadata.file_type().is_dir()
                                && !metadata.file_type().is_symlink() => {}
                        _ => {
                            return Err(std::io::Error::other(
                                "ignored directory root changed before unlink",
                            ));
                        }
                    }
                    final_revalidation_complete = true;
                    Ok(())
                };
                remove_condemned_tree_with_progress_and_observed_file_bytes_and_guard(
                    path,
                    None,
                    Some(deadline),
                    &mut before_mutation,
                )
            };
            match removal_result {
                Ok((TreeRemoval::Complete, count, bytes)) => {
                    entries_reclaimed = entries_reclaimed.saturating_add(count);
                    observed_logical_file_bytes = observed_logical_file_bytes.saturating_add(bytes);
                    let mut updated_paths = queued_paths.clone();
                    updated_paths.retain(|queued| queued != &path_key);
                    match persist_interrupted_ignored_directories(
                        self.store(),
                        namespace,
                        &updated_paths,
                    ) {
                        Ok(true) => {
                            *queued_paths = updated_paths;
                            removed.push(path_key);
                        }
                        Ok(false) => {
                            *queue_valid = false;
                            blocked.push(BlockedInterruptedPath {
                                path: Some(path_key),
                                reason: "ignored_directory_queue_update_unavailable",
                            });
                            complete = false;
                        }
                        Err(error) => return Err(error),
                    }
                }
                Ok((TreeRemoval::Interrupted, count, bytes)) => {
                    entries_reclaimed = entries_reclaimed.saturating_add(count);
                    observed_logical_file_bytes = observed_logical_file_bytes.saturating_add(bytes);
                    complete = false;
                    // Another repository's worker is deleting: end the pass
                    // rather than wait again for each remaining directory.
                    if unattended_pacing::host_deleter_busy_this_pass() {
                        break;
                    }
                }
                Err(error) => {
                    entries_reclaimed = entries_reclaimed.saturating_add(error.entries_reclaimed);
                    bytes_accounting_complete = false;
                    blocked.push(BlockedInterruptedPath {
                        path: Some(path_key),
                        reason: "ignored_directory_removal_unavailable",
                    });
                    complete = false;
                }
            }
        }
        Ok(ArtifactSweepRemovalProgress {
            entries_reclaimed,
            observed_logical_file_bytes,
            bytes_accounting_complete,
            complete,
        })
    }

    fn sweep_artifacts_autonomously(
        &mut self,
        policy: &RetentionPolicy,
        scope: ArtifactSweepScope,
    ) -> Result<ArtifactSweepOutcome, BrokerOpError> {
        self.sweep_artifacts_autonomously_with_progress(policy, scope)
            .map(|(outcome, _)| outcome)
    }

    fn sweep_artifacts_autonomously_with_progress(
        &mut self,
        policy: &RetentionPolicy,
        scope: ArtifactSweepScope,
    ) -> Result<(ArtifactSweepOutcome, usize), BrokerOpError> {
        self.sweep_artifacts_autonomously_with_deadline(policy, scope, None)
    }

    fn sweep_artifacts_autonomously_with_deadline(
        &mut self,
        policy: &RetentionPolicy,
        scope: ArtifactSweepScope,
        deadline_override: Option<Instant>,
    ) -> Result<(ArtifactSweepOutcome, usize), BrokerOpError> {
        let discovery_entry_budget = artifact_sweep_discovery_entry_budget(self.main_root());
        self.sweep_artifacts_autonomously_with_deadlines(
            policy,
            scope,
            deadline_override,
            deadline_override,
            deadline_override,
            discovery_entry_budget,
        )
    }

    #[cfg(test)]
    fn sweep_artifacts_autonomously_with_test_deadlines(
        &mut self,
        policy: &RetentionPolicy,
        scope: ArtifactSweepScope,
        discovery_deadline: Instant,
        removal_deadline: Instant,
    ) -> Result<(ArtifactSweepOutcome, usize), BrokerOpError> {
        self.sweep_artifacts_autonomously_with_deadlines(
            policy,
            scope,
            Some(discovery_deadline),
            Some(removal_deadline),
            None,
            ARTIFACT_SWEEP_DISCOVERY_ENTRY_BUDGET,
        )
    }

    #[cfg(test)]
    fn sweep_artifacts_autonomously_with_test_lane_deadlines(
        &mut self,
        policy: &RetentionPolicy,
        scope: ArtifactSweepScope,
        discovery_deadline: Instant,
        removal_deadline: Instant,
        checkout_cleanup_deadline: Instant,
    ) -> Result<(ArtifactSweepOutcome, usize), BrokerOpError> {
        self.sweep_artifacts_autonomously_with_deadlines(
            policy,
            scope,
            Some(discovery_deadline),
            Some(removal_deadline),
            Some(checkout_cleanup_deadline),
            ARTIFACT_SWEEP_DISCOVERY_ENTRY_BUDGET,
        )
    }

    #[cfg(test)]
    fn sweep_artifacts_autonomously_with_test_discovery_budget(
        &mut self,
        policy: &RetentionPolicy,
        scope: ArtifactSweepScope,
        entry_budget: usize,
    ) -> Result<(ArtifactSweepOutcome, usize), BrokerOpError> {
        self.sweep_artifacts_autonomously_with_deadlines(
            policy,
            scope,
            None,
            None,
            None,
            entry_budget,
        )
    }

    fn sweep_artifacts_autonomously_with_deadlines(
        &mut self,
        policy: &RetentionPolicy,
        scope: ArtifactSweepScope,
        discovery_deadline_override: Option<Instant>,
        removal_deadline_override: Option<Instant>,
        checkout_cleanup_deadline_override: Option<Instant>,
        discovery_entry_budget: usize,
    ) -> Result<(ArtifactSweepOutcome, usize), BrokerOpError> {
        let main_root = self.main_root().to_path_buf();
        let now = now_ms();
        let (budget_ms, urgency) = {
            let _span = crate::phase_telemetry::span("artifact_sweep_budget_probe");
            self.artifact_sweep_budget(policy, scope)
        };
        // Below gate headroom, freeing space is the priority: lift the
        // unattended rate limit for this pass (priority stays lowered and the
        // memory/load back-off stays on). No-op without an installed pacer.
        unattended_pacing::set_disk_pressure(
            urgency == crate::disk_headroom::SweepUrgency::Pressured,
        );
        // The total pass budget still covers both lanes. General sweeps reserve
        // a bounded tail for whole-checkout cleanup so cache discovery cannot
        // consume the entire foreground budget first.
        let budget_started_at = Instant::now();
        note_artifact_sweep_lane(ArtifactSweepLane::Ran);
        if scope == ArtifactSweepScope::Inline
            && self.inline_artifact_sweep_is_spaced(policy, now, urgency)?
            && policy.artifact_sweep_budget_ms != 0
        {
            note_artifact_sweep_lane(ArtifactSweepLane::Spaced);
            return Ok((ArtifactSweepOutcome::no_work(true, None), 0));
        }
        if policy.artifact_sweep_budget_ms == 0 {
            note_artifact_sweep_lane(ArtifactSweepLane::Disabled);
            if scope_runs_checkout_cleanup(scope) {
                // The cache lane can be disabled while session retirement is
                // still enabled. Its single-row zero-timeout CAS can enqueue
                // without waiting behind the cache worker's lifecycle lock.
                crate::warn_unrecorded(
                    "enqueue bounded session-retirement request",
                    self.request_session_retirement_if_due(policy, scope),
                );
            }
            return Ok((ArtifactSweepOutcome::no_work(true, None), 0));
        }
        let namespace = self.ensure_artifact_sweep_namespace()?;
        let closed_session_id = match scope {
            ArtifactSweepScope::ClosedSession(session_id) => Some(session_id),
            ArtifactSweepScope::Inline
            | ArtifactSweepScope::Drain
            | ArtifactSweepScope::FinishDrain
            | ArtifactSweepScope::AutomaticContinuation => None,
        };
        // Avoid reading cleanup policy on broker opens whose inline pass is
        // already spaced out. The original start still anchors the total cap.
        let cleanup_policy_snapshot = crate::AutoCleanupPolicy::load(self.main_root()).ok();
        let auto_remove_enabled = scope_runs_checkout_cleanup(scope)
            && cleanup_policy_snapshot
                .as_ref()
                .is_some_and(|policy| policy.auto_remove);
        let ignored_directory_policy = cleanup_policy_snapshot
            .as_ref()
            .filter(|policy| policy.ignored_directory_sweep && !policy.strict)
            .cloned();
        let checkout_cleanup_reserve =
            foreground_checkout_cleanup_reserve(budget_ms, scope, auto_remove_enabled);
        let deadlines = artifact_sweep_deadlines(
            budget_started_at,
            budget_ms,
            checkout_cleanup_reserve,
            discovery_deadline_override,
            removal_deadline_override,
            checkout_cleanup_deadline_override,
        );
        let discovery_deadline = deadlines.discovery;
        let removal_deadline = deadlines.removal;
        let checkout_cleanup_deadline = deadlines.checkout_cleanup;
        let deadline = discovery_deadline.min(removal_deadline);
        // This is one zero-timeout CAS row update. It is counted inside the
        // existing sweep budget and can be admitted while another worker owns
        // GcLock for cache work.
        let session_retirement_request = match self.request_session_retirement_if_due(policy, scope)
        {
            Ok(request) => request,
            Err(error) => {
                crate::warn_unrecorded(
                    "enqueue bounded session-retirement request",
                    Err::<(), _>(error),
                );
                None
            }
        };
        if !crate::AutoCleanupPolicy::artifact_sweep_allowed(self.main_root()) {
            // Strict mode pauses the artifact lane without consuming its pending
            // generation. Ignored-free checkouts may still satisfy their own
            // cleanup policy, under the same bounded lock/proof discipline.
            note_artifact_sweep_lane(ArtifactSweepLane::PausedByStrictCleanup);
            let auto_cleanup = if scope_runs_checkout_cleanup(scope) {
                if let Ok(_lock) = GcLock::acquire(self.main_root()) {
                    let report =
                        self.auto_remove_disposable_checkouts(Some(checkout_cleanup_deadline))?;
                    self.persist_auto_checkout_cleanup_request(scope, &report)?;
                    if report.retirement_deferred_reasons.is_empty()
                        && let Some(request_generation) = session_retirement_request
                    {
                        crate::warn_unrecorded(
                            "complete abandoned-session retirement request",
                            self.complete_session_retirement_request(request_generation),
                        );
                    }
                    if scope == ArtifactSweepScope::Inline {
                        self.artifact_sweep_meta_set(
                            ARTIFACT_SWEEP_PROGRESS_KEY,
                            &now.to_string(),
                        )?;
                    }
                    Some(report)
                } else {
                    None
                }
            } else {
                None
            };
            let outcome = ArtifactSweepOutcome::no_work(false, auto_cleanup);
            self.record_last_artifact_sweep_report(now, scope, &outcome);
            return Ok((outcome, 0));
        }
        // A concurrent GC owns the artifact namespace; skip rather than race.
        let Ok(_lock) = GcLock::acquire(&main_root) else {
            note_artifact_sweep_lane(ArtifactSweepLane::GcLockHeld);
            crate::phase_telemetry::add("artifact_sweep_gc_lock_held", Duration::ZERO);
            if closed_session_id.is_some() {
                // A just-closed session's build output is due now, under
                // `artifact_reclaim_days`, not when the closed-worktree grace
                // lets its checkout go. The pages below are the same for every
                // scope, so a durable request for another lap covers it: the
                // lock holder (normally the detached worker) re-reads the
                // request after its current lap, and any later broker open
                // admits a worker for it.
                crate::phase_telemetry::add(
                    "closed_session_artifact_reclaim_deferred_gc_locked",
                    Duration::ZERO,
                );
                crate::warn_unrecorded(
                    "request a sweep lap for build output deferred by a held GC lock",
                    self.persist_artifact_sweep_recovery_request(),
                );
            }
            return Ok((
                ArtifactSweepOutcome::no_work(
                    // An explicit sweep did not inspect the namespace and
                    // must remain retryable while another GC owns its lock.
                    closed_session_id.is_none()
                        && !matches!(
                            scope,
                            ArtifactSweepScope::AutomaticContinuation | ArtifactSweepScope::Drain
                        ),
                    None,
                ),
                0,
            ));
        };
        let live_sessions = self.store().live_sessions()?;
        let live = live_sessions
            .iter()
            .map(|session| session.id)
            .collect::<Vec<_>>();
        let live_worktrees = live_sessions
            .iter()
            .map(|session| PathBuf::from(&session.worktree_path))
            .collect::<Vec<_>>();
        let mut closed_cohort_index_failed = false;
        let closed_cohort_index_unresolved = if ignored_directory_policy.is_some() {
            let cohort_scan = {
                let _span = crate::phase_telemetry::span("artifact_sweep_cohort_scan");
                self.advance_cleanup_cohort_scan(Some(discovery_deadline))?
            };
            match cohort_scan {
                Some(state) if state.complete => {
                    closed_cohort_index_failed = state.unresolved_rows > 0;
                    state.unresolved_rows
                }
                Some(state) => {
                    closed_cohort_index_failed = true;
                    state.unresolved_rows
                }
                None => {
                    closed_cohort_index_failed = true;
                    0
                }
            }
        } else {
            0
        };
        let mut preparation_entries_reclaimed = 0usize;
        let mut preparation_cache_bytes_reclaimed = 0u64;
        let mut preparation_bytes_accounting_complete = true;
        let mut scan_completed = !closed_cohort_index_failed;
        if closed_session_id.is_none() {
            // Cache roots are shared across repositories and clones, while the
            // selected worktree roots belong to this repository. Recover
            // witnessed rotations from independently validated bindings, but
            // do not infer a complete cache consumer set from this repo alone.
            let storage_context = self.storage_context().clone();
            let mut cache_bindings = Vec::new();
            let mut bindings_fully_enumerated = true;
            {
                let _span = crate::phase_telemetry::span("artifact_sweep_cache_bindings");
                match storage_context.preparation_cache_root_binding() {
                    Ok(Some(binding)) => cache_bindings.push(binding),
                    Ok(None) => {}
                    Err(_) => bindings_fully_enumerated = false,
                }
                match self.worktree_volume_preparation_cache_root_bindings() {
                    Ok(bindings) => cache_bindings.extend(bindings),
                    Err(_) => bindings_fully_enumerated = false,
                }
            }
            cache_bindings.sort_by(|left, right| left.path.cmp(&right.path));
            cache_bindings.dedup_by(|left, right| left.path == right.path);
            let preparation_recovery_span =
                crate::phase_telemetry::span("artifact_sweep_cache_recovery");
            let preparation_sweep = match storage_context.host_resource_db_path.as_deref() {
                Some(resource_db_path) => {
                    crate::storage::recover_preparation_caches_for_bindings(
                        &cache_bindings,
                        resource_db_path,
                        deadline,
                        bindings_fully_enumerated,
                    )
                }
                None => crate::storage::PreparationCacheSweepReport {
                    entries_removed: 0,
                    bytes_reclaimed: 0,
                    filesystem_entries_reclaimed: 0,
                    complete: false,
                    coverage_deferral: Some(
                        crate::storage::PreparationCacheCoverageDeferral::CacheBindingsNotFullyEnumerated,
                    ),
                },
            };
            drop(preparation_recovery_span);
            preparation_entries_reclaimed = preparation_sweep.filesystem_entries_reclaimed;
            preparation_cache_bytes_reclaimed = preparation_sweep.bytes_reclaimed;
            preparation_bytes_accounting_complete = preparation_sweep.complete;
            scan_completed &= preparation_sweep.complete;
            if preparation_sweep.entries_removed > 0 {
                let payload = serde_json::json!({
                    "entries": preparation_sweep.entries_removed,
                    "bytes": preparation_sweep.bytes_reclaimed,
                    "urgency": format!("{urgency:?}"),
                    "complete": preparation_sweep.complete,
                })
                .to_string();
                self.store().append_event(
                    crate::events::BROKER_GC_PREPARATION_SWEPT,
                    None,
                    Some(&payload),
                )?;
            }
        }
        let mut removed = Vec::new();
        let mut entries_reclaimed = preparation_entries_reclaimed;
        let mut observed_logical_file_bytes = 0u64;
        let mut bytes_accounting_complete = preparation_bytes_accounting_complete;
        let mut eligible_worktree_seen = false;
        let cursor = self
            .artifact_sweep_meta_get(ARTIFACT_SWEEP_CURSOR_KEY)?
            .and_then(|value| value.parse::<i64>().ok())
            .unwrap_or(0);
        let mut last_visited = cursor;
        let mut pages = ClosedSessionPages::new(cursor, closed_session_id);
        let mut sessions = std::collections::VecDeque::new();
        let interrupted_value = self.artifact_sweep_meta_get(ARTIFACT_SWEEP_INTERRUPTED_KEY)?;
        let mut interrupted_paths_valid = true;
        let mut blocked_interrupted_paths = Vec::<BlockedInterruptedPath>::new();
        if closed_cohort_index_failed {
            blocked_interrupted_paths.push(BlockedInterruptedPath {
                path: None,
                reason: if closed_cohort_index_unresolved > 0 {
                    "closed_checkout_path_resolution_unavailable"
                } else {
                    "closed_checkout_cohort_index_unavailable"
                },
            });
        }
        let mut interrupted_paths = match decode_interrupted_paths(interrupted_value.as_deref()) {
            Ok(paths) => paths,
            Err(()) => {
                // Preserve malformed or over-cap state as a durable blocker.
                // Do not delete new trees while we cannot prove the queue has
                // room to remember a partial removal.
                interrupted_paths_valid = false;
                scan_completed = false;
                blocked_interrupted_paths.push(BlockedInterruptedPath {
                    path: None,
                    reason: "queue_invalid_or_oversized",
                });
                Vec::new()
            }
        };
        let ignored_directory_queue_value =
            self.artifact_sweep_meta_get(ARTIFACT_SWEEP_IGNORED_DIR_INTERRUPTED_KEY)?;
        let mut ignored_directory_queue_valid = true;
        let mut ignored_directory_paths = match decode_interrupted_ignored_directories(
            ignored_directory_queue_value.as_deref(),
        ) {
            Ok(paths) => paths,
            Err(()) => {
                ignored_directory_queue_valid = false;
                scan_completed = false;
                blocked_interrupted_paths.push(BlockedInterruptedPath {
                    path: None,
                    reason: "ignored_directory_queue_invalid_or_oversized",
                });
                Vec::new()
            }
        };
        if ignored_directory_queue_valid {
            let previous_paths = ignored_directory_paths.clone();
            let unavailable = prune_absent_interrupted_paths(&mut ignored_directory_paths);
            if !unavailable.is_empty() {
                scan_completed = false;
                blocked_interrupted_paths.extend(unavailable.into_iter().map(|path| {
                    BlockedInterruptedPath {
                        path: Some(path),
                        reason: "ignored_directory_metadata_unavailable",
                    }
                }));
            }
            if ignored_directory_paths != previous_paths
                && !persist_interrupted_ignored_directories(
                    self.store(),
                    &namespace,
                    &ignored_directory_paths,
                )?
            {
                ignored_directory_queue_valid = false;
                scan_completed = false;
                blocked_interrupted_paths.push(BlockedInterruptedPath {
                    path: None,
                    reason: "ignored_directory_queue_update_unavailable",
                });
            }
        }
        if !ignored_directory_paths.is_empty() && ignored_directory_policy.is_none() {
            scan_completed = false;
            blocked_interrupted_paths.extend(ignored_directory_paths.iter().map(|path| {
                BlockedInterruptedPath {
                    path: Some(path.clone()),
                    reason: "ignored_directory_sweep_disabled",
                }
            }));
        }
        let mut revoked_interrupted_paths = Vec::<RevokedInterruptedPath>::new();
        if interrupted_paths_valid {
            // A queued path containing `..` can never be a deletion witness.
            // Retire it before checking liveness or touching the referenced
            // filesystem path, so a malformed marker cannot poison recovery
            // while its session remains open.
            let structurally_revoked = interrupted_paths
                .iter()
                .filter(|path| has_parent_dir_component(Path::new(path)))
                .cloned()
                .collect::<Vec<_>>();
            if !structurally_revoked.is_empty() {
                let mut updated_paths = interrupted_paths.clone();
                updated_paths.retain(|path| !structurally_revoked.contains(path));
                if persist_interrupted_paths(self.store(), &namespace, &updated_paths)? {
                    interrupted_paths = updated_paths;
                    revoked_interrupted_paths.extend(structurally_revoked.into_iter().map(
                        |path| RevokedInterruptedPath {
                            path,
                            reason: "unsafe_path_components",
                            canonical_path: None,
                        },
                    ));
                } else {
                    interrupted_paths_valid = false;
                    scan_completed = false;
                    blocked_interrupted_paths.extend(structurally_revoked.into_iter().map(
                        |path| BlockedInterruptedPath {
                            path: Some(path),
                            reason: "queue_update_unavailable",
                        },
                    ));
                }
            }
        }
        if interrupted_paths_valid {
            let previous_paths = interrupted_paths.clone();
            let unavailable = prune_absent_interrupted_paths(&mut interrupted_paths);
            if !unavailable.is_empty() {
                scan_completed = false;
                blocked_interrupted_paths.extend(unavailable.into_iter().map(|path| {
                    BlockedInterruptedPath {
                        path: Some(path),
                        reason: "metadata_unavailable",
                    }
                }));
            }
            if interrupted_paths != previous_paths
                && !persist_interrupted_paths(self.store(), &namespace, &interrupted_paths)?
            {
                interrupted_paths_valid = false;
                scan_completed = false;
                blocked_interrupted_paths.push(BlockedInterruptedPath {
                    path: None,
                    reason: "queue_update_unavailable",
                });
            }
        }
        blocked_interrupted_paths.extend(
            interrupted_paths
                .iter()
                .filter(|path| {
                    let path = Path::new(path);
                    live_worktrees.iter().any(|root| path.starts_with(root))
                })
                .map(|path| BlockedInterruptedPath {
                    path: Some(path.clone()),
                    reason: "live_session",
                }),
        );
        let mut visited_any = false;
        let mut lap_exhausted = false;
        loop {
            // Checked before the session is taken, so the cursor names the
            // last session actually visited and the next pass starts here.
            // The first session is always visited: a budget spent before the
            // loop must still buy ground, or a backlog never converges.
            if visited_any && check_deadline(Some(discovery_deadline)) {
                scan_completed = false;
                break;
            }
            if sessions.is_empty() {
                let _span = crate::phase_telemetry::span("artifact_sweep_session_page");
                sessions.extend(pages.next_page(self.store())?);
            }
            let Some(session) = sessions.pop_front() else {
                // The pages ran out: no budget stopped this walk.
                lap_exhausted = true;
                break;
            };
            crate::phase_telemetry::add("artifact_sweep_sessions_visited", Duration::ZERO);
            visited_any = true;
            last_visited = session.id;
            let mut session_scan_complete = true;
            let root = PathBuf::from(&session.worktree_path);
            if live.contains(&session.id) {
                continue;
            }
            let closed_at = session.closed_at.unwrap_or(session.updated_at);
            if days_between(now, closed_at) < policy.artifact_reclaim_days {
                continue;
            }
            let sheltered = overlaps_live_worktree(&root, &live_worktrees);
            if sheltered {
                blocked_interrupted_paths.push(BlockedInterruptedPath {
                    path: Some(root.to_string_lossy().into_owned()),
                    reason: "live_session",
                });
                // Retention is a deferral, not completion: revisit this
                // closed checkout after its live alias releases ownership.
                scan_completed = false;
                continue;
            }
            let expected_ignored_cohort = if ignored_directory_policy.is_some() {
                let cohort = if closed_cohort_index_failed {
                    None
                } else {
                    let _span = crate::phase_telemetry::span("artifact_sweep_cohort_lookup");
                    self.closed_artifact_checkout_cohort_for_session(
                        session.id,
                        &root,
                        Some(discovery_deadline),
                    )?
                };
                if cohort
                    .as_ref()
                    .is_some_and(|cohort| cohort.owner_session_id() != session.id)
                {
                    // The canonical group is processed once at its spawned
                    // owner row, regardless of how many closed aliases name it.
                    continue;
                }
                cohort
            } else {
                None
            };
            match std::fs::symlink_metadata(&root) {
                Ok(metadata) if metadata.file_type().is_dir() => {}
                Ok(_) => {
                    // A present non-directory root may be a replacement or a
                    // symlink. Keep interrupted intent and never follow it.
                    blocked_interrupted_paths.push(BlockedInterruptedPath {
                        path: Some(root.to_string_lossy().into_owned()),
                        reason: "worktree_root_replaced",
                    });
                    scan_completed = false;
                    continue;
                }
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                    // An absent worktree proves its queued descendants are
                    // absent too. Retire only those intents; no replacement
                    // path is opened or removed.
                    let mut sweep_writer = ScopedArtifactSweepWriter {
                        store: self.store(),
                        namespace: &namespace,
                    };
                    if !revoke_interrupted_paths_under_root(
                        &mut sweep_writer,
                        &mut interrupted_paths,
                        &mut interrupted_paths_valid,
                        &root,
                        "worktree_root_absent",
                        &mut revoked_interrupted_paths,
                        &mut blocked_interrupted_paths,
                    )? {
                        scan_completed = false;
                    }
                    continue;
                }
                Err(_) => {
                    blocked_interrupted_paths.push(BlockedInterruptedPath {
                        path: Some(root.to_string_lossy().into_owned()),
                        reason: "worktree_metadata_unavailable",
                    });
                    scan_completed = false;
                    continue;
                }
            }
            // A reused checkout keeps one row per session that held it. The
            // removal below only ever acts for a retained (`closed`) row, so
            // walking the folder for a row already cleaned cannot end in one:
            // the retained row gets its own visit. An interrupted removal
            // under the folder is still judged, and so is the opt-in ignored
            // directory sweep, which acts for a whole cohort.
            if session.cleanup_state == crate::SessionCleanupState::Cleaned
                && ignored_directory_policy.is_none()
                && interrupted_paths_valid
                && !interrupted_paths
                    .iter()
                    .any(|path| Path::new(path.as_str()).starts_with(&root))
            {
                crate::phase_telemetry::add("artifact_sweep_cleaned_row_skipped", Duration::ZERO);
                continue;
            }
            let ownership = {
                let _span = crate::phase_telemetry::span("artifact_sweep_ownership_proof");
                let _git_deadline = crate::git::limit_git_until(discovery_deadline);
                self.is_broker_owned_worktree_checked(&session, &root)
            };
            match ownership {
                Ok(true) => {}
                Ok(false) => {
                    let mut sweep_writer = ScopedArtifactSweepWriter {
                        store: self.store(),
                        namespace: &namespace,
                    };
                    if !revoke_interrupted_paths_under_root(
                        &mut sweep_writer,
                        &mut interrupted_paths,
                        &mut interrupted_paths_valid,
                        &root,
                        "worktree_ownership_revoked",
                        &mut revoked_interrupted_paths,
                        &mut blocked_interrupted_paths,
                    )? {
                        scan_completed = false;
                    }
                    continue;
                }
                Err(_) => {
                    blocked_interrupted_paths.push(BlockedInterruptedPath {
                        path: Some(root.to_string_lossy().into_owned()),
                        reason: "worktree_ownership_unavailable",
                    });
                    scan_completed = false;
                    continue;
                }
            }
            let checkout_result = {
                let _span = crate::phase_telemetry::span("artifact_sweep_git_discover");
                let _git_deadline = crate::git::limit_git_until(discovery_deadline);
                GitRepo::discover(&root)
            };
            let checkout = match checkout_result {
                Ok(checkout) => checkout,
                Err(_) => {
                    // Git discovery is part of the proof that the candidate
                    // belongs to this checkout. A timeout or any other
                    // failure leaves the session unclassified, so retain the
                    // unfinished pass, then let later sessions make progress.
                    blocked_interrupted_paths.push(BlockedInterruptedPath {
                        path: Some(root.to_string_lossy().into_owned()),
                        reason: "git_discovery_unavailable",
                    });
                    scan_completed = false;
                    continue;
                }
            };
            eligible_worktree_seen = true;
            let mut ignored_directory_discovery = None;
            let mut ignored_directory_candidates = BTreeSet::new();
            let mut ignored_directory_discovery_complete = true;
            if let Some(cleanup_policy) = ignored_directory_policy.as_ref() {
                let ignored_discovery_span =
                    crate::phase_telemetry::span("artifact_sweep_ignored_discovery");
                let ignored_discovery_result = discover_ignored_directory_roots_bounded(
                    &root,
                    &checkout,
                    &policy.artefact_directories,
                    discovery_deadline,
                    discovery_entry_budget,
                );
                drop(ignored_discovery_span);
                match ignored_discovery_result {
                    Ok(discovery) => {
                        ignored_directory_discovery_complete = discovery.complete;
                        if expected_ignored_cohort.is_some()
                            && ignored_directory_sweep_policy_allows_checkout(cleanup_policy, &root)
                        {
                            ignored_directory_candidates
                                .extend(discovery.generic_roots.iter().cloned());
                            for queued in &ignored_directory_paths {
                                let queued_path = PathBuf::from(queued);
                                if !queued_path.starts_with(&root) {
                                    continue;
                                }
                                let relative = repo_relative(&root, &queued_path);
                                if relative.as_deref().is_some_and(|relative| {
                                    ignored_listing_has_directory_root(&discovery.entries, relative)
                                }) {
                                    ignored_directory_candidates.insert(queued_path);
                                } else if std::fs::symlink_metadata(&queued_path).is_ok() {
                                    blocked_interrupted_paths.push(BlockedInterruptedPath {
                                        path: Some(queued.clone()),
                                        reason: "ignored_directory_not_currently_opaque",
                                    });
                                    ignored_directory_discovery_complete = false;
                                }
                            }
                        } else if !discovery.generic_roots.is_empty() {
                            let reason = if expected_ignored_cohort.is_some() {
                                "checkout_pinned_by_cleanup_policy"
                            } else {
                                "closed_checkout_cohort_unavailable"
                            };
                            for path in &discovery.generic_roots {
                                blocked_interrupted_paths.push(BlockedInterruptedPath {
                                    path: Some(path.to_string_lossy().into_owned()),
                                    reason,
                                });
                            }
                            ignored_directory_discovery_complete = false;
                        }
                        ignored_directory_discovery = Some(discovery);
                    }
                    Err(()) => {
                        blocked_interrupted_paths.push(BlockedInterruptedPath {
                            path: Some(root.to_string_lossy().into_owned()),
                            reason: "ignored_directory_listing_unavailable",
                        });
                        ignored_directory_discovery_complete = false;
                        session_scan_complete = false;
                    }
                }
            }
            let artifact_walk_span = crate::phase_telemetry::span("artifact_sweep_artifact_walk");
            let discovery = match ignored_directory_discovery.as_ref() {
                Some(ignored) => collect_artifact_dirs_bounded_with_opaque_ignored_roots(
                    &root,
                    &policy.artefact_directories,
                    &ignored.opaque_roots,
                    discovery_deadline,
                    discovery_entry_budget.saturating_sub(ignored.entries_examined),
                ),
                None if ignored_directory_policy.is_some() => BoundedArtifactDiscovery {
                    classified: Vec::new(),
                    complete: false,
                    entries_examined: 0,
                    depth_limited: false,
                },
                None => collect_artifact_dirs_bounded(
                    &root,
                    &policy.artefact_directories,
                    discovery_deadline,
                    discovery_entry_budget,
                ),
            };
            drop(artifact_walk_span);
            let discovery_complete = discovery.complete && ignored_directory_discovery_complete;
            let mut found = discovery.classified;
            // Interrupted trees are injected ahead of newly discovered caches:
            // after partial removal their original witness may be gone, but
            // their exact path remains safe to resume after fresh validation.
            let mut pending_in_worktree = Vec::new();
            let mut revoked_in_worktree = Vec::new();
            for path in interrupted_paths
                .iter()
                .map(|path| PathBuf::from(path.as_str()))
                .filter(|path| path.starts_with(&root))
            {
                match interrupted_tree_state(&root, &path, &policy.artefact_directories) {
                    InterruptedTreeState::Resume => pending_in_worktree.push(path),
                    InterruptedTreeState::Revoked(reason) => {
                        if interrupted_paths_valid {
                            let path = path.to_string_lossy().into_owned();
                            revoked_in_worktree.push(RevokedInterruptedPath {
                                canonical_path: std::fs::canonicalize(&path).ok(),
                                path,
                                reason,
                            });
                        } else {
                            blocked_interrupted_paths.push(BlockedInterruptedPath {
                                path: Some(path.to_string_lossy().into_owned()),
                                reason: "queue_unavailable_for_revocation",
                            });
                            session_scan_complete = false;
                        }
                    }
                    InterruptedTreeState::Blocked(reason) => {
                        blocked_interrupted_paths.push(BlockedInterruptedPath {
                            path: Some(path.to_string_lossy().into_owned()),
                            reason,
                        });
                        session_scan_complete = false;
                    }
                    InterruptedTreeState::Unavailable(reason) => {
                        // Without a trustworthy queue write, or when the
                        // filesystem cannot be inspected, preserve the marker
                        // and keep the pass incomplete.
                        blocked_interrupted_paths.push(BlockedInterruptedPath {
                            path: Some(path.to_string_lossy().into_owned()),
                            reason,
                        });
                        session_scan_complete = false;
                    }
                }
            }
            let revoked_targets = revoked_in_worktree
                .iter()
                .filter_map(|revoked| revoked.canonical_path.clone())
                .collect::<BTreeSet<_>>();
            let revoked_paths = revoked_in_worktree
                .iter()
                .map(|revoked| PathBuf::from(&revoked.path))
                .collect::<BTreeSet<_>>();
            if !revoked_in_worktree.is_empty() {
                let revoked_paths = revoked_in_worktree
                    .iter()
                    .map(|revoked| revoked.path.as_str())
                    .collect::<BTreeSet<_>>();
                let mut updated_paths = interrupted_paths.clone();
                updated_paths.retain(|path| !revoked_paths.contains(path.as_str()));
                if persist_interrupted_paths(self.store(), &namespace, &updated_paths)? {
                    interrupted_paths = updated_paths;
                    revoked_interrupted_paths.extend(revoked_in_worktree);
                } else {
                    interrupted_paths_valid = false;
                    session_scan_complete = false;
                    blocked_interrupted_paths.extend(revoked_in_worktree.iter().map(|revoked| {
                        BlockedInterruptedPath {
                            path: Some(revoked.path.clone()),
                            reason: "queue_update_unavailable",
                        }
                    }));
                }
            }
            found.retain(|dir| !pending_in_worktree.contains(dir));
            found.retain(|dir| !revoked_paths.contains(dir));
            found.retain(|dir| {
                std::fs::canonicalize(dir)
                    .ok()
                    .is_none_or(|canonical| !revoked_targets.contains(&canonical))
            });
            if !pending_in_worktree.is_empty() {
                crate::phase_telemetry::add(
                    "artifact_sweep_interrupted_paths_resume_attempted",
                    Duration::ZERO,
                );
            }
            pending_in_worktree.extend(found);
            let mut found = pending_in_worktree;
            if !ignored_directory_candidates.is_empty() {
                found.retain(|dir| {
                    !ignored_directory_candidates
                        .iter()
                        .any(|ignored_root| dir.starts_with(ignored_root))
                });
                if let Some(cleanup_policy) = ignored_directory_policy.as_ref() {
                    let _span = crate::phase_telemetry::span("artifact_sweep_ignored_reclaim");
                    let ignored_progress = self.reclaim_ignored_directory_roots_under_claims(
                        &root,
                        expected_ignored_cohort.as_ref(),
                        &ignored_directory_candidates,
                        &namespace,
                        &mut ignored_directory_paths,
                        &mut ignored_directory_queue_valid,
                        cleanup_policy,
                        removal_deadline,
                        &mut blocked_interrupted_paths,
                        &mut removed,
                    )?;
                    entries_reclaimed =
                        entries_reclaimed.saturating_add(ignored_progress.entries_reclaimed);
                    observed_logical_file_bytes = observed_logical_file_bytes
                        .saturating_add(ignored_progress.observed_logical_file_bytes);
                    bytes_accounting_complete &= ignored_progress.bytes_accounting_complete;
                    if !ignored_progress.complete {
                        session_scan_complete = false;
                    }
                }
            }
            for dir in found {
                let Some(relative) = repo_relative(&root, &dir) else {
                    blocked_interrupted_paths.push(BlockedInterruptedPath {
                        path: Some(dir.to_string_lossy().into_owned()),
                        reason: "path_not_repository_relative",
                    });
                    session_scan_complete = false;
                    continue;
                };
                let ignored = {
                    let _span = crate::phase_telemetry::span("artifact_sweep_git_ignore_check");
                    let _git_deadline = crate::git::limit_git_until(discovery_deadline);
                    checkout.path_is_ignored_checked(&relative)
                };
                let ignored = match ignored {
                    Ok(ignored) => ignored,
                    Err(_) => {
                        // A Git failure (including a shorter configured Git
                        // timeout) leaves this candidate unclassified. Do not
                        // advance the recovery generation on that basis.
                        blocked_interrupted_paths.push(BlockedInterruptedPath {
                            path: Some(dir.to_string_lossy().into_owned()),
                            reason: "git_ignore_check_unavailable",
                        });
                        session_scan_complete = false;
                        break;
                    }
                };
                let dir_key = dir.to_string_lossy().into_owned();
                let resuming = interrupted_paths.iter().any(|path| path == &dir_key);
                if !ignored {
                    if resuming {
                        if interrupted_paths_valid {
                            let mut updated_paths = interrupted_paths.clone();
                            updated_paths.retain(|path| path != &dir_key);
                            if persist_interrupted_paths(self.store(), &namespace, &updated_paths)?
                            {
                                interrupted_paths = updated_paths;
                                revoked_interrupted_paths.push(RevokedInterruptedPath {
                                    canonical_path: std::fs::canonicalize(&dir).ok(),
                                    path: dir_key,
                                    reason: "no_longer_git_ignored",
                                });
                            } else {
                                interrupted_paths_valid = false;
                                blocked_interrupted_paths.push(BlockedInterruptedPath {
                                    path: Some(dir_key),
                                    reason: "queue_update_unavailable",
                                });
                                session_scan_complete = false;
                            }
                        } else {
                            session_scan_complete = false;
                        }
                    }
                    continue;
                }
                if !interrupted_paths_valid {
                    session_scan_complete = false;
                    continue;
                }
                // A strict-policy switch revokes automatic deletion, including
                // resuming a previously authorized partial artifact removal.
                if !crate::AutoCleanupPolicy::artifact_sweep_allowed(self.main_root()) {
                    blocked_interrupted_paths.push(BlockedInterruptedPath {
                        path: Some(dir_key),
                        reason: "cleanup_policy_requires_manual_removal",
                    });
                    session_scan_complete = false;
                    continue;
                }
                // These earlier checks remain the cleanup authority. The
                // reclaimer is an additional exclusion for cooperating B1
                // producers; unknown markers and unsupported targets retain
                // the cache. Check both sides of its bounded filesystem work
                // so it cannot start deletion after the sweep budget expires.
                if check_deadline(Some(removal_deadline)) {
                    blocked_interrupted_paths.push(BlockedInterruptedPath {
                        path: Some(dir_key),
                        reason: "removal_budget_expired_before_admission",
                    });
                    session_scan_complete = false;
                    continue;
                }
                let _lifecycle_claim = match self.try_claim_worktree_lifecycle("gc") {
                    Ok(Some(claim)) => claim,
                    Ok(None) => {
                        blocked_interrupted_paths.push(BlockedInterruptedPath {
                            path: Some(dir_key),
                            reason: "worktree_lifecycle_contended",
                        });
                        session_scan_complete = false;
                        continue;
                    }
                    Err(_) => {
                        blocked_interrupted_paths.push(BlockedInterruptedPath {
                            path: Some(dir_key),
                            reason: "worktree_lifecycle_unavailable",
                        });
                        session_scan_complete = false;
                        continue;
                    }
                };
                let current_session = self.store().session(session.id)?;
                if !current_session.status.is_closed()
                    || current_session.cleanup_state != crate::SessionCleanupState::Closed
                    || current_session.worktree_path != session.worktree_path
                    || current_session.branch != session.branch
                    || current_session.origin != session.origin
                    || current_session.updated_at != session.updated_at
                {
                    // A row that was not retained when the pass read it stays
                    // so; only a change during the pass is worth a retry soon.
                    let reason = if session.cleanup_state == crate::SessionCleanupState::Closed {
                        "closed_checkout_session_changed"
                    } else {
                        "closed_checkout_not_retained"
                    };
                    blocked_interrupted_paths.push(BlockedInterruptedPath {
                        path: Some(dir_key),
                        reason,
                    });
                    session_scan_complete = false;
                    continue;
                }
                let owned = {
                    let _git_deadline = crate::git::limit_git_until(removal_deadline);
                    self.is_broker_owned_worktree_checked(&current_session, &root)
                };
                if !matches!(owned, Ok(true))
                    || self
                        .refuse_live_checkout_until(session.id, &root, removal_deadline)
                        .is_err()
                {
                    blocked_interrupted_paths.push(BlockedInterruptedPath {
                        path: Some(dir_key),
                        reason: "closed_checkout_ownership_or_live_alias_changed",
                    });
                    session_scan_complete = false;
                    continue;
                }
                let artifact_use_reclaimer =
                    match crate::file_lock::artifact_use::try_artifact_use_reclaimer(
                        &main_root, &root,
                    ) {
                        Ok(crate::file_lock::artifact_use::ArtifactUseReclaimTry::Acquired(
                            reclaimer,
                        )) => reclaimer,
                        Ok(crate::file_lock::artifact_use::ArtifactUseReclaimTry::Blocked(
                            block,
                        )) => {
                            let reason = match block {
                            crate::file_lock::artifact_use::ArtifactUseReclaimBlock::Contended => {
                                "artifact_use_contended"
                            }
                            crate::file_lock::artifact_use::ArtifactUseReclaimBlock::UnknownProducer {
                                ..
                            } => "artifact_use_unknown_producer",
                            crate::file_lock::artifact_use::ArtifactUseReclaimBlock::ProtocolUnavailable => {
                                "artifact_use_protocol_unavailable"
                            }
                        };
                            blocked_interrupted_paths.push(BlockedInterruptedPath {
                                path: Some(dir_key),
                                reason,
                            });
                            session_scan_complete = false;
                            continue;
                        }
                        Err(_) => {
                            blocked_interrupted_paths.push(BlockedInterruptedPath {
                                path: Some(dir_key),
                                reason: "artifact_use_inventory_unavailable",
                            });
                            session_scan_complete = false;
                            continue;
                        }
                    };
                if check_deadline(Some(removal_deadline)) {
                    blocked_interrupted_paths.push(BlockedInterruptedPath {
                        path: Some(dir_key),
                        reason: "removal_budget_expired_after_admission",
                    });
                    session_scan_complete = false;
                    drop(artifact_use_reclaimer);
                    continue;
                }
                // Keep the exclusive reservation alive through the durable
                // interrupted-path update below, then release it before the
                // next checkout key is considered.
                let _artifact_use_reclaimer = artifact_use_reclaimer;
                if !resuming {
                    let mut updated_paths = interrupted_paths.clone();
                    updated_paths.push(dir_key.clone());
                    if encode_interrupted_paths(&updated_paths).is_none() {
                        // The queue is deliberately finite. Leave this cache
                        // intact and let a later pass retry after older paths
                        // have completed; never unlink without a recovery key.
                        blocked_interrupted_paths.push(BlockedInterruptedPath {
                            path: Some(dir_key),
                            reason: "queue_capacity_exceeded",
                        });
                        session_scan_complete = false;
                        continue;
                    }
                    if !persist_interrupted_paths(self.store(), &namespace, &updated_paths)? {
                        blocked_interrupted_paths.push(BlockedInterruptedPath {
                            path: Some(dir_key),
                            reason: "queue_update_unavailable",
                        });
                        session_scan_complete = false;
                        continue;
                    }
                    interrupted_paths = updated_paths;
                }
                let deferrable =
                    artifact_witness_for_with_extras(&dir, &policy.artefact_directories)
                        .and_then(ArtifactWitness::deferrable_entry);
                let removal_result = {
                    let mut before_mutation = || {
                        #[cfg(test)]
                        {
                            tests::before_gc_artifact_removal_mutation(&dir)
                        }
                        #[cfg(not(test))]
                        {
                            Ok(())
                        }
                    };
                    remove_condemned_tree_with_progress_and_observed_file_bytes_and_guard(
                        &dir,
                        deferrable,
                        Some(removal_deadline),
                        &mut before_mutation,
                    )
                };
                match removal_result {
                    Ok((TreeRemoval::Complete, count, bytes)) => {
                        entries_reclaimed = entries_reclaimed.saturating_add(count);
                        observed_logical_file_bytes =
                            observed_logical_file_bytes.saturating_add(bytes);
                        let mut updated_paths = interrupted_paths.clone();
                        updated_paths.retain(|path| path != &dir_key);
                        match persist_interrupted_paths(self.store(), &namespace, &updated_paths) {
                            Ok(true) => interrupted_paths = updated_paths,
                            Ok(false) | Err(_) => {
                                // The cache is gone, but retain the old queue
                                // entry and retry its absence proof next time.
                                blocked_interrupted_paths.push(BlockedInterruptedPath {
                                    path: Some(dir_key.clone()),
                                    reason: "queue_update_unavailable",
                                });
                                session_scan_complete = false;
                            }
                        }
                        removed.push(dir_key);
                    }
                    // The path was durably queued before any unlink. The next
                    // pass will retry it even if removal consumed its witness.
                    Ok((TreeRemoval::Interrupted, count, bytes)) => {
                        entries_reclaimed = entries_reclaimed.saturating_add(count);
                        observed_logical_file_bytes =
                            observed_logical_file_bytes.saturating_add(bytes);
                        session_scan_complete = false;
                    }
                    Err(error) => {
                        entries_reclaimed =
                            entries_reclaimed.saturating_add(error.entries_reclaimed);
                        bytes_accounting_complete = false;
                        blocked_interrupted_paths.push(BlockedInterruptedPath {
                            path: Some(dir_key),
                            reason: "removal_unavailable",
                        });
                        session_scan_complete = false;
                    }
                }
                // A busy host deleter slot ends the pass too: the next pass
                // retries after the worker's short gap instead of each
                // directory waiting for the slot under the GC lock.
                if check_deadline(Some(discovery_deadline))
                    || check_deadline(Some(removal_deadline))
                    || unattended_pacing::host_deleter_busy_this_pass()
                {
                    session_scan_complete = false;
                    break;
                }
            }
            if !discovery_complete {
                // This worktree is not fully classified. Keep the pass
                // explicitly incomplete, but rotate beyond it so a broad
                // early session cannot starve every later closed session.
                session_scan_complete = false;
            }
            if !session_scan_complete {
                scan_completed = false;
            }
        }
        // A remembered path outside every known session root no longer has
        // broker deletion authority. Retire just that marker; never follow or
        // remove the external path itself. Include live roots so a cache that
        // became active remains queued for a later closed-session pass.
        if interrupted_paths_valid && !interrupted_paths.is_empty() {
            let known_worktrees = self
                .store()
                .session_worktree_paths()?
                .into_iter()
                .map(PathBuf::from)
                .collect::<Vec<_>>();
            let outside_managed_worktrees = interrupted_paths
                .iter()
                .filter(|path| {
                    let path = Path::new(path);
                    !known_worktrees.iter().any(|root| path.starts_with(root))
                })
                .cloned()
                .collect::<BTreeSet<_>>();
            if !outside_managed_worktrees.is_empty() {
                let mut updated_paths = interrupted_paths.clone();
                updated_paths.retain(|path| !outside_managed_worktrees.contains(path));
                if persist_interrupted_paths(self.store(), &namespace, &updated_paths)? {
                    interrupted_paths = updated_paths;
                    revoked_interrupted_paths.extend(outside_managed_worktrees.into_iter().map(
                        |path| RevokedInterruptedPath {
                            path,
                            reason: "outside_managed_worktrees",
                            canonical_path: None,
                        },
                    ));
                } else {
                    interrupted_paths_valid = false;
                    scan_completed = false;
                    blocked_interrupted_paths.extend(outside_managed_worktrees.iter().map(
                        |path| BlockedInterruptedPath {
                            path: Some(path.clone()),
                            reason: "queue_update_unavailable",
                        },
                    ));
                }
            }
        }
        if ignored_directory_queue_valid && !ignored_directory_paths.is_empty() {
            let known_worktrees = self
                .store()
                .session_worktree_paths()?
                .into_iter()
                .map(PathBuf::from)
                .collect::<Vec<_>>();
            let outside_managed_worktrees = ignored_directory_paths
                .iter()
                .filter(|path| {
                    let path = Path::new(path);
                    !known_worktrees.iter().any(|root| path.starts_with(root))
                })
                .cloned()
                .collect::<BTreeSet<_>>();
            if !outside_managed_worktrees.is_empty() {
                let mut updated_paths = ignored_directory_paths.clone();
                updated_paths.retain(|path| !outside_managed_worktrees.contains(path));
                if persist_interrupted_ignored_directories(
                    self.store(),
                    &namespace,
                    &updated_paths,
                )? {
                    ignored_directory_paths = updated_paths;
                    revoked_interrupted_paths.extend(outside_managed_worktrees.into_iter().map(
                        |path| RevokedInterruptedPath {
                            path,
                            reason: "outside_managed_worktrees",
                            canonical_path: None,
                        },
                    ));
                } else {
                    ignored_directory_queue_valid = false;
                    scan_completed = false;
                    blocked_interrupted_paths.extend(outside_managed_worktrees.iter().map(
                        |path| BlockedInterruptedPath {
                            path: Some(path.clone()),
                            reason: "ignored_directory_queue_update_unavailable",
                        },
                    ));
                }
            }
        }
        if !ignored_directory_paths.is_empty() {
            scan_completed = false;
        }
        if ignored_directory_queue_valid
            && !persist_interrupted_ignored_directories(
                self.store(),
                &namespace,
                &ignored_directory_paths,
            )?
        {
            scan_completed = false;
        }
        if !interrupted_paths.is_empty() {
            // A full directory lap is not complete while a path remains
            // blocked or incompletely removed, including a path from a
            // session not visited in this bounded pass.
            scan_completed = false;
        }
        if interrupted_paths_valid
            && !persist_interrupted_paths(self.store(), &namespace, &interrupted_paths)?
        {
            scan_completed = false;
        }
        // Only a completed lap consumes the cadence window. Incomplete work
        // keeps the durable request/cursor pending; inline spacing limits how
        // often ordinary broker opens retry a blocked path.
        if let Some(session_id) = closed_session_id {
            if !scan_completed {
                // Retry this session first on the next ordinary broker open.
                self.artifact_sweep_meta_set(
                    ARTIFACT_SWEEP_CURSOR_KEY,
                    &session_id.saturating_sub(1).to_string(),
                )?;
                // The cursor jumped: the worker's lap starts over from here.
                self.artifact_sweep_meta_set(ARTIFACT_SWEEP_EMPTY_LAP_KEY, "")?;
                self.artifact_sweep_meta_set(ARTIFACT_SWEEP_STAMP_KEY, "0")?;
            }
        } else {
            if eligible_worktree_seen && scan_completed {
                self.artifact_sweep_meta_set(ARTIFACT_SWEEP_STAMP_KEY, &now.to_string())?;
            }
            // A finished lap starts the next one from the top; an interrupted pass
            // remembers where it stopped so the next one advances instead of
            // re-walking what it already cleared, and when, so broker opens
            // space their continuations instead of each paying a budget.
            if scan_completed {
                self.artifact_sweep_meta_set(ARTIFACT_SWEEP_CURSOR_KEY, "0")?;
                self.artifact_sweep_meta_set(ARTIFACT_SWEEP_PROGRESS_KEY, "0")?;
            } else {
                self.artifact_sweep_meta_set(ARTIFACT_SWEEP_CURSOR_KEY, &last_visited.to_string())?;
                self.artifact_sweep_meta_set(ARTIFACT_SWEEP_PROGRESS_KEY, &now.to_string())?;
            }
        }
        blocked_interrupted_paths.sort_by(|left, right| {
            left.path
                .cmp(&right.path)
                .then_with(|| left.reason.cmp(right.reason))
        });
        blocked_interrupted_paths.dedup();
        let blocker_summary = summarize_artifact_sweep_blockers(&blocked_interrupted_paths);
        let omitted_blocked_diagnostics = blocker_summary.omitted_examples > 0;
        let mut blocked = blocker_summary
            .examples
            .iter()
            .map(|blocked| {
                serde_json::json!({
                    "path": blocked.path,
                    "reason": blocked.reason,
                })
            })
            .collect::<Vec<_>>();
        if omitted_blocked_diagnostics {
            blocked.push(serde_json::json!({
                "path": null,
                "reason": "additional_blockers_omitted",
            }));
        }
        let blocked_json = serde_json::Value::Array(blocked.clone()).to_string();
        let blocked_state = if blocked_interrupted_paths.is_empty() {
            String::new()
        } else {
            blocked_json.clone()
        };
        let previous_blocked_state =
            self.artifact_sweep_meta_get(ARTIFACT_SWEEP_BLOCKED_PATHS_KEY)?;
        let blocked_state_changed =
            previous_blocked_state.as_deref().unwrap_or("") != blocked_state;
        if !removed.is_empty() || !revoked_interrupted_paths.is_empty() || blocked_state_changed {
            let mut revoked_interrupted_paths = revoked_interrupted_paths;
            revoked_interrupted_paths.sort_by(|left, right| {
                left.path
                    .cmp(&right.path)
                    .then_with(|| left.reason.cmp(right.reason))
            });
            revoked_interrupted_paths.dedup();
            let revoked = revoked_interrupted_paths
                .iter()
                .map(|revoked| {
                    serde_json::json!({
                        "path": bounded_artifact_diagnostic_path(&revoked.path),
                        "reason": revoked.reason,
                    })
                })
                .collect::<Vec<_>>();
            let payload = serde_json::json!({
                "directories": removed.len(),
                "idle_days": policy.artifact_reclaim_days,
                "closed_session_directories": removed.len(),
                "idle_open_session_directories": 0,
                "idle_session_artifact_hours": policy.idle_session_artifact_hours,
                "complete": scan_completed,
                "revoked_interrupted_paths": revoked,
                "blocked_interrupted_paths": blocked,
            })
            .to_string();
            self.store().append_event(
                crate::events::BROKER_GC_ARTIFACTS_SWEPT,
                None,
                Some(&payload),
            )?;
        }
        if blocked_state_changed {
            self.artifact_sweep_meta_set(ARTIFACT_SWEEP_BLOCKED_PATHS_KEY, &blocked_state)?;
        }
        // Whole checkouts go after their caches, under the same lock and
        // budget, and only on the general sweep: the targeted pass after a
        // close is about one session's build output (#588). Its failure must
        // not stop the sweep any more than the sweep's may stop a command.
        let auto_cleanup = if closed_session_id.is_none() && scope_runs_checkout_cleanup(scope) {
            let checkout_cleanup_span =
                crate::phase_telemetry::span("artifact_sweep_checkout_cleanup");
            let cleanup_result =
                self.auto_remove_disposable_checkouts(Some(checkout_cleanup_deadline));
            drop(checkout_cleanup_span);
            match cleanup_result {
                Ok(report) => {
                    // This runs under the sweep's GC lock. A detached cleanup
                    // pass holds that same lock through generation completion,
                    // so an ordinary deferral cannot race a stale completion.
                    crate::warn_unrecorded(
                        "persist deferred automatic checkout cleanup request",
                        self.persist_auto_checkout_cleanup_request(scope, &report),
                    );
                    if report.retirement_deferred_reasons.is_empty()
                        && let Some(request_generation) = session_retirement_request
                    {
                        crate::warn_unrecorded(
                            "complete abandoned-session retirement request",
                            self.complete_session_retirement_request(request_generation),
                        );
                    }
                    Some(report)
                }
                Err(error) => {
                    crate::warn_unrecorded(
                        "run bounded automatic checkout cleanup",
                        Err::<(), _>(error),
                    );
                    None
                }
            }
        } else {
            None
        };
        let outcome = ArtifactSweepOutcome {
            directories_reclaimed: removed.len(),
            entries_reclaimed,
            observed_logical_file_bytes,
            preparation_cache_bytes_reclaimed,
            bytes_accounting_complete,
            blockers: blocker_summary,
            complete: scan_completed,
            auto_cleanup,
            lap_exhausted: lap_exhausted && !scan_completed,
        };
        if lap_exhausted && !scan_completed {
            crate::phase_telemetry::add("artifact_sweep_lap_exhausted_incomplete", Duration::ZERO);
            // Interrupted removals still queued after every session was
            // examined, and the blockers that held them back.
            for _ in 0..interrupted_paths.len().min(1_000) {
                crate::phase_telemetry::add(
                    "artifact_sweep_interrupted_paths_still_queued",
                    Duration::ZERO,
                );
            }
        }
        self.record_last_artifact_sweep_report(now, scope, &outcome);
        Ok((outcome, entries_reclaimed))
    }

    /// Apply or resume an authorized plan. A budget is used by amortized
    /// maintenance; `None` runs until completion or a concrete artifact
    /// failure. Progress is journaled after every bounded batch/item.
    pub fn gc_apply_bounded(
        &mut self,
        confirm: &str,
        budget_ms: Option<u64>,
    ) -> Result<GcApplyReport, BrokerOpError> {
        self.gc_apply_with(confirm, budget_ms, false, None)
    }

    fn gc_apply_with(
        &mut self,
        confirm: &str,
        budget_ms: Option<u64>,
        include_active_gate_cache: bool,
        planning_deadline: Option<Instant>,
    ) -> Result<GcApplyReport, BrokerOpError> {
        self.gc_apply_with_scope(
            confirm,
            budget_ms,
            include_active_gate_cache,
            planning_deadline,
            false,
            Duration::ZERO,
        )
    }

    fn gc_apply_with_scope(
        &mut self,
        confirm: &str,
        budget_ms: Option<u64>,
        include_active_gate_cache: bool,
        planning_deadline: Option<Instant>,
        exclude_orphans: bool,
        lock_wait: Duration,
    ) -> Result<GcApplyReport, BrokerOpError> {
        if confirm.len() != 64 || !confirm.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            return Err(BrokerOpError::GcConfirmationNotSha256);
        }
        let main_root = self.main_root().to_path_buf();
        let _lock = GcLock::acquire_waiting(&main_root, lock_wait)?;
        let journal_path = main_root.join(".aethyme/gc-journal.json");
        let mut journal = match load_journal(&journal_path)? {
            Some(journal) => {
                if !gc_journal_schema_is_resumable(journal.schema_version) {
                    let reason = if journal.schema_version == 2 {
                        format!(
                            "schema 2 is no longer resumable (supported resumable schemas: {} and {}); abandon this journal with `aethyme broker gc abandon --confirm {}` to archive it without removing retained data, then review a fresh `aethyme broker gc plan`",
                            GC_LEGACY_PLAN_SCHEMA_VERSION, GC_PLAN_SCHEMA_VERSION, journal.digest
                        )
                    } else {
                        format!(
                            "schema {} is unsupported (expected {} or {}); this unknown journal version cannot be safely resumed or abandoned",
                            journal.schema_version,
                            GC_LEGACY_PLAN_SCHEMA_VERSION,
                            GC_PLAN_SCHEMA_VERSION
                        )
                    };
                    return Err(BrokerOpError::InvalidGcJournal { reason });
                }
                if !journal.digest.eq_ignore_ascii_case(confirm) {
                    return Err(BrokerOpError::GcResumeConfirmationMismatch {
                        expected: journal.digest,
                        actual: confirm.to_owned(),
                    });
                }
                journal
            }
            None => {
                let plan = self.gc_plan_scanned_until_scope(
                    crate::SizeScan::Measure,
                    include_active_gate_cache,
                    planning_deadline,
                    exclude_orphans,
                )?;
                if !plan.digest.eq_ignore_ascii_case(confirm) {
                    return Err(BrokerOpError::GcConfirmationMismatch {
                        actual: confirm.to_owned(),
                    });
                }
                let journal = GcJournal::from(plan);
                write_journal(&journal_path, &journal)?;
                journal
            }
        };
        let age_reference_ms = gc_journal_age_reference_ms(&journal)?;
        let deadline = budget_ms.map(|budget| Instant::now() + Duration::from_millis(budget));
        let mut failures = Vec::new();

        while !journal.remaining_checkpoint_pin_releases.is_empty() && !check_deadline(deadline) {
            let candidate = journal.remaining_checkpoint_pin_releases[0].clone();
            let consume = match self.store().release_gc_checkpoint_pin(&candidate) {
                Ok(true) => {
                    journal.checkpoint_pins_released.push(candidate.session_id);
                    true
                }
                Ok(false) => {
                    failures.push(format!(
                        "session {} checkpoint pin changed; review a new GC plan",
                        candidate.session_id
                    ));
                    true
                }
                Err(error) => {
                    failures.push(format!(
                        "session {} checkpoint pin release failed: {error}",
                        candidate.session_id
                    ));
                    false
                }
            };
            if !consume {
                break;
            }
            journal.remaining_checkpoint_pin_releases.remove(0);
            write_journal(&journal_path, &journal)?;
        }

        while !journal.remaining_publication_exposure_expiries.is_empty()
            && !check_deadline(deadline)
        {
            let candidate = journal.remaining_publication_exposure_expiries[0].clone();
            let consume = match self.store().expire_gc_publication_exposure(&candidate) {
                Ok(true) => {
                    journal
                        .publication_exposures_expired
                        .push(candidate.exposure_id);
                    true
                }
                Ok(false) => {
                    failures.push(format!(
                        "publication exposure {} changed; review a new GC plan",
                        candidate.exposure_id
                    ));
                    true
                }
                Err(error) => {
                    failures.push(format!(
                        "publication exposure {} expiry failed: {error}",
                        candidate.exposure_id
                    ));
                    false
                }
            };
            if !consume {
                break;
            }
            journal.remaining_publication_exposure_expiries.remove(0);
            write_journal(&journal_path, &journal)?;
        }

        while !journal.remaining_rows.is_empty() && !check_deadline(deadline) {
            let count = journal
                .remaining_rows
                .len()
                .min(crate::error::GC_ROW_DELETE_BATCH_SIZE);
            let batch = journal.remaining_rows[..count].to_vec();
            self.store().delete_gc_rows(
                &batch,
                cutoff(age_reference_ms, journal.policy.terminal_events_days),
                cutoff(age_reference_ms, journal.policy.gate_results_days),
                cutoff(age_reference_ms, journal.policy.terminal_merge_queue_days),
            )?;
            journal.rows_removed = journal.rows_removed.saturating_add(batch.len());
            journal.reclaimed_bytes = journal.reclaimed_bytes.saturating_add(
                batch
                    .iter()
                    .map(|row| row.estimated_bytes)
                    .fold(0_u64, u64::saturating_add),
            );
            journal.remaining_rows.drain(..count);
            write_journal(&journal_path, &journal)?;
        }

        // Each file step stands alone: no later step reads a gate log or the
        // metrics log, and the rows naming a gate log were removed above. A
        // file whose content no longer matches the review is therefore
        // retained and recorded, and the run carries on, rather than pinning
        // every remaining step behind it. An I/O failure still stops here,
        // so the journal resumes it once the environment is fixed.
        while !journal.remaining_files.is_empty() && !check_deadline(deadline) {
            let candidate = journal.remaining_files[0].clone();
            let path = runtime_path(&main_root, &candidate.path)?;
            let step = match candidate.action {
                GcFileAction::Delete => delete_reviewed_file(&path, &candidate),
                GcFileAction::Rewrite => trim_reviewed_metrics_log(
                    &main_root,
                    &path,
                    &candidate,
                    cutoff(age_reference_ms, journal.policy.command_metrics_days),
                    metrics_trim::resumable_temporary(self.store_ref(), &path).as_deref(),
                ),
            };
            match step {
                GcFileStep::Completed { reclaimed_bytes } => {
                    journal.reclaimed_bytes =
                        journal.reclaimed_bytes.saturating_add(reclaimed_bytes);
                    journal.files_completed.push(candidate.path);
                }
                GcFileStep::Skipped { reason } => {
                    journal.files_skipped.push(crate::GcSkippedFile {
                        path: candidate.path,
                        reason,
                    });
                }
                GcFileStep::Stopped { failure } => {
                    failures.push(failure);
                    break;
                }
            }
            journal.remaining_files.remove(0);
            write_journal(&journal_path, &journal)?;
        }

        while !journal.remaining_worktrees.is_empty() && !check_deadline(deadline) {
            let candidate = journal.remaining_worktrees[0].clone();
            // A resumed journal was authorized earlier, so each entry is
            // re-proven here -- from its own session row, without the full
            // size walk a whole `cleanup_plan()` costs per iteration. A
            // checkout that became live since is retained and dropped from
            // the journal rather than pinning it: nothing a later run could do
            // would make removing a live checkout right.
            let session = self.store().session(candidate.session_id)?;
            let retained_live = |failures: &mut Vec<String>| {
                failures.push(format!(
                    "session {}: its worktree is now the checkout of a live session and was retained; review a new GC plan",
                    candidate.session_id
                ));
            };
            if !session.status.is_closed() {
                retained_live(&mut failures);
                journal.remaining_worktrees.remove(0);
                write_journal(&journal_path, &journal)?;
                continue;
            }
            // A fresh live-owner observation takes precedence over the old
            // content verdict, so an adopted checkout is retained and does
            // not pin the remaining cleanup journal.
            {
                // Re-check even if the path was absent in the reviewed plan:
                // another session may have recreated and adopted it since.
                match self
                    .refuse_live_checkout(candidate.session_id, Path::new(&candidate.worktree_path))
                {
                    Ok(()) => {}
                    Err(BrokerOpError::WorktreeInUseByLiveSession { .. }) => {
                        retained_live(&mut failures);
                        journal.remaining_worktrees.remove(0);
                        write_journal(&journal_path, &journal)?;
                        continue;
                    }
                    Err(error) => {
                        failures.push(format!("session {}: {error}", candidate.session_id));
                        break;
                    }
                }
            }
            let mut records = crate::measurement::SizeRecords::default();
            let current = if session.origin == crate::SessionOrigin::Spawned {
                self.cleanup_item_scanned(&session, crate::SizeScan::Recorded, &mut records)?
            } else {
                None
            };
            if let Some(current) = current {
                let exact = current.eligible()
                    && current.worktree_path == candidate.worktree_path
                    && current.branch_ref == candidate.branch_ref
                    && current.branch_tip == candidate.branch_tip;
                if !exact {
                    failures.push(format!(
                        "session {} cleanup provenance changed; review a new GC plan",
                        candidate.session_id
                    ));
                    break;
                }
                match self.cleanup(candidate.session_id, false) {
                    Ok(()) => {}
                    Err(BrokerOpError::WorktreeInUseByLiveSession { .. }) => {
                        retained_live(&mut failures);
                        journal.remaining_worktrees.remove(0);
                        write_journal(&journal_path, &journal)?;
                        continue;
                    }
                    Err(error) => {
                        failures.push(format!("session {}: {error}", candidate.session_id));
                        break;
                    }
                }
            }
            journal.reclaimed_bytes = journal
                .reclaimed_bytes
                .saturating_add(candidate.estimated_bytes);
            journal.sessions_cleaned.push(candidate.session_id);
            journal.remaining_worktrees.remove(0);
            write_journal(&journal_path, &journal)?;
        }

        let live_sessions = self.store().live_sessions()?;
        let live = live_sessions
            .iter()
            .map(|session| session.id)
            .collect::<Vec<_>>();
        let live_worktrees = live_sessions
            .iter()
            .map(|session| PathBuf::from(&session.worktree_path))
            .collect::<Vec<_>>();
        let artifacts_git_confirmed = journal.remaining_artifacts.is_empty()
            || crate::git::fresh_git_verdict_or_report(&mut failures);
        while artifacts_git_confirmed
            && !journal.remaining_artifacts.is_empty()
            && !check_deadline(deadline)
        {
            let candidate = journal.remaining_artifacts[0].clone();
            let root = PathBuf::from(&candidate.worktree_path);
            let dir = root.join(&candidate.relative_dir);
            // A journal naming a path outside the worktree it claims is one
            // nothing may act on -- but refusing to remove it is the whole of
            // the refusal. Carrying it forward would pin the journal, and a
            // pinned journal is a digest no `gc plan` can reproduce and no
            // command can release.
            if !Path::new(&candidate.relative_dir)
                .components()
                .all(|component| matches!(component, Component::Normal(_)))
                || !dir.starts_with(&root)
            {
                failures.push(format!(
                    "{}: escapes its worktree and was not removed; review a new GC plan",
                    candidate.relative_dir
                ));
                journal.remaining_artifacts.remove(0);
                write_journal(&journal_path, &journal)?;
                continue;
            }
            // Every other precondition is re-proven per item, because a
            // session may have been reused and rebuilt since the plan was
            // authorized -- and one candidate that no longer qualifies is
            // retained while the run carries on. These are git-ignored build
            // caches whose candidates share no fate; stopping the run on the
            // first of them is what let a single stray file leave a GC that
            // could not be finished at all.
            if !is_real_directory(&dir) {
                // Gone is the outcome this candidate asked for. No bytes are
                // claimed: this run is not what freed them.
                journal.remaining_artifacts.remove(0);
                write_journal(&journal_path, &journal)?;
                continue;
            }
            if live.contains(&candidate.session_id) {
                failures.push(format!(
                    "{}: session {} is live again",
                    candidate.relative_dir, candidate.session_id
                ));
                journal.remaining_artifacts.remove(0);
                write_journal(&journal_path, &journal)?;
                continue;
            }
            if overlaps_live_worktree(&root, &live_worktrees) {
                failures.push(format!(
                    "{}: a live session now works in {}",
                    candidate.relative_dir, candidate.worktree_path
                ));
                journal.remaining_artifacts.remove(0);
                write_journal(&journal_path, &journal)?;
                continue;
            }
            let Ok(checkout) = GitRepo::discover(&root) else {
                failures.push(format!(
                    "{}: its checkout disappeared; review a new GC plan",
                    candidate.relative_dir
                ));
                journal.remaining_artifacts.remove(0);
                write_journal(&journal_path, &journal)?;
                continue;
            };
            if !checkout.path_is_ignored(&candidate.relative_dir) {
                failures.push(format!(
                    "{}: is no longer git-ignored; review a new GC plan",
                    candidate.relative_dir
                ));
                journal.remaining_artifacts.remove(0);
                write_journal(&journal_path, &journal)?;
                continue;
            }
            let Some(witness) =
                artifact_witness_for_with_extras(&dir, &journal.policy.artefact_directories)
            else {
                failures.push(format!(
                    "{}: no longer a reclaimable build directory; review a new GC plan",
                    candidate.relative_dir
                ));
                journal.remaining_artifacts.remove(0);
                write_journal(&journal_path, &journal)?;
                continue;
            };
            // The operator confirmed this artifact at plan time. On Unix,
            // serialize with gate admission and hold its per-checkout use
            // exclusion through every unlink; confirmation alone cannot
            // authorize removal after a gate has started using the checkout.
            // Keep the established explicit-cleanup behavior on platforms
            // where the artifact-use protocol is unavailable.
            #[cfg(unix)]
            let (_lifecycle_claim, _artifact_use_reclaimer) = {
                let lifecycle_claim = match self.try_claim_worktree_lifecycle("gc") {
                    Ok(Some(claim)) => claim,
                    Ok(None) => {
                        failures.push(format!(
                            "{}: checkout lifecycle is contended; artifact was retained",
                            candidate.relative_dir
                        ));
                        break;
                    }
                    Err(error) => {
                        failures.push(format!(
                            "{}: checkout lifecycle is unavailable ({error}); artifact was retained",
                            candidate.relative_dir
                        ));
                        break;
                    }
                };
                let current_session = self.store().session(candidate.session_id)?;
                if !current_session.status.is_closed()
                    || current_session.cleanup_state != crate::SessionCleanupState::Closed
                    || current_session.worktree_path != candidate.worktree_path
                {
                    failures.push(format!(
                        "{}: checkout session changed; review a new GC plan",
                        candidate.relative_dir
                    ));
                    journal.remaining_artifacts.remove(0);
                    write_journal(&journal_path, &journal)?;
                    continue;
                }
                let live_checkout = match deadline {
                    Some(deadline) => {
                        self.refuse_live_checkout_until(candidate.session_id, &root, deadline)
                    }
                    None => self.refuse_live_checkout(candidate.session_id, &root),
                };
                match live_checkout {
                    Ok(()) => {}
                    Err(BrokerOpError::WorktreeInUseByLiveSession { .. }) => {
                        failures.push(format!(
                            "{}: a live checkout now uses this worktree; review a new GC plan",
                            candidate.relative_dir
                        ));
                        journal.remaining_artifacts.remove(0);
                        write_journal(&journal_path, &journal)?;
                        continue;
                    }
                    Err(error) => {
                        failures.push(format!(
                            "{}: live checkout state is unavailable ({error}); artifact was retained",
                            candidate.relative_dir
                        ));
                        break;
                    }
                }
                let artifact_use_reclaimer =
                    match crate::file_lock::artifact_use::try_artifact_use_reclaimer(
                        &main_root, &root,
                    ) {
                        Ok(crate::file_lock::artifact_use::ArtifactUseReclaimTry::Acquired(
                            reclaimer,
                        )) => reclaimer,
                        Ok(crate::file_lock::artifact_use::ArtifactUseReclaimTry::Blocked(
                            block,
                        )) => {
                            let reason = match block {
                                crate::file_lock::artifact_use::ArtifactUseReclaimBlock::Contended => {
                                    "artifact-use claim is contended"
                                }
                                crate::file_lock::artifact_use::ArtifactUseReclaimBlock::UnknownProducer {
                                    ..
                                } => "an active or unknown gate use was found",
                                crate::file_lock::artifact_use::ArtifactUseReclaimBlock::ProtocolUnavailable => {
                                    "artifact-use protocol is unavailable"
                                }
                            };
                            failures.push(format!(
                                "{}: {reason}; artifact was retained",
                                candidate.relative_dir
                            ));
                            break;
                        }
                        Err(error) => {
                            failures.push(format!(
                                "{}: artifact-use inventory failed ({error}); artifact was retained",
                                candidate.relative_dir
                            ));
                            break;
                        }
                    };
                (lifecycle_claim, artifact_use_reclaimer)
            };
            match remove_condemned_tree(&dir, witness.deferrable_entry(), deadline) {
                Ok(TreeRemoval::Complete) => {}
                // Still present and still classified, so the resume that
                // follows takes it from where this one stopped.
                Ok(TreeRemoval::Interrupted) => break,
                Err(error) => {
                    failures.push(format!("{}: {error}", candidate.relative_dir));
                    journal.remaining_artifacts.remove(0);
                    write_journal(&journal_path, &journal)?;
                    continue;
                }
            }
            journal.reclaimed_bytes = journal
                .reclaimed_bytes
                .saturating_add(candidate.estimated_bytes);
            journal
                .artifacts_reclaimed
                .push(dir.to_string_lossy().into_owned());
            journal.remaining_artifacts.remove(0);
            write_journal(&journal_path, &journal)?;
        }

        // Each entry re-proves at removal that no gate uses it, taking the
        // entry's own lease to do so, and that it is still the entry the plan
        // measured; one that fails is retained and the run carries on,
        // because gate cache entries share no fate (#295).
        //
        // Only an operator-invoked apply reaches this. Re-proving an entry
        // walks it -- gigabytes -- which no startup budget absorbs, and the
        // unattended resume on broker open must not be what decides to
        // discard a cache. A journal that still lists gate caches stays
        // incomplete and names the `gc apply --confirm` that finishes it.
        while budget_ms.is_none()
            && !journal.remaining_gate_caches.is_empty()
            && !check_deadline(deadline)
        {
            let candidate = journal.remaining_gate_caches[0].clone();
            let gate_storage = self.storage_context().gate_storage_locations();
            let location = crate::gate_cache_gc::location_in(&main_root, &gate_storage);
            let reclaim = match location.as_ref() {
                Some(location) => {
                    crate::gate_cache_gc::reclaim_in(&main_root, location, &candidate, deadline)
                }
                None => {
                    Err("this repository's captured gate cache location cannot be resolved".into())
                }
            };
            match reclaim {
                Ok(crate::gate_cache_gc::GateCacheReclaim::Removed(bytes)) => {
                    journal.reclaimed_bytes = journal.reclaimed_bytes.saturating_add(bytes);
                    journal.gate_caches_reclaimed.push(candidate.path);
                }
                // Gone is the outcome asked for; this run did not free it.
                Ok(crate::gate_cache_gc::GateCacheReclaim::Gone) => {}
                // Already renamed aside, so no gate will use it again; the
                // remainder is a dead rotation the next plan proposes.
                Ok(crate::gate_cache_gc::GateCacheReclaim::Interrupted) => {
                    journal.remaining_gate_caches.remove(0);
                    write_journal(&journal_path, &journal)?;
                    break;
                }
                Err(reason) => failures.push(reason),
            }
            journal.remaining_gate_caches.remove(0);
            write_journal(&journal_path, &journal)?;
        }

        // Environment build cache entries (#1275): each is evicted as `env
        // cache prune` would, under its key, never in use, and only if nobody
        // used it since the plan; one that fails is kept and the run carries
        // on. Operator-invoked only, like the gate cache: the unattended
        // resume must not be what decides to discard a cache.
        let environment_cache_visits = journal.remaining_environment_caches.len();
        for _ in 0..environment_cache_visits {
            if budget_ms.is_some()
                || journal.remaining_environment_caches.is_empty()
                || check_deadline(deadline)
            {
                break;
            }
            let candidate = journal.remaining_environment_caches[0].clone();
            if !candidate.has_identity_bound_location() {
                failures.push(format!(
                    "{}: {}: this saved candidate predates filesystem-identity binding; no identity was inferred from disk. Archive the pending journal with aethyme broker gc abandon --confirm {} and review a fresh aethyme broker gc plan.",
                    candidate.path,
                    crate::retention::GC_ENVIRONMENT_CACHE_IDENTITY_MISSING,
                    journal.digest
                ));
                let pending = journal.remaining_environment_caches.remove(0);
                journal.remaining_environment_caches.push(pending);
                write_journal(&journal_path, &journal)?;
                continue;
            }
            let storage = self.storage_context();
            let outcome = crate::environments::cache::host_gc_evict_in(
                storage.host_state_dir.as_deref(),
                storage.host_resource_db_path.as_deref(),
                &candidate,
                deadline,
                || {
                    let current = journal
                        .remaining_environment_caches
                        .first_mut()
                        .ok_or_else(|| {
                            "environment cache candidate disappeared from journal".to_string()
                        })?;
                    if current.path != candidate.path {
                        return Err("environment cache journal order changed during apply".into());
                    }
                    let should_persist_start = !current.deletion_started;
                    if should_persist_start {
                        current.deletion_started = true;
                    }
                    if should_persist_start
                        && let Err(error) = write_journal(&journal_path, &journal)
                    {
                        journal.remaining_environment_caches[0].deletion_started = false;
                        return Err(error.to_string());
                    }
                    Ok(())
                },
            );
            match outcome {
                Ok(true) => {
                    journal.reclaimed_bytes = journal
                        .reclaimed_bytes
                        .saturating_add(candidate.estimated_bytes);
                    journal
                        .environment_caches_reclaimed
                        .push(candidate.path.clone());
                    journal.remaining_environment_caches.remove(0);
                }
                // Gone is the outcome asked for; this run did not free it.
                Ok(false) => {
                    journal.remaining_environment_caches.remove(0);
                }
                Err(reason) => {
                    failures.push(format!("{}: {reason}", candidate.path));
                    let pending = journal.remaining_environment_caches.remove(0);
                    journal.remaining_environment_caches.push(pending);
                }
            }
            write_journal(&journal_path, &journal)?;
        }

        // Visit each candidate at most once per apply. A temporarily unreadable
        // tree stays durable at the tail without starving healthy roots.
        let orphan_visits = journal.remaining_orphans.len();
        for _ in 0..orphan_visits {
            if journal.remaining_orphans.is_empty() || check_deadline(deadline) {
                break;
            }
            let candidate = journal.remaining_orphans[0].clone();
            let root = PathBuf::from(&candidate.worktree_root);
            // Re-checked at removal: an archive may have appeared since review.
            if let Some(reason) = orphan_root_archive_refusal(&root) {
                failures.push(format!(
                    "{}: {reason}; no deletion performed",
                    candidate.worktree_root
                ));
                journal.remaining_orphans.remove(0);
                write_journal(&journal_path, &journal)?;
                continue;
            }
            let Some(fingerprint) = candidate.ownership_fingerprint.as_deref() else {
                failures.push(format!("{}: legacy orphan authorization revoked; no deletion performed; review a fresh GC plan", candidate.worktree_root));
                journal.remaining_orphans.remove(0);
                write_journal(&journal_path, &journal)?;
                continue;
            };
            let database = self.host_operation_database_path()?;
            // Keep exclusion through every unlink and journal update. A busy
            // registry or unavailable filesystem leaves durable work pending.
            let mut removal_claim = match crate::worktree_registry::claim_for_removal(
                &database,
                &root,
                fingerprint,
            ) {
                Ok(claim) => claim,
                Err(crate::worktree_registry::ClaimError::Revoked(reason)) => {
                    failures.push(format!("{}: orphan authorization revoked ({reason}); no deletion performed; review a fresh GC plan", candidate.worktree_root));
                    journal.remaining_orphans.remove(0);
                    write_journal(&journal_path, &journal)?;
                    continue;
                }
                Err(crate::worktree_registry::ClaimError::HistoryLost(reason)) => {
                    failures.push(format!("{}: orphan authorization revoked ({reason}); no deletion performed. Saved history cannot safely authorize reclamation; a fresh plan may omit this root. Independently recover ownership before requesting its removal", candidate.worktree_root));
                    journal.remaining_orphans.remove(0);
                    write_journal(&journal_path, &journal)?;
                    continue;
                }
                Err(crate::worktree_registry::ClaimError::Unavailable(error)) => {
                    failures.push(format!(
                        "{}: orphan removal temporarily unavailable ({error}); retained in journal",
                        candidate.worktree_root
                    ));
                    journal.remaining_orphans.rotate_left(1);
                    write_journal(&journal_path, &journal)?;
                    continue;
                }
            };
            if removal_claim.already_absent {
                journal.remaining_orphans.remove(0);
                write_journal(&journal_path, &journal)?;
                continue;
            }
            // The root marker is the orphan evidence, so it goes last for the
            // same reason a build cache's witness does.
            match removal_claim.remove(deadline) {
                Ok(TreeRemoval::Complete) => {}
                Ok(TreeRemoval::Interrupted) => break,
                Err(error) => {
                    failures.push(format!(
                        "{}: orphan deletion unavailable ({error}); retained in journal",
                        candidate.worktree_root
                    ));
                    journal.remaining_orphans.rotate_left(1);
                    write_journal(&journal_path, &journal)?;
                    continue;
                }
            }
            journal.reclaimed_bytes = journal
                .reclaimed_bytes
                .saturating_add(candidate.estimated_bytes);
            journal.orphans_removed.push(candidate.worktree_root);
            journal.remaining_orphans.remove(0);
            write_journal(&journal_path, &journal)?;
        }

        let archives_git_confirmed = journal.remaining_recovery_archives.is_empty()
            || crate::git::fresh_git_verdict_or_report(&mut failures);
        while archives_git_confirmed
            && !journal.remaining_recovery_archives.is_empty()
            && !check_deadline(deadline)
        {
            let candidate = journal.remaining_recovery_archives[0].clone();
            let dir = PathBuf::from(&candidate.path);
            if std::fs::symlink_metadata(&dir).is_err() {
                journal.remaining_recovery_archives.remove(0);
                write_journal(&journal_path, &journal)?;
                continue;
            }
            // Re-proved rather than remembered: ownership, the head the plan
            // named, and the age-or-landed rule, all against the journal's
            // policy and the time of removal.
            let evidence = self.owned_recovery_archive(&dir).and_then(|archive| {
                if archive.session_id != candidate.session_id || archive.head != candidate.head {
                    return Err("names a different session or head than the reviewed plan".into());
                }
                recovery_archive_disposition(self, &archive, &journal.policy, now_ms())
                    .ok_or_else(|| {
                        "no longer meets recovery retention or landing requirements".to_string()
                    })?;
                Ok(archive)
            });
            let archive = match evidence {
                Ok(archive) => archive,
                Err(reason) => {
                    failures.push(format!(
                        "{}: {reason}; review a new GC plan",
                        candidate.path
                    ));
                    journal.remaining_recovery_archives.remove(0);
                    write_journal(&journal_path, &journal)?;
                    continue;
                }
            };
            // The manifest is the ownership evidence, so it goes last.
            let removal = {
                #[cfg(test)]
                {
                    let mut before_mutation = || tests::before_gc_artifact_removal_mutation(&dir);
                    remove_condemned_tree_with_progress_and_guard(
                        &dir,
                        Some(crate::cleanup_resolve::MANIFEST_FILE),
                        deadline,
                        &mut before_mutation,
                    )
                    .map(|(outcome, _entries_reclaimed)| outcome)
                    .map_err(|error| error.source)
                }
                #[cfg(not(test))]
                {
                    remove_condemned_tree(
                        &dir,
                        Some(crate::cleanup_resolve::MANIFEST_FILE),
                        deadline,
                    )
                }
            };
            match removal {
                Ok(TreeRemoval::Complete) => {}
                Ok(TreeRemoval::Interrupted) => break,
                Err(error) => {
                    failures.push(format!("{}: {error}", candidate.path));
                    journal.remaining_recovery_archives.remove(0);
                    write_journal(&journal_path, &journal)?;
                    continue;
                }
            }
            match std::fs::symlink_metadata(&dir) {
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                    match self.release_recovery_archive_prerequisite_refs_after_removal(&archive) {
                        Ok(()) => {}
                        Err(error) => {
                            failures.push(format!(
                                "{}: archive was removed but its prerequisite refs could not be released ({error}); refs were retained for safety",
                                candidate.path
                            ));
                        }
                    }
                }
                Ok(_) => {
                    failures.push(format!(
                        "{}: archive removal could not be verified; prerequisite refs were retained",
                        candidate.path
                    ));
                    break;
                }
                Err(error) => {
                    failures.push(format!(
                        "{}: could not verify archive removal ({error}); prerequisite refs were retained",
                        candidate.path
                    ));
                    break;
                }
            }
            let payload = serde_json::json!({
                "path": candidate.path,
                "session_id": candidate.session_id,
                "head": candidate.head,
                "landed": candidate.landed,
                "bytes": candidate.estimated_bytes,
            })
            .to_string();
            self.store().append_event(
                crate::events::BROKER_GC_RECOVERY_ARCHIVE_REMOVED,
                Some(candidate.session_id),
                Some(&payload),
            )?;
            journal.reclaimed_bytes = journal
                .reclaimed_bytes
                .saturating_add(candidate.estimated_bytes);
            journal.recovery_archives_removed.push(candidate.path);
            journal.remaining_recovery_archives.remove(0);
            write_journal(&journal_path, &journal)?;
        }

        let deadline_reached = check_deadline(deadline)
            && (!journal.remaining_checkpoint_pin_releases.is_empty()
                || !journal.remaining_publication_exposure_expiries.is_empty()
                || !journal.remaining_rows.is_empty()
                || !journal.remaining_files.is_empty()
                || !journal.remaining_worktrees.is_empty()
                || !journal.remaining_artifacts.is_empty()
                || !journal.remaining_gate_caches.is_empty()
                || !journal.remaining_environment_caches.is_empty()
                || !journal.remaining_orphans.is_empty()
                || !journal.remaining_recovery_archives.is_empty());
        let complete = journal.remaining_rows.is_empty()
            && journal.remaining_checkpoint_pin_releases.is_empty()
            && journal.remaining_publication_exposure_expiries.is_empty()
            && journal.remaining_files.is_empty()
            && journal.remaining_worktrees.is_empty()
            && journal.remaining_artifacts.is_empty()
            && journal.remaining_gate_caches.is_empty()
            && journal.remaining_environment_caches.is_empty()
            && journal.remaining_orphans.is_empty()
            && journal.remaining_recovery_archives.is_empty();
        let recovery_action = gc_recovery_action(&journal, complete);
        let report = GcApplyReport {
            digest: journal.digest.clone(),
            complete,
            deadline_reached,
            rows_removed: journal.rows_removed,
            files_completed: journal.files_completed.clone(),
            files_skipped: journal.files_skipped.clone(),
            sessions_cleaned: journal.sessions_cleaned.clone(),
            artifacts_reclaimed: journal.artifacts_reclaimed.clone(),
            orphans_removed: journal.orphans_removed.clone(),
            gate_caches_reclaimed: journal.gate_caches_reclaimed.clone(),
            environment_caches_reclaimed: journal.environment_caches_reclaimed.clone(),
            checkpoint_pins_released: journal.checkpoint_pins_released.clone(),
            publication_exposures_expired: journal.publication_exposures_expired.clone(),
            recovery_archives_removed: journal.recovery_archives_removed.clone(),
            reclaimed_bytes: journal.reclaimed_bytes,
            failures,
            recovery_action,
        };
        if complete {
            let payload = serde_json::json!({
                "digest": report.digest,
                "rows_removed": report.rows_removed,
                "files_completed": report.files_completed.len(),
                "sessions_cleaned": report.sessions_cleaned.len(),
                "artifacts_reclaimed": report.artifacts_reclaimed.len(),
                "orphans_removed": report.orphans_removed.len(),
                "gate_caches_reclaimed": report.gate_caches_reclaimed.len(),
                "environment_caches_reclaimed": report.environment_caches_reclaimed.len(),
                "checkpoint_pins_released": report.checkpoint_pins_released.len(),
                "publication_exposures_expired": report.publication_exposures_expired.len(),
                "recovery_archives_removed": report.recovery_archives_removed.len(),
                "reclaimed_bytes": report.reclaimed_bytes,
            })
            .to_string();
            self.store()
                .append_event(crate::events::BROKER_GC_APPLIED, None, Some(&payload))?;
            std::fs::remove_file(&journal_path).map_err(|source| crate::BrokerError::Io {
                path: journal_path,
                source,
            })?;
            crate::warn_unrecorded(
                "clear the remembered GC journal resume failure",
                self.forget_gc_resume_failure(),
            );
        }
        Ok(report)
    }
}

#[cfg(test)]
mod recovery_archive_minimum_age_tests {
    use super::recovery_archive_minimum_age_elapsed;
    use crate::cleanup_resolve::OwnedRecoveryArchive;
    use crate::retention::MIN_RECOVERY_ARCHIVE_RETENTION_MS;

    #[test]
    fn immutable_and_legacy_age_use_exact_boundary_and_fail_closed_on_clock_overflow() {
        let mut archive = OwnedRecoveryArchive {
            path: "/fixture/archive".into(),
            session_id: 1,
            head: "a".repeat(40),
            recovery_roots: vec![crate::cleanup_resolve::RecoveryRootProof {
                ref_name: "HEAD".into(),
                object_id: "a".repeat(40),
                available_from_delivery: false,
            }],
            created_at_ms: 100,
            minimum_archive_retention_ms: Some(MIN_RECOVERY_ARCHIVE_RETENTION_MS),
            prerequisite_refs: Vec::new(),
            retirement_digest: None,
            prerequisite_targets: Vec::new(),
            holds_uncommitted: false,
        };
        let minimum_age_ms = i64::try_from(MIN_RECOVERY_ARCHIVE_RETENTION_MS).unwrap();
        assert!(!recovery_archive_minimum_age_elapsed(&archive, 99));
        assert!(!recovery_archive_minimum_age_elapsed(
            &archive,
            100 + minimum_age_ms - 1
        ));
        assert!(recovery_archive_minimum_age_elapsed(
            &archive,
            100 + minimum_age_ms
        ));
        archive.created_at_ms = i64::MIN;
        assert!(!recovery_archive_minimum_age_elapsed(&archive, i64::MAX));
        archive.created_at_ms = 0;
        archive.minimum_archive_retention_ms = Some(u64::MAX);
        assert!(!recovery_archive_minimum_age_elapsed(&archive, i64::MAX));
        archive.created_at_ms = 100;
        archive.minimum_archive_retention_ms = None;
        assert!(!recovery_archive_minimum_age_elapsed(&archive, 99));
        assert!(!recovery_archive_minimum_age_elapsed(
            &archive,
            100 + minimum_age_ms - 1
        ));
        assert!(recovery_archive_minimum_age_elapsed(
            &archive,
            100 + minimum_age_ms
        ));
        archive.created_at_ms = i64::MIN;
        assert!(!recovery_archive_minimum_age_elapsed(&archive, i64::MAX));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::disk_headroom::SweepUrgency;
    use std::cell::RefCell;

    /// A capacity slice that ran out of time with the lap unfinished but
    /// moved it forward comes back within twenty seconds, in time for the
    /// same worker run's next cache-pass slice; only a lap that ended, or
    /// could not move, earns the ten-minute back-off.
    #[test]
    fn an_unfinished_capacity_lap_retries_soon_and_a_finished_one_backs_off() {
        assert_eq!(capacity_removal_retry_ms(1, false, true, true, true), None);
        assert_eq!(
            capacity_removal_retry_ms(0, true, true, true, true),
            Some(ARTIFACT_WORKER_CAPACITY_REMOVAL_LOCK_BUSY_RETRY_MS)
        );
        assert_eq!(
            capacity_removal_retry_ms(0, false, true, true, true),
            Some(ARTIFACT_WORKER_CAPACITY_REMOVAL_LAP_PROGRESS_RETRY_MS)
        );
        assert_eq!(
            ARTIFACT_WORKER_CAPACITY_REMOVAL_LAP_PROGRESS_RETRY_MS,
            20_000
        );
        assert_eq!(
            capacity_removal_retry_ms(0, false, true, false, true),
            Some(ARTIFACT_WORKER_CAPACITY_REMOVAL_RETRY_MS),
            "a lap that could not move must not spin every minute"
        );
        assert_eq!(
            capacity_removal_retry_ms(0, false, false, true, true),
            Some(ARTIFACT_WORKER_CAPACITY_REMOVAL_RETRY_MS)
        );
    }

    /// An inventory that stays unavailable without progress backs off like a
    /// slice that never reached selection; one that progressed does not, and
    /// retries within a minute.
    #[test]
    fn an_unavailable_inventory_backs_off_only_without_progress() {
        assert!(slice_made_no_progress(0, true, true, false));
        assert!(!slice_made_no_progress(0, true, true, true));
        assert_eq!(
            capacity_removal_retry_ms(0, false, true, true, true),
            Some(ARTIFACT_WORKER_CAPACITY_REMOVAL_LAP_PROGRESS_RETRY_MS),
            "progress toward the inventory retries soon"
        );
        assert!(slice_made_no_progress(0, false, false, false));
        assert!(!slice_made_no_progress(1, true, true, false));
        assert!(!slice_made_no_progress(0, true, false, false));
    }

    /// A slice with allowance left stops for lack of budget first, then for
    /// a waiting foreground command, and reads the waiter only when it
    /// would otherwise run another pass.
    #[test]
    fn a_capacity_slice_stops_for_budget_or_a_foreground_waiter() {
        let enough = ARTIFACT_WORKER_CAPACITY_REMOVAL_MIN_SLICE;
        let short = enough - Duration::from_millis(1);
        assert_eq!(
            capacity_slice_stop_before_pass(short, || unreachable!("not read")),
            Some(CapacitySliceStop::Budget)
        );
        assert_eq!(
            capacity_slice_stop_before_pass(enough, || true),
            Some(CapacitySliceStop::YieldedToForeground)
        );
        assert_eq!(capacity_slice_stop_before_pass(enough, || false), None);
    }

    /// The worker's slice: more removals than the old four, a budget that
    /// fits several paced removals, a bound on passes that remove nothing,
    /// and a pass budget no longer than a cache pass's.
    #[test]
    fn the_worker_slice_limits_bound_the_lock_and_allow_a_backlog() {
        let limits = CapacitySliceLimits::WORKER;
        assert_eq!(limits.removals, 12);
        assert_eq!(limits.kept_only_passes, 4);
        assert_eq!(limits.budget, Duration::from_secs(120));
        assert!(limits.pass_budget <= ARTIFACT_WORKER_CACHE_PASS_SLICE);
        assert!(limits.pass_budget < GC_LOCK_FOREGROUND_WAIT);
        for stop in CapacitySliceStop::ALL {
            assert!(stop.telemetry_phase().ends_with(stop.as_str()), "{stop:?}");
        }
    }

    /// After a pass in which Git deleted, the lock stays free at least as
    /// long as the pass held it, so a removing slice holds the GC lock at
    /// most half the time. After a pass that only judged it stays free just
    /// long enough for a waiting command's poll: a 22-second judging pass no
    /// longer costs a 22-second sleep.
    #[test]
    fn the_gc_lock_gap_is_long_only_after_a_pass_that_deleted() {
        assert_eq!(
            capacity_lock_gap(Duration::from_secs(13), true),
            Duration::from_secs(13)
        );
        assert_eq!(
            capacity_lock_gap(Duration::from_millis(10), true),
            ARTIFACT_WORKER_GC_LOCK_YIELD
        );
        assert_eq!(
            capacity_lock_gap(Duration::from_secs(22), false),
            ARTIFACT_WORKER_GC_LOCK_YIELD
        );
        assert_eq!(
            capacity_lock_gap(Duration::from_millis(10), false),
            ARTIFACT_WORKER_GC_LOCK_YIELD
        );
    }

    /// A worker run takes another steady slice only after one that ran
    /// passes and stopped for its own time or removal allowance with the
    /// lap unfinished; pressure, a foreground waiter, a held lock, failures,
    /// the end of the lap and the pressure trigger all end its slices.
    #[test]
    fn only_an_unfinished_unblocked_steady_slice_continues() {
        let base = CapacitySliceSummary {
            trigger: CheckoutRemovalTrigger::Steady,
            stop: CapacitySliceStop::Budget,
            lap_unfinished: true,
            inventory_unavailable: false,
            selection_ran: true,
            blocked: false,
        };
        assert!(steady_slice_may_continue(&base));
        for stop in [CapacitySliceStop::Cap, CapacitySliceStop::KeptOnlyLimit] {
            assert!(
                steady_slice_may_continue(&CapacitySliceSummary { stop, ..base }),
                "{stop:?}"
            );
        }
        for stop in CapacitySliceStop::ALL.into_iter().filter(|stop| {
            !matches!(
                stop,
                CapacitySliceStop::Budget
                    | CapacitySliceStop::Cap
                    | CapacitySliceStop::KeptOnlyLimit
            )
        }) {
            assert!(
                !steady_slice_may_continue(&CapacitySliceSummary { stop, ..base }),
                "{stop:?}"
            );
        }
        for summary in [
            CapacitySliceSummary {
                trigger: CheckoutRemovalTrigger::Pressure,
                ..base
            },
            CapacitySliceSummary {
                lap_unfinished: false,
                ..base
            },
            CapacitySliceSummary {
                inventory_unavailable: true,
                ..base
            },
            CapacitySliceSummary {
                selection_ran: false,
                ..base
            },
            CapacitySliceSummary {
                blocked: true,
                ..base
            },
        ] {
            assert!(!steady_slice_may_continue(&summary), "{summary:?}");
        }
    }

    /// Retirement gets up to its run budget and never less than its reserve,
    /// however much of the run checkout removal used or overran.
    #[test]
    fn retirement_keeps_its_share_whatever_removal_used() {
        assert_eq!(
            worker_retirement_run_budget(ARTIFACT_SWEEP_WORKER_MAX_DURATION),
            SESSION_RETIREMENT_WORKER_RUN_BUDGET
        );
        assert_eq!(
            worker_retirement_run_budget(Duration::from_secs(45)),
            Duration::from_secs(45)
        );
        for overran in [Duration::ZERO, Duration::from_secs(3)] {
            assert_eq!(
                worker_retirement_run_budget(overran),
                SESSION_RETIREMENT_WORKER_RESERVE
            );
        }
    }

    /// Capacity slices leave the cache lane at least 90 s of every run in
    /// which it is due, and may use the whole run otherwise.
    #[test]
    fn capacity_slices_leave_the_cache_lane_its_minimum_share() {
        let lane = artifact_worker_cache_lane_duration(false, false, false);
        let allowance = capacity_allowance_per_run(Some(lane));
        assert_eq!(allowance + ARTIFACT_WORKER_CACHE_LANE_MIN, lane);
        assert_eq!(ARTIFACT_WORKER_CACHE_LANE_MIN, Duration::from_secs(90));
        assert_eq!(
            capacity_allowance_per_run(None),
            ARTIFACT_SWEEP_WORKER_MAX_DURATION
        );
        // A busy lane can leave nothing for capacity removal, never less
        // than the minimum for the cache.
        assert_eq!(
            capacity_allowance_per_run(Some(Duration::from_secs(60))),
            Duration::ZERO
        );
    }

    /// The stop overrides the lap-based retry: memory pressure backs off
    /// ten minutes even after removals, a load-throttled slice keeps the
    /// lap-based cadence but waits at least the throttle gap, a failure a
    /// minute, a kept-only lap at least a minute, and an unpaid pacer wait
    /// is waited before the next slice.
    #[test]
    fn a_slices_stop_sets_a_real_back_off() {
        let ten_minutes = Some(ARTIFACT_WORKER_CAPACITY_REMOVAL_PRESSURE_RETRY_MS);
        assert_eq!(ten_minutes, Some(600_000));
        let zero = Duration::ZERO;
        assert_eq!(
            capacity_stop_retry_ms(CapacitySliceStop::MemoryBackoff, None, 3, 0, zero),
            ten_minutes
        );
        assert_eq!(ARTIFACT_WORKER_LOAD_THROTTLE_GAP_MS, 30_000);
        assert_eq!(
            capacity_stop_retry_ms(CapacitySliceStop::LoadThrottled, None, 1, 0, zero),
            Some(ARTIFACT_WORKER_LOAD_THROTTLE_GAP_MS),
            "a throttled pressure slice that removed one waits the throttle gap"
        );
        assert_eq!(
            capacity_stop_retry_ms(CapacitySliceStop::LoadThrottled, Some(60_000), 1, 0, zero),
            Some(60_000),
            "a throttled steady slice keeps the steady minute"
        );
        // Memory at the warning level throttles with the long gap, never
        // the ten-minute critical back-off, and a removal does not clear it.
        assert_eq!(ARTIFACT_WORKER_MEMORY_WARNING_THROTTLE_GAP_MS, 120_000);
        assert_eq!(
            capacity_stop_retry_ms(CapacitySliceStop::MemoryWarningThrottled, None, 1, 0, zero),
            Some(ARTIFACT_WORKER_MEMORY_WARNING_THROTTLE_GAP_MS)
        );
        assert_eq!(
            capacity_stop_retry_ms(
                CapacitySliceStop::MemoryWarningThrottled,
                Some(60_000),
                1,
                0,
                zero
            ),
            Some(ARTIFACT_WORKER_MEMORY_WARNING_THROTTLE_GAP_MS)
        );
        assert_eq!(
            capacity_stop_retry_ms(CapacitySliceStop::Cap, None, 1, 0, zero),
            None,
            "without load a pressure slice that removed runs again at once"
        );
        // Pressure that kept a slice from selection: memory waits ten
        // minutes, load a minute but only when the load wait is what left
        // too little for a pass; a slice that reached selection, saw no
        // pressure, spent its budget before the pressure check or failed is
        // not pressure-blocked.
        let load = SlicePressure {
            memory: false,
            load: true,
        };
        let enough = Some(ARTIFACT_WORKER_CAPACITY_REMOVAL_MIN_SLICE);
        let blocked = |removed, selection_ran, stop, remaining_at_check, pressure| {
            capacity_slice_blocked_by_pressure(
                removed,
                selection_ran,
                stop,
                remaining_at_check,
                pressure,
            )
            .map(pressure_blocked_retry_ms)
        };
        use CapacitySliceStop::{Budget, Failed, MemoryBackoff};
        assert_eq!(
            blocked(0, false, MemoryBackoff, enough, SlicePressure::default()),
            ten_minutes
        );
        assert_eq!(blocked(0, false, MemoryBackoff, None, load), ten_minutes);
        assert_eq!(blocked(0, false, Budget, enough, load), Some(60_000));
        // The budget ran out on counting or other pre-selection work: the
        // slice never reached the pressure check, or reached it with less
        // than a minimum slice left, whatever load it saw.
        assert_eq!(blocked(0, false, Budget, None, load), None);
        assert_eq!(
            blocked(
                0,
                false,
                Budget,
                Some(ARTIFACT_WORKER_CAPACITY_REMOVAL_MIN_SLICE - Duration::from_millis(1)),
                load
            ),
            None
        );
        // A pass that failed under load is a failure, not pressure.
        assert_eq!(blocked(0, false, Failed, enough, load), None);
        assert_eq!(blocked(0, true, Budget, enough, load), None);
        assert_eq!(blocked(1, false, Budget, enough, load), None);
        assert_eq!(
            blocked(0, false, Budget, enough, SlicePressure::default()),
            None
        );
        assert_eq!(load.as_str(), Some("load"));
        assert_eq!(SlicePressure::default().as_str(), None);
        assert_eq!(
            SlicePressure {
                memory: true,
                load: true
            }
            .as_str(),
            Some("memory_and_load")
        );
        assert_eq!(
            capacity_stop_retry_ms(CapacitySliceStop::RemovalFailures, None, 1, 0, zero),
            Some(ARTIFACT_WORKER_CAPACITY_REMOVAL_RETRY_MS)
        );
        assert_eq!(
            capacity_stop_retry_ms(CapacitySliceStop::Failed, None, 2, 0, zero),
            Some(60_000)
        );
        // Removed nothing but kept checkouts at the last step: at least a
        // minute, whatever stopped the slice.
        let lap = Some(ARTIFACT_WORKER_CAPACITY_REMOVAL_LAP_PROGRESS_RETRY_MS);
        for stop in [
            CapacitySliceStop::KeptOnlyLimit,
            CapacitySliceStop::NothingSelected,
            CapacitySliceStop::Budget,
        ] {
            assert_eq!(
                capacity_stop_retry_ms(stop, lap, 0, 2, zero),
                Some(60_000),
                "{stop:?}"
            );
        }
        assert_eq!(
            capacity_stop_retry_ms(CapacitySliceStop::NothingSelected, lap, 0, 0, zero),
            lap
        );
        assert_eq!(
            capacity_stop_retry_ms(CapacitySliceStop::KeptOnlyLimit, None, 1, 4, zero),
            None
        );
        assert_eq!(
            capacity_stop_retry_ms(
                CapacitySliceStop::SliceDeadline,
                None,
                1,
                0,
                Duration::from_millis(9_000)
            ),
            Some(9_000)
        );
        assert_eq!(
            capacity_stop_retry_ms(CapacitySliceStop::Cap, None, 12, 0, zero),
            None
        );
    }

    /// A worker run's tally adds up its own slices and starts over for the
    /// next run; its duty cycle is a whole percent of the run's wall time.
    #[test]
    fn a_worker_run_tally_counts_its_own_slices() {
        let run = Instant::now();
        let second = Duration::from_secs(1);
        let first = tally_worker_run_slice(run, 1, second, second * 3);
        assert_eq!((first.slices, first.removed), (1, 1));
        let both = tally_worker_run_slice(run, 0, second, second);
        assert_eq!((both.slices, both.removed), (2, 1));
        assert_eq!((both.deleting, both.waiting), (second * 2, second * 4));
        let next_run = run + Duration::from_millis(1);
        let fresh = tally_worker_run_slice(next_run, 2, Duration::ZERO, second);
        assert_eq!((fresh.slices, fresh.removed), (1, 2));
        assert_eq!(percent_of(second, second * 4), 25);
        assert_eq!(percent_of(second * 5, second * 4), 100);
        assert_eq!(percent_of(second, Duration::ZERO), 0);
    }

    /// Resuming a confirmed journal inside a broker open fails fast on a held
    /// GC lock and announces nothing: only the operator's `gc apply` waits.
    #[test]
    fn a_journal_resume_fails_fast_on_a_held_gc_lock_without_a_notice() {
        let root = tempfile::tempdir().unwrap();
        let (_storage, mut broker) = pacing_fixture_broker(root.path());
        let held = GcLock::acquire(root.path()).unwrap();
        let started = Instant::now();
        let error = broker
            .gc_apply_bounded(&"a".repeat(64), Some(25))
            .unwrap_err();
        let elapsed = started.elapsed();
        drop(held);
        assert!(matches!(error, BrokerOpError::GcLocked { .. }), "{error:?}");
        assert!(elapsed < Duration::from_secs(5), "{elapsed:?}");
        let notices = root.path().join(".aethyme/run").join(GC_LOCK_WAITERS_DIR);
        assert!(
            std::fs::read_dir(&notices)
                .ok()
                .is_none_or(|mut entries| entries.next().is_none()),
            "a broker open must not ask the worker to yield"
        );
    }

    /// The lock file never appears without its PID, and a PID-less lock file
    /// is held while it is young (a holder still writing it) and stale only
    /// once it is old.
    #[test]
    fn the_gc_lock_file_carries_its_pid_and_a_young_empty_one_is_held() {
        let root = tempfile::tempdir().unwrap();
        std::fs::create_dir(root.path().join(".aethyme")).unwrap();
        let path = root.path().join(".aethyme/gc.lock");
        let lock = GcLock::acquire(root.path()).unwrap();
        assert_eq!(
            std::fs::read_to_string(&path).unwrap().trim(),
            std::process::id().to_string()
        );
        let leftovers = std::fs::read_dir(root.path().join(".aethyme"))
            .unwrap()
            .flatten()
            .filter(|entry| entry.file_name().to_string_lossy().starts_with(".gc.lock."))
            .count();
        assert_eq!(leftovers, 0, "the staged PID file is removed");
        drop(lock);
        assert!(!path.exists());

        std::fs::write(&path, b"").unwrap();
        assert!(
            matches!(
                GcLock::acquire(root.path()),
                Err(BrokerOpError::GcLocked { .. })
            ),
            "a young empty lock file is being written"
        );
        let old = std::time::SystemTime::now() - GC_LOCK_FILE_WRITE_GRACE - Duration::from_secs(5);
        std::fs::File::options()
            .write(true)
            .open(&path)
            .unwrap()
            .set_modified(old)
            .unwrap();
        let lock = GcLock::acquire(root.path()).expect("an old empty lock file is stale");
        drop(lock);
    }

    /// Steady removal waits a minute after a removal, briefly after a held
    /// lock, and 5, 10, 20, then at most 30 minutes after slices in a row
    /// that removed nothing.
    #[test]
    fn steady_removal_backs_off_on_a_ladder_and_keeps_its_smaller_limits() {
        assert_eq!(steady_removal_retry_ms(1, false, true, 3), 60_000);
        assert_eq!(
            steady_removal_retry_ms(0, true, true, 3),
            ARTIFACT_WORKER_CAPACITY_REMOVAL_LOCK_BUSY_RETRY_MS
        );
        let ladder = (1..=6)
            .map(|streak| steady_removal_retry_ms(0, false, true, streak) / 60_000)
            .collect::<Vec<_>>();
        assert_eq!(ladder, vec![5, 10, 20, 30, 30, 30]);
        // An unfinished lap that moved: a minute, whatever the streak.
        for streak in 1..=6 {
            assert_eq!(steady_removal_retry_ms(0, false, false, streak), 60_000);
        }
        let steady = CapacitySliceLimits::WORKER.for_trigger(CheckoutRemovalTrigger::Steady);
        assert_eq!(steady.removals, 4);
        assert_eq!(steady.kept_only_passes, 2);
        assert_eq!(steady.budget, Duration::from_secs(60));
        assert_eq!(steady.pass_budget, CapacitySliceLimits::WORKER.pass_budget);
        assert_eq!(
            CapacitySliceLimits::WORKER.for_trigger(CheckoutRemovalTrigger::Pressure),
            CapacitySliceLimits::WORKER,
            "pressure keeps the capacity limits"
        );
        // A pacer back-off or repeated failed removals still wait ten minutes.
        assert_eq!(
            capacity_stop_retry_ms(
                CapacitySliceStop::RemovalFailures,
                Some(steady_removal_retry_ms(0, false, true, 1)),
                0,
                0,
                Duration::ZERO,
            ),
            Some(ARTIFACT_WORKER_CAPACITY_REMOVAL_RETRY_MS)
        );
    }

    /// A steady pass that selected nothing goes on while it moved the lap
    /// or judged something, stops at the end of the lap, and stops when it
    /// moved nothing; only a finished (or stuck) lap counts as idle.
    #[test]
    fn a_steady_pass_that_moved_the_lap_is_progress_not_an_empty_slice() {
        assert_eq!(steady_pass_continues(false, true, 0), None);
        assert_eq!(steady_pass_continues(false, false, 9), None);
        assert_eq!(
            steady_pass_continues(true, true, 9),
            Some(CapacitySliceStop::LapComplete)
        );
        assert_eq!(
            steady_pass_continues(false, false, 0),
            Some(CapacitySliceStop::NothingSelected)
        );
        assert!(!steady_slice_lap_idle(false, true), "unfinished and moving");
        assert!(steady_slice_lap_idle(true, true), "the lap ended");
        assert!(steady_slice_lap_idle(false, false), "nothing moved");
    }

    /// A temporary repository root with a real `.aethyme` directory.
    #[cfg(unix)]
    fn waiter_root() -> tempfile::TempDir {
        let temporary = tempfile::tempdir().unwrap();
        std::fs::create_dir(temporary.path().join(".aethyme")).unwrap();
        temporary
    }

    /// Only a fresh notice of a live process other than this one counts as a
    /// waiting foreground command; a dead waiter's file is cleared, and a
    /// notice is removed when its waiter stops waiting.
    #[cfg(unix)]
    #[test]
    fn a_gc_lock_waiter_notice_counts_only_live_other_processes() {
        let temporary = waiter_root();
        let root = temporary.path();
        assert_eq!(foreground_gc_lock_waiter(root), None, "no directory");
        let own = GcLockWaiterNotice::announce(root).expect("announced");
        assert!(own.path.is_file());
        assert_eq!(
            foreground_gc_lock_waiter(root),
            None,
            "this process is not a waiter"
        );
        let mut child = std::process::Command::new("sleep")
            .arg("60")
            .spawn()
            .unwrap();
        let directory = gc_lock_waiters_dir(root, false).unwrap();
        let child_file = directory.join(child.id().to_string());
        std::fs::write(&child_file, b"").unwrap();
        // Something that is not an empty notice is never counted or removed.
        let stranger = directory.join("not-a-pid");
        std::fs::write(&stranger, b"x").unwrap();
        let seen = foreground_gc_lock_waiter(root);
        let _ = child.kill();
        let _ = child.wait();
        assert_eq!(seen, Some(i64::from(child.id())));
        assert_eq!(
            foreground_gc_lock_waiter(root),
            None,
            "a dead waiter does not count"
        );
        assert!(!child_file.exists(), "and its file is cleared");
        assert!(stranger.is_file());
        let own_file = own.path.clone();
        drop(own);
        assert!(!own_file.exists());
    }

    /// A notice older than any foreground wait is stale even when its PID
    /// belongs to a live process (a killed waiter whose PID was reused): it
    /// is removed instead of disabling background removal.
    #[cfg(unix)]
    #[test]
    fn a_stale_gc_lock_waiter_notice_expires() {
        let temporary = waiter_root();
        let root = temporary.path();
        let directory = gc_lock_waiters_dir(root, true).unwrap();
        let mut child = std::process::Command::new("sleep")
            .arg("60")
            .spawn()
            .unwrap();
        let notice = directory.join(child.id().to_string());
        std::fs::write(&notice, b"").unwrap();
        let old =
            std::time::SystemTime::now() - GC_LOCK_WAITER_NOTICE_MAX_AGE - Duration::from_secs(5);
        std::fs::File::options()
            .write(true)
            .open(&notice)
            .unwrap()
            .set_modified(old)
            .unwrap();
        let seen = foreground_gc_lock_waiter(root);
        let _ = child.kill();
        let _ = child.wait();
        assert_eq!(seen, None, "a stale notice does not count");
        assert!(!notice.exists(), "and is removed");
        assert!(GC_LOCK_WAITER_NOTICE_MAX_AGE > GC_LOCK_FOREGROUND_WAIT);
    }

    /// A foreground command waiting for a held GC lock announces itself for
    /// as long as it waits, then takes the lock once it is released.
    #[cfg(unix)]
    #[test]
    fn waiting_for_the_gc_lock_announces_the_waiter() {
        let temporary = waiter_root();
        let root = temporary.path().to_path_buf();
        let held = GcLock::acquire(&root).unwrap();
        let waiter_root = root.clone();
        let waiter = std::thread::spawn(move || {
            GcLock::acquire_waiting(&waiter_root, Duration::from_secs(20)).map(drop)
        });
        let notice = root
            .join(".aethyme/run")
            .join(GC_LOCK_WAITERS_DIR)
            .join(std::process::id().to_string());
        let mut announced = false;
        for _ in 0..80 {
            if notice.is_file() {
                announced = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        drop(held);
        assert!(waiter.join().unwrap().is_ok(), "the waiter takes the lock");
        assert!(announced, "the waiter announced itself while it waited");
        assert!(!notice.exists(), "and withdrew the notice");
        // Without a holder there is nothing to wait for or announce.
        drop(GcLock::acquire_waiting(&root, Duration::from_secs(20)).unwrap());
        assert!(!notice.exists());
    }

    #[test]
    fn a_slice_reaches_selection_only_by_a_pass_or_a_held_lock() {
        assert!(!capacity_slice_selection_ran(0, false));
        assert!(capacity_slice_selection_ran(1, false));
        assert!(capacity_slice_selection_ran(0, true));
    }

    /// Slices that keep running out of time before selection back off
    /// instead of counting checkouts every minute forever.
    #[test]
    fn repeated_out_of_time_slices_back_off_to_ten_minutes() {
        assert_eq!(out_of_time_retry_ms(1), 60_000);
        assert_eq!(out_of_time_retry_ms(2), 120_000);
        assert_eq!(out_of_time_retry_ms(3), 240_000);
        assert_eq!(out_of_time_retry_ms(4), 480_000);
        assert_eq!(
            out_of_time_retry_ms(5),
            ARTIFACT_WORKER_CAPACITY_REMOVAL_RETRY_MS
        );
        assert_eq!(
            out_of_time_retry_ms(40),
            ARTIFACT_WORKER_CAPACITY_REMOVAL_RETRY_MS
        );
    }

    /// A slice whose budget ran out before one removal pass started judged
    /// nothing, so it must come back within a minute, never after the
    /// ten-minute "nothing removable" back-off, even with an incomplete index
    /// and no progress.
    #[test]
    fn a_slice_that_ran_out_of_time_before_selection_retries_soon() {
        assert_eq!(
            capacity_removal_retry_ms(0, false, true, false, false),
            Some(ARTIFACT_WORKER_CAPACITY_REMOVAL_LAP_RETRY_MS)
        );
        assert_eq!(
            capacity_removal_retry_ms(0, false, false, false, false),
            Some(ARTIFACT_WORKER_CAPACITY_REMOVAL_LAP_RETRY_MS)
        );
    }

    #[test]
    fn an_old_environment_cache_journal_directs_archive_then_replan() {
        let digest = "a".repeat(64);
        let candidate = crate::GcEnvironmentCacheCandidate {
            path: "/host/environments/cache/builds/repo/component/digest".into(),
            repository: String::new(),
            component: "component".into(),
            digest: "digest".into(),
            cache_root: String::new(),
            cache_root_device: 0,
            cache_root_inode: 0,
            entry_device: 0,
            entry_inode: 0,
            cache_key: None,
            deletion_started: false,
            estimated_bytes: 1,
            estimated_inodes: None,
            last_used_at_ms: None,
            reason: "legacy fixture".into(),
        };
        let mut journal = GcJournal {
            schema_version: GC_PLAN_SCHEMA_VERSION,
            digest: digest.clone(),
            evaluated_at: 0,
            age_anchor_ms: Some(0),
            policy: crate::retention::RetentionPolicy::default(),
            remaining_rows: Vec::new(),
            remaining_files: Vec::new(),
            remaining_worktrees: Vec::new(),
            remaining_artifacts: Vec::new(),
            remaining_orphans: Vec::new(),
            remaining_gate_caches: Vec::new(),
            remaining_environment_caches: vec![candidate],
            remaining_checkpoint_pin_releases: Vec::new(),
            remaining_publication_exposure_expiries: Vec::new(),
            remaining_recovery_archives: Vec::new(),
            rows_removed: 0,
            files_completed: Vec::new(),
            sessions_cleaned: Vec::new(),
            artifacts_reclaimed: Vec::new(),
            orphans_removed: Vec::new(),
            gate_caches_reclaimed: Vec::new(),
            environment_caches_reclaimed: Vec::new(),
            checkpoint_pins_released: Vec::new(),
            publication_exposures_expired: Vec::new(),
            recovery_archives_removed: Vec::new(),
            files_skipped: Vec::new(),
            reclaimed_bytes: 0,
        };

        let action = gc_recovery_action(&journal, false).unwrap();
        assert_eq!(
            action,
            format!("aethyme broker gc abandon --confirm {digest}")
        );
        assert_eq!(journal.remaining_environment_caches.len(), 1);

        {
            let candidate = &mut journal.remaining_environment_caches[0];
            candidate.repository = "tmprepo".into();
            candidate.digest = "0123456789abcdef".into();
            candidate.path =
                "/host/environments/cache/builds/tmprepo/component/0123456789abcdef".into();
            candidate.cache_root = "/host/environments/cache".into();
            candidate.cache_root_device = 1;
            candidate.cache_root_inode = 2;
            candidate.entry_device = 1;
            candidate.entry_inode = 3;
        }
        let expected_abandon = format!("aethyme broker gc abandon --confirm {digest}");
        assert_eq!(
            gc_recovery_action(&journal, false).as_deref(),
            Some(expected_abandon.as_str()),
            "an identity-bound legacy candidate without its build lock still requires archive and replan"
        );

        journal.remaining_environment_caches[0].cache_key = Some(format!(
            "aethyme-env-build:/tmp/repo:component:0123456789abcdef{}",
            "a".repeat(48)
        ));
        let expected = format!("aethyme broker gc apply --confirm {digest}");
        assert_eq!(
            gc_recovery_action(&journal, false).as_deref(),
            Some(expected.as_str())
        );
    }

    enum ArtifactSweepTestMutation {
        InterruptAfterFirstUnlink {
            path: PathBuf,
            attempts: usize,
        },
        RewriteFileBeforeRemoval {
            path: PathBuf,
            file: PathBuf,
            contents: String,
            fired: bool,
        },
        #[cfg(unix)]
        ReplaceDirectoryWithSymlink {
            trigger_path: PathBuf,
            replaced_path: PathBuf,
            moved_to: PathBuf,
            referent: PathBuf,
            fired: bool,
        },
    }

    std::thread_local! {
        // Observe the real launch boundary without bypassing test suppression
        // or spawning detached processes in the test runner.
        pub(super) static ARTIFACT_WORKER_ADMISSION_ATTEMPTS: RefCell<Vec<bool>> =
            const { RefCell::new(Vec::new()) };
        static ARTIFACT_SWEEP_TEST_MUTATION_INTERRUPT: RefCell<Option<ArtifactSweepTestMutation>> =
            const { RefCell::new(None) };
        // Host deleter lock directory for this test thread; `None` keeps
        // worker tests off any real host state directory.
        pub(super) static HOST_DELETER_DIRECTORY: RefCell<Option<PathBuf>> =
            const { RefCell::new(None) };
    }

    fn pacing_fixture_broker(root: &Path) -> (crate::test_storage::TestStorage, Broker) {
        git(root, &["init", "-q", "-b", "main"]);
        std::fs::write(root.join("README.md"), "fixture\n").unwrap();
        git(root, &["add", "README.md"]);
        git(root, &["commit", "-qm", "init"]);
        std::fs::create_dir_all(root.join(".aethyme")).unwrap();
        std::fs::write(
            root.join(".aethyme/broker.toml"),
            "[retention]\nartifact_sweep_budget_ms = 0\n",
        )
        .unwrap();
        let storage = crate::test_storage::TestStorage::new();
        let broker = storage.open(root).unwrap();
        (storage, broker)
    }

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    #[test]
    fn environment_cache_inventory_uses_the_broker_host_state() {
        let repository = tempfile::tempdir().unwrap();
        let (storage, mut broker) = pacing_fixture_broker(repository.path());
        let root = storage.host_state_dir().join("environments");
        let cache = root.join("cache");
        std::fs::create_dir_all(&cache).unwrap();
        std::fs::create_dir(cache.join("unexpected-directory")).unwrap();

        let plan = broker.gc_plan_recorded().unwrap();
        let inventory = plan.environment_cache.expect("fixture inventory");
        assert!(
            Path::new(&inventory.root).starts_with(&root),
            "{inventory:?}"
        );
        assert_eq!(inventory.refusal_code.as_deref(), Some("unsafe_path"));
        assert!(plan.environment_caches.is_empty());
    }

    #[test]
    fn the_measurement_lock_lives_in_the_host_deleter_directory() {
        let host = tempfile::tempdir().unwrap();
        HOST_DELETER_DIRECTORY.with(|directory| {
            *directory.borrow_mut() = Some(host.path().to_path_buf());
        });
        assert_eq!(
            measurement_host_lock_directory().as_deref(),
            Some(host.path())
        );
        // Without one the measurement lane skips its walk.
        HOST_DELETER_DIRECTORY.with(|directory| *directory.borrow_mut() = None);
        assert_eq!(measurement_host_lock_directory(), None);
    }

    /// Any number of repositories asking for a worker while one runs get
    /// none: the lock is the host's, not the repository's.
    #[test]
    fn one_detached_worker_runs_for_the_whole_host() {
        let host = tempfile::tempdir().unwrap();
        HOST_DELETER_DIRECTORY.with(|directory| {
            *directory.borrow_mut() = Some(host.path().to_path_buf());
        });
        assert!(!host_artifact_worker_is_running_in(
            host_deleter_lock_directory()
        ));
        let HostWorkerSlot::Held(first) = try_host_artifact_worker_slot() else {
            panic!("the first worker takes the host slot");
        };
        for _ in 0..8 {
            assert!(host_artifact_worker_is_running_in(
                host_deleter_lock_directory()
            ));
            assert!(matches!(
                try_host_artifact_worker_slot(),
                HostWorkerSlot::Busy
            ));
        }
        drop(first);
        assert!(!host_artifact_worker_is_running_in(
            host_deleter_lock_directory()
        ));
        assert!(matches!(
            try_host_artifact_worker_slot(),
            HostWorkerSlot::Held(_)
        ));
        HOST_DELETER_DIRECTORY.with(|directory| *directory.borrow_mut() = None);
        assert!(matches!(
            try_host_artifact_worker_slot(),
            HostWorkerSlot::Unavailable
        ));
    }

    #[test]
    fn host_deleter_lock_serialises_workers_across_repositories() {
        let host = tempfile::tempdir().unwrap();
        let poll = Duration::from_secs(2);
        let (first, waited) =
            wait_for_host_deleter_slot(Some(host.path()), Duration::ZERO, poll, |_| unreachable!());
        assert!(matches!(first, HostDeleterSlot::Held(_)));
        assert_eq!(waited, Duration::ZERO);

        // A second repository's worker polls with a fake sleep and gives up
        // after its wait, never deleting in parallel.
        let mut slept = Duration::ZERO;
        let (second, waited) =
            wait_for_host_deleter_slot(Some(host.path()), Duration::from_secs(5), poll, |step| {
                slept += step
            });
        assert!(matches!(second, HostDeleterSlot::Busy));
        assert_eq!(waited, Duration::from_secs(5));
        assert_eq!(slept, Duration::from_secs(5));

        // Released, the next worker takes it at once.
        drop(first);
        let (third, waited) =
            wait_for_host_deleter_slot(Some(host.path()), Duration::ZERO, poll, |_| unreachable!());
        assert!(matches!(third, HostDeleterSlot::Held(_)));
        assert_eq!(waited, Duration::ZERO);
        // Without a host state directory the worker proceeds unserialised.
        assert!(matches!(
            wait_for_host_deleter_slot(None, Duration::ZERO, poll, |_| unreachable!()).0,
            HostDeleterSlot::Unavailable
        ));
    }

    /// A pinned lane that cannot get the host deleter slot leaves its
    /// request durable and runs nothing; the run records how long it waited
    /// and how many deferred requests it served.
    #[test]
    fn a_lane_that_cannot_pin_the_host_deleter_slot_leaves_its_request_durable() {
        let root = tempfile::tempdir().unwrap();
        let host = tempfile::tempdir().unwrap();
        let (_storage, mut broker) = pacing_fixture_broker(root.path());
        broker
            .artifact_sweep_meta_set(ARTIFACT_SWEEP_RECOVERY_REQUESTED_KEY, "5")
            .unwrap();
        broker.record_coalesced_artifact_worker_request().unwrap();
        // Another repository's worker holds the machine's deleter slot.
        let (held, _) = wait_for_host_deleter_slot(
            Some(host.path()),
            Duration::ZERO,
            Duration::from_millis(1),
            |_| unreachable!(),
        );
        assert!(matches!(held, HostDeleterSlot::Held(_)));

        let clock = unattended_pacing::FakeClock::new();
        let scope = unattended_pacing::install(
            unattended_pacing::UnattendedPacer::new(
                unattended_pacing::UnlinkRate::Limited(1_000),
                Box::new(clock),
                Box::new(unattended_pacing::Scripted {
                    samples: vec![unattended_pacing::PressureSample::default()],
                    reads: Default::default(),
                }),
            )
            .with_host_directory(Some(host.path().to_path_buf())),
        );
        let coalesced = broker.take_coalesced_artifact_worker_requests().unwrap();
        unattended_pacing::record_requests_coalesced(coalesced);
        let mut ran = false;
        let lane = broker
            .with_host_deleter_pin(|_| {
                ran = true;
                Ok(())
            })
            .unwrap();
        assert!(lane.is_none() && !ran, "the loser must not delete");
        broker.persist_unattended_pacing_summary();
        drop(scope);

        assert!(broker.artifact_sweep_recovery_requested().unwrap());
        let pacing = broker
            .last_artifact_sweep_report()
            .unwrap()
            .map(|report| report.unattended_pacing);
        // No sweep report exists yet, so the summary is read directly.
        assert!(pacing.is_none());
        let namespace = broker.artifact_sweep_namespace().unwrap().to_string();
        let stored = broker
            .store()
            .meta_get(&scoped_artifact_sweep_key(
                &namespace,
                ARTIFACT_SWEEP_PACING_SUMMARY_KEY,
            ))
            .unwrap()
            .unwrap();
        let summary: UnattendedPacingSummary = serde_json::from_str(&stored).unwrap();
        // The pin's bounded wait, not a quarter of an hour.
        assert_eq!(summary.host_lock_wait_ms, 10_000);
        assert_eq!(summary.host_slot_busy, 1);
        assert_eq!(summary.host_slot_held_ms, 0);
        assert_eq!(summary.requests_coalesced, 1);
        assert_eq!(summary.entries_removed, 0);
        // The count was consumed by this run.
        assert_eq!(broker.take_coalesced_artifact_worker_requests().unwrap(), 0);
    }

    #[test]
    fn a_live_worker_skips_the_due_checks_and_counts_the_request_as_coalesced() {
        let root = tempfile::tempdir().unwrap();
        let (_storage, mut broker) = pacing_fixture_broker(root.path());
        // No worker: the due checks run, nothing is counted, and the probe
        // left the lock free for the launch that may follow.
        assert!(
            !broker
                .worker_admission_coalesced_into_live_worker(root.path())
                .unwrap()
        );
        assert_eq!(broker.take_coalesced_artifact_worker_requests().unwrap(), 0);
        let launch = try_artifact_sweep_worker_lock(root.path()).unwrap();
        assert!(launch.is_some(), "the probe kept the worker lock");
        // A worker holds its singleton: the due checks are skipped and the
        // request is counted once per open, as a coalesced request.
        for _ in 0..2 {
            assert!(
                broker
                    .worker_admission_coalesced_into_live_worker(root.path())
                    .unwrap()
            );
        }
        assert_eq!(broker.take_coalesced_artifact_worker_requests().unwrap(), 2);
        drop(launch);
        assert!(
            !broker
                .worker_admission_coalesced_into_live_worker(root.path())
                .unwrap()
        );
    }

    #[test]
    fn coalesced_requests_are_counted_once_per_run() {
        let root = tempfile::tempdir().unwrap();
        let (_storage, mut broker) = pacing_fixture_broker(root.path());
        assert_eq!(broker.take_coalesced_artifact_worker_requests().unwrap(), 0);
        for _ in 0..3 {
            broker.record_coalesced_artifact_worker_request().unwrap();
        }
        assert_eq!(broker.take_coalesced_artifact_worker_requests().unwrap(), 3);
        assert_eq!(broker.take_coalesced_artifact_worker_requests().unwrap(), 0);
    }

    fn idle_last_pass(broker: &Broker, ended_ms: i64) {
        let fingerprint = broker.pass_pacing_fingerprint().expect("fingerprint");
        pass_pacing::write_last_pass(
            broker.store_ref(),
            &pass_pacing::LastPass {
                ended_ms,
                acted: false,
                fingerprint,
            },
        );
    }

    fn admission_counters(
        broker: &mut Broker,
        root: &Path,
    ) -> std::collections::BTreeMap<String, u64> {
        let recorder = crate::phase_telemetry::Recorder::default();
        let installed = crate::phase_telemetry::install(recorder.clone());
        broker.admit_artifact_sweep_worker(root, false).unwrap();
        drop(installed);
        recorder
            .totals()
            .1
            .iter()
            .map(|(name, count)| (name.to_string(), *count))
            .collect()
    }

    #[test]
    fn an_idle_unattended_pass_inside_the_window_is_skipped() {
        let root = tempfile::tempdir().unwrap();
        let (_storage, mut broker) = pacing_fixture_broker(root.path());
        // The first admission claims the one-shot main-checkout sync slot,
        // which is a hard trigger; the next one has only soft lanes due.
        admission_counters(&mut broker, root.path());
        idle_last_pass(&broker, now_ms());
        let counters = admission_counters(&mut broker, root.path());
        assert_eq!(
            counters.get("gc_pass_pacing_skipped_idle_window"),
            Some(&1),
            "{counters:?}"
        );
        assert!(!counters.contains_key("gc_pass_pacing_ran_new_work"));
        assert!(!counters.contains_key("worker_admission_launch"));
    }

    #[test]
    fn new_work_since_the_last_pass_is_admitted_immediately() {
        let root = tempfile::tempdir().unwrap();
        let (_storage, mut broker) = pacing_fixture_broker(root.path());
        admission_counters(&mut broker, root.path());
        idle_last_pass(&broker, now_ms());
        // A closed session or a trashed checkout asks for a retirement run.
        std::thread::sleep(Duration::from_millis(2));
        broker.request_checkout_retirement_run();
        let counters = admission_counters(&mut broker, root.path());
        assert_eq!(
            counters.get("gc_pass_pacing_ran_new_work"),
            Some(&1),
            "{counters:?}"
        );
        assert!(!counters.contains_key("gc_pass_pacing_skipped_idle_window"));
    }

    #[test]
    fn an_idle_pass_older_than_the_window_is_admitted() {
        let root = tempfile::tempdir().unwrap();
        let (_storage, mut broker) = pacing_fixture_broker(root.path());
        admission_counters(&mut broker, root.path());
        idle_last_pass(&broker, now_ms() - pass_pacing::IDLE_WINDOW_MS - 1);
        let counters = admission_counters(&mut broker, root.path());
        assert_eq!(
            counters.get("gc_pass_pacing_ran_window_elapsed"),
            Some(&1),
            "{counters:?}"
        );
    }

    /// A worker started from a sandbox can close no session, so a sandboxed
    /// command leaves it to another one, for a bounded time.
    #[test]
    fn a_sandboxed_command_leaves_the_worker_to_an_unsandboxed_one_for_a_while() {
        const LEFT: &str = "worker_admission_left_to_unsandboxed";
        let root = tempfile::tempdir().unwrap();
        let (_storage, mut broker) = pacing_fixture_broker(root.path());
        admission_counters(&mut broker, root.path());
        idle_last_pass(&broker, now_ms());
        std::thread::sleep(Duration::from_millis(2));
        broker.request_checkout_retirement_run();

        let wait_from = |broker: &Broker, age_ms: i64| {
            broker
                .store_ref()
                .meta_set(SANDBOXED_WORKER_WAIT_KEY, &(now_ms() - age_ms).to_string())
                .unwrap();
        };
        {
            let _sandboxed = crate::sandbox_context::SandboxedOverride::set(true);
            let counters = admission_counters(&mut broker, root.path());
            assert_eq!(counters.get(LEFT), Some(&1), "{counters:?}");
            assert!(!counters.contains_key("worker_admission_launch"));
            let since = broker
                .sandboxed_worker_wait()
                .expect("the wait is recorded");
            admission_counters(&mut broker, root.path());
            assert_eq!(broker.sandboxed_worker_wait(), Some(since), "one wait");

            // Nobody came: the sandboxed command starts it after all.
            wait_from(&broker, SANDBOXED_WORKER_WAIT_MS + 1_000);
            let counters = admission_counters(&mut broker, root.path());
            assert!(!counters.contains_key(LEFT), "{counters:?}");
            assert!(counters.contains_key("worker_admission_launch"));

            // Also when sandboxed commands are hours apart.
            wait_from(&broker, 20 * SANDBOXED_WORKER_WAIT_MS);
            assert!(!admission_counters(&mut broker, root.path()).contains_key(LEFT));

            // A wait from a later clock starts over.
            wait_from(&broker, -SANDBOXED_WORKER_WAIT_MS);
            assert!(admission_counters(&mut broker, root.path()).contains_key(LEFT));
        }
        let counters = admission_counters(&mut broker, root.path());
        assert!(!counters.contains_key(LEFT), "{counters:?}");
        assert!(counters.contains_key("worker_admission_launch"));
    }

    #[test]
    fn an_empty_trigger_list_is_never_paced() {
        let root = tempfile::tempdir().unwrap();
        let (_storage, broker) = pacing_fixture_broker(root.path());
        idle_last_pass(&broker, now_ms());
        assert!(!broker.unattended_pass_paced(&[]));
        assert!(broker.unattended_pass_paced(&["compact"]));
    }

    #[test]
    fn every_admission_due_flag_has_a_trigger_name() {
        let none = AdmissionDue::default();
        assert!(none.triggers().is_empty());
        let single = [
            AdmissionDue {
                pressure_request: true,
                ..none
            },
            AdmissionDue {
                artifact_due: true,
                ..none
            },
            AdmissionDue {
                checkout_cleanup_due: true,
                ..none
            },
            AdmissionDue {
                session_retirement_due: true,
                ..none
            },
            AdmissionDue {
                compact_due: true,
                ..none
            },
            AdmissionDue {
                removal_trigger: Some(CheckoutRemovalTrigger::Pressure),
                ..none
            },
            AdmissionDue {
                removal_trigger: Some(CheckoutRemovalTrigger::Steady),
                ..none
            },
            AdmissionDue {
                measurement_due: true,
                ..none
            },
            AdmissionDue {
                checkout_retirement_due: true,
                ..none
            },
            AdmissionDue {
                main_checkout_sync_due: true,
                ..none
            },
        ];
        for due in single {
            let triggers = due.triggers();
            assert_eq!(triggers.len(), 1, "{due:?}");
            assert!(pass_pacing::trigger_counter(triggers[0]).is_some());
        }
    }

    #[test]
    fn an_explicit_request_is_never_paced() {
        let root = tempfile::tempdir().unwrap();
        let (_storage, mut broker) = pacing_fixture_broker(root.path());
        admission_counters(&mut broker, root.path());
        idle_last_pass(&broker, now_ms());
        // A pressure recovery request (the explicit lane) bypasses pacing.
        let recorder = crate::phase_telemetry::Recorder::default();
        let installed = crate::phase_telemetry::install(recorder.clone());
        broker
            .admit_artifact_sweep_worker(root.path(), true)
            .unwrap();
        drop(installed);
        let totals = recorder.totals().1;
        assert_eq!(totals.get("gc_pass_pacing_bypassed_hard_trigger"), Some(&1));
        assert!(!totals.contains_key("gc_pass_pacing_skipped_idle_window"));
        assert!(!pass_pacing::is_hard_trigger("compact"));
        assert!(
            broker.unattended_pass_paced(&["retirement_timer"]),
            "soft lanes alone are paced"
        );
        assert!(
            !broker.unattended_pass_paced(&["retirement_timer", "checkout_cleanup"]),
            "an explicit cleanup request is not"
        );
    }

    /// A worker whose singleton another worker keeps through the handoff
    /// wait gets no lock and says so, so it can exit successfully.
    #[test]
    fn a_second_worker_yields_to_the_active_one() {
        let root = tempfile::tempdir().unwrap();
        let (_storage, _broker) = pacing_fixture_broker(root.path());
        let held = acquire_artifact_sweep_worker_lock(root.path()).unwrap();
        let recorder = crate::phase_telemetry::Recorder::default();
        let installed = crate::phase_telemetry::install(recorder.clone());
        let lock =
            take_artifact_sweep_worker_lock_after_handoff(root.path(), 2, Duration::from_millis(1))
                .unwrap();
        drop(installed);
        assert!(lock.is_none());
        assert_eq!(
            recorder.totals().1.get("artifact_worker_already_active"),
            Some(&1)
        );
        drop(held);
        assert!(
            take_artifact_sweep_worker_lock_after_handoff(root.path(), 2, Duration::ZERO)
                .unwrap()
                .is_some()
        );
    }

    #[test]
    fn a_live_repository_worker_blocks_a_second_one() {
        let root = tempfile::tempdir().unwrap();
        let (_storage, _broker) = pacing_fixture_broker(root.path());
        let held = acquire_artifact_sweep_worker_lock(root.path()).unwrap();
        assert!(
            try_artifact_sweep_worker_lock(root.path())
                .unwrap()
                .is_none()
        );
        drop(held);
        assert!(
            try_artifact_sweep_worker_lock(root.path())
                .unwrap()
                .is_some()
        );
    }

    #[test]
    fn pacing_summary_is_attached_to_the_last_sweep_report() {
        let root = tempfile::tempdir().unwrap();
        let (_storage, mut broker) = pacing_fixture_broker(root.path());
        broker
            .persist_last_artifact_sweep_report(
                1,
                ArtifactSweepScope::AutomaticContinuation,
                &ArtifactSweepOutcome::no_work(true, None),
            )
            .unwrap();
        // Foreground: no pacer, nothing recorded, nothing attached.
        broker.persist_unattended_pacing_summary();
        let report = broker.last_artifact_sweep_report().unwrap().unwrap();
        assert!(report.unattended_pacing.is_none());
        let encoded = serde_json::to_value(&report).unwrap();
        assert!(encoded.get("unattended_pacing").is_none());

        let scope = unattended_pacing::install(unattended_pacing::UnattendedPacer::new(
            unattended_pacing::UnlinkRate::Unlimited,
            Box::new(unattended_pacing::FakeClock::new()),
            Box::new(unattended_pacing::Scripted {
                samples: vec![unattended_pacing::PressureSample::default()],
                reads: Default::default(),
            }),
        ));
        unattended_pacing::record_priority(BackgroundPriority {
            cpu_lowered: true,
            io_lowered: false,
        });
        broker.persist_unattended_pacing_summary();
        drop(scope);
        let report = broker.last_artifact_sweep_report().unwrap().unwrap();
        let pacing = report.unattended_pacing.unwrap();
        assert!(pacing.priority.cpu_lowered);
        assert!(!pacing.priority.io_lowered);
        assert_eq!(pacing.unlinks_per_second_limit, None);
        // The persisted sweep report itself keeps the shape older binaries
        // parse with `deny_unknown_fields`.
        let namespace = broker.artifact_sweep_namespace().unwrap().to_string();
        let stored = broker
            .store()
            .meta_get(&scoped_artifact_sweep_key(
                &namespace,
                ARTIFACT_SWEEP_LAST_REPORT_KEY,
            ))
            .unwrap()
            .unwrap();
        assert!(!stored.contains("unattended_pacing"));
    }

    struct ArtifactSweepTestMutationInterrupt {
        previous: Option<ArtifactSweepTestMutation>,
    }

    impl ArtifactSweepTestMutationInterrupt {
        fn after_first_unlink(path: &Path) -> Self {
            let previous = ARTIFACT_SWEEP_TEST_MUTATION_INTERRUPT.with(|state| {
                state.replace(Some(ArtifactSweepTestMutation::InterruptAfterFirstUnlink {
                    path: path.to_path_buf(),
                    attempts: 0,
                }))
            });
            Self { previous }
        }

        fn rewrite_file_before_removal(path: &Path, file: &Path, contents: &str) -> Self {
            let previous = ARTIFACT_SWEEP_TEST_MUTATION_INTERRUPT.with(|state| {
                state.replace(Some(ArtifactSweepTestMutation::RewriteFileBeforeRemoval {
                    path: path.to_path_buf(),
                    file: file.to_path_buf(),
                    contents: contents.to_owned(),
                    fired: false,
                }))
            });
            Self { previous }
        }

        #[cfg(unix)]
        fn replace_directory_with_symlink(
            trigger_path: &Path,
            replaced_path: &Path,
            moved_to: &Path,
            referent: &Path,
        ) -> Self {
            let previous = ARTIFACT_SWEEP_TEST_MUTATION_INTERRUPT.with(|state| {
                state.replace(Some(
                    ArtifactSweepTestMutation::ReplaceDirectoryWithSymlink {
                        trigger_path: trigger_path.to_path_buf(),
                        replaced_path: replaced_path.to_path_buf(),
                        moved_to: moved_to.to_path_buf(),
                        referent: referent.to_path_buf(),
                        fired: false,
                    },
                ))
            });
            Self { previous }
        }
    }

    impl Drop for ArtifactSweepTestMutationInterrupt {
        fn drop(&mut self) {
            let previous = self.previous.take();
            ARTIFACT_SWEEP_TEST_MUTATION_INTERRUPT.with(|state| {
                state.replace(previous);
            });
        }
    }

    pub(super) fn before_gc_artifact_removal_mutation(path: &Path) -> std::io::Result<()> {
        ARTIFACT_SWEEP_TEST_MUTATION_INTERRUPT.with(|state| {
            let mut state = state.borrow_mut();
            let Some(mutation) = state.as_mut() else {
                return Ok(());
            };
            match mutation {
                ArtifactSweepTestMutation::InterruptAfterFirstUnlink {
                    path: target,
                    attempts,
                } if target.as_path() == path => {
                    *attempts += 1;
                    if *attempts >= 2 {
                        Err(std::io::Error::new(
                            std::io::ErrorKind::Interrupted,
                            "test hook stopped after the first cache unlink",
                        ))
                    } else {
                        Ok(())
                    }
                }
                ArtifactSweepTestMutation::RewriteFileBeforeRemoval {
                    path: target,
                    file,
                    contents,
                    fired,
                } if target.as_path() == path && !*fired => {
                    *fired = true;
                    std::fs::write(file, contents.as_bytes())
                }
                #[cfg(unix)]
                ArtifactSweepTestMutation::ReplaceDirectoryWithSymlink {
                    trigger_path: target,
                    replaced_path,
                    moved_to,
                    referent,
                    fired,
                } if target.as_path() == path && !*fired => {
                    *fired = true;
                    std::fs::rename(replaced_path.as_path(), moved_to.as_path())?;
                    std::os::unix::fs::symlink(referent.as_path(), replaced_path.as_path())
                }
                _ => Ok(()),
            }
        })
    }

    #[test]
    fn interrupted_v6_archive_removal_keeps_its_prerequisite_refs() {
        let temporary = tempfile::tempdir().unwrap();
        let root = temporary.path().canonicalize().unwrap();
        git(&root, &["init", "-q", "-b", "main"]);
        std::fs::write(root.join("README.md"), "fixture\n").unwrap();
        std::fs::write(root.join(".gitignore"), "/.aethyme/\n").unwrap();
        git(&root, &["add", "README.md", ".gitignore"]);
        git(&root, &["commit", "-qm", "fixture"]);
        std::fs::create_dir_all(root.join(".aethyme")).unwrap();
        std::fs::write(
            root.join(".aethyme/broker.toml"),
            "[retention]\nrecovery_archive_days = 1\n",
        )
        .unwrap();

        let storage = crate::test_storage::TestStorage::new();
        let mut broker = storage.open(&root).unwrap();
        let session = broker
            .start_worktree("archive prerequisite fixture", None)
            .unwrap();
        let worktree = PathBuf::from(&session.worktree_path);
        std::fs::write(worktree.join("unique.txt"), "archive prerequisite\n").unwrap();
        git(&worktree, &["add", "unique.txt"]);
        git(&worktree, &["commit", "-qm", "unique archive work"]);
        broker.close(session.id).unwrap();
        let resolve_plan = broker
            .cleanup_resolve_retirement_plan(session.id, false)
            .unwrap();
        let archived = broker
            .cleanup_resolve_retirement_apply(session.id, &resolve_plan.digest, false)
            .unwrap();
        assert!(archived.worktree_removed);
        let archive = archived.archive;
        let initial_archive = broker.owned_recovery_archive(&archive).unwrap();
        assert!(!initial_archive.prerequisite_refs.is_empty());
        let pin_refs = initial_archive.prerequisite_refs.clone();

        let manifest_path = archive.join(crate::cleanup_resolve::MANIFEST_FILE);
        let mut manifest: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&manifest_path).unwrap()).unwrap();
        assert_eq!(manifest["schema_version"], 6, "{manifest}");
        let created_at_ms = manifest["created_at_ms"].as_i64().unwrap();
        let aged_at_ms = created_at_ms - 16 * MILLIS_PER_DAY;
        let retirement_path = archive.join("retirement.json");
        let mut retirement: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&retirement_path).unwrap()).unwrap();
        assert_eq!(retirement["archive_created_at_ms"], created_at_ms);
        retirement["archive_created_at_ms"] = serde_json::json!(aged_at_ms);
        let retirement_bytes = serde_json::to_vec(&retirement).unwrap();
        manifest["retirement_record_sha256"] =
            serde_json::json!(format!("{:x}", Sha256::digest(&retirement_bytes)));
        manifest["created_at_ms"] = serde_json::json!(aged_at_ms);
        std::fs::write(&retirement_path, retirement_bytes).unwrap();
        std::fs::write(
            &manifest_path,
            serde_json::to_vec_pretty(&manifest).unwrap(),
        )
        .unwrap();

        let reviewed = broker.gc_plan().unwrap();
        assert_eq!(reviewed.recovery_archives.len(), 1, "{reviewed:?}");
        for prerequisite in &pin_refs {
            let output = Command::new("git")
                .args(["rev-parse", "--verify", &prerequisite.ref_name])
                .current_dir(&root)
                .output()
                .unwrap();
            assert!(output.status.success(), "{}", prerequisite.ref_name);
            assert_eq!(
                String::from_utf8_lossy(&output.stdout).trim(),
                prerequisite.object_id
            );
        }

        let _interrupt_after_first_unlink =
            ArtifactSweepTestMutationInterrupt::after_first_unlink(&archive);
        let applied = broker.gc_apply(&reviewed.digest).unwrap();

        assert!(
            archive.exists(),
            "interrupted deletion leaves a partial archive"
        );
        assert!(
            applied.recovery_archives_removed.is_empty(),
            "partial deletion is not reported as complete: {applied:?}"
        );
        assert!(
            applied.failures.iter().any(|failure| {
                failure.contains("test hook stopped after the first cache unlink")
            })
        );
        for prerequisite in &pin_refs {
            let output = Command::new("git")
                .args(["rev-parse", "--verify", &prerequisite.ref_name])
                .current_dir(&root)
                .output()
                .unwrap();
            assert!(output.status.success(), "{}", prerequisite.ref_name);
            assert_eq!(
                String::from_utf8_lossy(&output.stdout).trim(),
                prerequisite.object_id
            );
        }
    }

    fn test_worker_retry_pending(broker: &mut Broker, now: i64) -> Result<bool, BrokerOpError> {
        let namespace = broker.ensure_artifact_sweep_namespace()?;
        worker_retry_pending(broker.store(), &namespace, now)
    }

    #[test]
    fn compact_batch_visits_multiple_candidates_without_another_worker() {
        let mut seen = Vec::new();
        let complete = run_compact_checkout_candidates(
            &[10, 11, 12],
            || AUTO_COMPACT_CHECKOUT_WORKER_RESERVE,
            |id| {
                seen.push(*id);
                Ok::<_, ()>(())
            },
        )
        .unwrap();
        assert!(complete);
        assert_eq!(seen, vec![10, 11, 12]);
    }

    #[test]
    fn compact_batch_preserves_archive_reserve_before_each_attempt() {
        let remaining = std::cell::Cell::new(AUTO_COMPACT_CHECKOUT_WORKER_RESERVE);
        let mut seen = Vec::new();
        let complete = run_compact_checkout_candidates(
            &[10, 11, 12],
            || remaining.get(),
            |id| {
                seen.push(*id);
                remaining
                    .set(crate::auto_cleanup::AUTO_COMPACTION_MIN_BUDGET - Duration::from_nanos(1));
                Ok::<_, ()>(())
            },
        )
        .unwrap();
        assert!(!complete);
        assert_eq!(seen, vec![10]);
        let complete = run_compact_checkout_candidates(
            &[11],
            || Duration::ZERO,
            |_| -> Result<(), ()> { panic!("expired reserve must not dispatch an attempt") },
        )
        .unwrap();
        assert!(!complete);
    }

    #[test]
    fn compact_batch_stops_on_store_error_and_bounds_candidate_count() {
        let mut seen = Vec::new();
        let error = run_compact_checkout_candidates(
            &[10, 11],
            || AUTO_COMPACT_CHECKOUT_WORKER_RESERVE,
            |id| {
                seen.push(*id);
                Err("database unavailable")
            },
        );
        assert_eq!(error, Err("database unavailable"));
        assert_eq!(seen, vec![10]);
        let candidates = (0..AUTO_COMPACT_CHECKOUT_BATCH_SIZE + 3).collect::<Vec<_>>();
        let mut seen = Vec::new();
        run_compact_checkout_candidates(
            &candidates,
            || AUTO_COMPACT_CHECKOUT_WORKER_RESERVE,
            |id| {
                seen.push(*id);
                Ok::<_, ()>(())
            },
        )
        .unwrap();
        assert_eq!(seen, candidates[..AUTO_COMPACT_CHECKOUT_BATCH_SIZE]);
    }

    /// A paced cache pass used to hold the GC lock for the whole cache lane
    /// (minutes), locking checkout removal out; each pass now ends within a
    /// slice and gives the lock back.
    #[test]
    fn a_worker_cache_pass_holds_the_gc_lock_for_at_most_one_slice() {
        assert_eq!(
            artifact_worker_cache_pass_budget(Some(Duration::from_secs(240))),
            ARTIFACT_WORKER_CACHE_PASS_SLICE
        );
        assert_eq!(
            artifact_worker_cache_pass_budget(Some(Duration::from_secs(4))),
            Duration::from_secs(4)
        );
        assert_eq!(
            artifact_worker_cache_pass_budget(None),
            ARTIFACT_WORKER_CACHE_PASS_SLICE
        );
    }

    #[test]
    fn compact_worker_has_separate_reserve_and_due_admission() {
        assert_eq!(
            artifact_worker_cache_lane_duration(false, false, false),
            ARTIFACT_SWEEP_WORKER_MAX_DURATION.saturating_sub(SESSION_RETIREMENT_WORKER_RESERVE)
        );
        assert_eq!(
            artifact_worker_cache_lane_duration(true, false, false),
            ARTIFACT_SWEEP_WORKER_MAX_DURATION.saturating_sub(
                AUTO_CHECKOUT_CLEANUP_WORKER_RESERVE
                    .saturating_add(SESSION_RETIREMENT_WORKER_RESERVE)
            )
        );
        assert_eq!(
            artifact_worker_cache_lane_duration(false, true, false),
            ARTIFACT_SWEEP_WORKER_MAX_DURATION.saturating_sub(
                AUTO_COMPACT_CHECKOUT_WORKER_RESERVE
                    .saturating_add(SESSION_RETIREMENT_WORKER_RESERVE)
            )
        );
        assert_eq!(
            artifact_worker_cache_lane_duration(true, true, false),
            ARTIFACT_SWEEP_WORKER_MAX_DURATION.saturating_sub(
                AUTO_CHECKOUT_CLEANUP_WORKER_RESERVE
                    .saturating_add(AUTO_COMPACT_CHECKOUT_WORKER_RESERVE)
                    .saturating_add(SESSION_RETIREMENT_WORKER_RESERVE)
            )
        );
        assert_eq!(
            artifact_worker_cache_lane_duration(false, false, true),
            ARTIFACT_SWEEP_WORKER_MAX_DURATION
                .saturating_sub(SESSION_RETIREMENT_WORKER_RESERVE.saturating_mul(2))
        );
        assert_eq!(
            artifact_worker_cache_lane_duration(true, true, true),
            ARTIFACT_SWEEP_WORKER_MAX_DURATION.saturating_sub(
                AUTO_CHECKOUT_CLEANUP_WORKER_RESERVE
                    .saturating_add(SESSION_RETIREMENT_WORKER_RESERVE)
                    .saturating_add(SESSION_RETIREMENT_WORKER_RESERVE)
                    .saturating_add(AUTO_COMPACT_CHECKOUT_WORKER_RESERVE)
            )
        );
        // Consume the full cache grant plus ordinary handoff time, then feed
        // that remaining budget into the compact-lane admission decision.
        let normal_handoff_overhead = Duration::from_secs(5);
        let compact_only_cache_budget = artifact_worker_cache_lane_duration(false, true, false);
        let compact_only_remaining = ARTIFACT_SWEEP_WORKER_MAX_DURATION
            .saturating_sub(compact_only_cache_budget.saturating_add(normal_handoff_overhead));
        assert_eq!(compact_only_cache_budget, Duration::from_secs(180));
        assert_eq!(compact_only_remaining, Duration::from_secs(115));
        assert_eq!(
            compact_checkout_worker_pass_budget(compact_only_remaining, false),
            Some(AUTO_COMPACT_CHECKOUT_WORKER_RESERVE)
        );
        assert_eq!(
            compact_checkout_worker_pass_budget(
                AUTO_COMPACT_CHECKOUT_WORKER_ADMISSION_MINIMUM - Duration::from_nanos(1),
                false,
            ),
            None
        );
        assert_eq!(
            compact_checkout_worker_pass_budget(AUTO_COMPACT_CHECKOUT_WORKER_RESERVE, false),
            Some(AUTO_COMPACT_CHECKOUT_WORKER_RESERVE)
        );

        let both_due_cache_budget = artifact_worker_cache_lane_duration(true, true, false);
        let both_due_remaining = ARTIFACT_SWEEP_WORKER_MAX_DURATION
            .saturating_sub(both_due_cache_budget.saturating_add(normal_handoff_overhead));
        let both_due_compact_budget =
            compact_checkout_worker_pass_budget(both_due_remaining, true).unwrap();
        assert_eq!(both_due_cache_budget, Duration::from_secs(120));
        assert_eq!(both_due_compact_budget, Duration::from_secs(90));
        assert_eq!(
            both_due_remaining.saturating_sub(both_due_compact_budget),
            Duration::from_secs(85)
        );
        assert_eq!(
            compact_checkout_worker_pass_budget(
                AUTO_CHECKOUT_CLEANUP_WORKER_RESERVE
                    .saturating_add(AUTO_COMPACT_CHECKOUT_WORKER_ADMISSION_MINIMUM)
                    .saturating_sub(Duration::from_nanos(1)),
                true,
            ),
            None
        );
        assert!(!compact_checkout_pending_is_due(
            true,
            Some(101),
            Some(200),
            100
        ));
        assert!(compact_checkout_pending_is_due(
            true,
            Some(99),
            Some(200),
            100
        ));
        assert!(compact_checkout_pending_is_due(false, None, Some(100), 100));
        assert!(!compact_checkout_pending_is_due(
            false,
            None,
            Some(101),
            100
        ));
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn compact_missing_checkout_reports_reason_and_keeps_request_pending() {
        let (_temporary, _storage, mut broker, _root) = closed_artifact_sweep_fixture();
        let (session_id, worktree, _) =
            closed_artifact_cache(&mut broker, "missing compact checkout");
        broker
            .store()
            .request_closed_spawned_checkout_compactions(&[session_id], 0, now_ms())
            .unwrap();
        std::fs::remove_dir_all(&worktree).unwrap();

        broker
            .auto_compact_checkout_candidate(session_id, Instant::now() + Duration::from_secs(30))
            .unwrap();

        let expected_status = format!(
            "compact_checkout_cohort_unavailable session={session_id} reason=checkout_missing"
        );
        assert_eq!(
            broker
                .artifact_sweep_meta_get(ARTIFACT_SWEEP_WORKER_STATUS_KEY)
                .unwrap()
                .as_deref(),
            Some(expected_status.as_str())
        );
        assert!(
            broker
                .store()
                .next_pending_checkout_compaction_at()
                .unwrap()
                .is_some(),
            "a missing closed checkout must remain pending until safe terminal reconciliation"
        );
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn compact_pass_removes_two_checkouts_with_fresh_cohorts_and_valid_archives() {
        let (_temporary, _storage, mut broker, root) = closed_artifact_sweep_fixture();
        let (first, first_path, _) = closed_artifact_cache(&mut broker, "compact batch first");
        let (second, second_path, _) = closed_artifact_cache(&mut broker, "compact batch second");
        for (path, payload) in [
            (&first_path, "first unique work"),
            (&second_path, "second unique work"),
        ] {
            std::fs::write(path.join("unique-commit.txt"), payload).unwrap();
            git(path, &["add", "unique-commit.txt"]);
            git(path, &["commit", "-qm", "preserved batch work"]);
            std::fs::write(path.join("recover-me.txt"), payload).unwrap();
        }
        std::fs::write(
            root.join(".aethyme/config.toml"),
            "[cleanup]\nauto_remove = true\nstrict = false\n",
        )
        .unwrap();
        std::fs::write(
            root.join(".aethyme/broker.toml"),
            "[retention]\ncompact_closed_worktrees = true\nclosed_worktree_grace_hours = 360\nauto_cleanup_worktrees_on_finish = false\nartifact_sweep_budget_ms = 0\n",
        ).unwrap();
        assert_eq!(
            broker
                .store()
                .request_closed_spawned_checkout_compactions(&[first, second], 360, now_ms(),)
                .unwrap(),
            2
        );
        assert_eq!(
            broker
                .store()
                .due_checkout_cleanup_compactions(now_ms(), 8)
                .unwrap(),
            vec![first, second]
        );

        broker
            .auto_compact_checkout_recovery_pass(
                Instant::now() + AUTO_COMPACT_CHECKOUT_WORKER_RESERVE,
            )
            .unwrap();

        assert!(
            !first_path.exists(),
            "first native checkout must be retired"
        );
        assert!(
            !second_path.exists(),
            "second proof must refresh after the first removal dirties the alias index"
        );
        assert!(
            broker
                .store()
                .due_checkout_cleanup_compactions(now_ms(), 8)
                .unwrap()
                .is_empty()
        );
        let archives = broker.recovery_archives().unwrap();
        assert!(archives.unowned.is_empty(), "{:?}", archives.unowned);
        assert_eq!(archives.owned.len(), 2);
        for id in [first, second] {
            let archive = archives.owned.iter().find(|a| a.session_id == id).unwrap();
            assert!(
                archive.holds_uncommitted,
                "untracked work must remain recoverable"
            );
            assert!(
                !archive.prerequisite_refs.is_empty(),
                "incremental archive roots must remain pinned"
            );
            assert!(archive.minimum_archive_retention_ms.unwrap() >= 15 * 24 * 60 * 60 * 1_000);
            for pin in &archive.prerequisite_refs {
                let output = std::process::Command::new("git")
                    .arg("-C")
                    .arg(&root)
                    .args(["rev-parse", "--verify", &pin.ref_name])
                    .output()
                    .unwrap();
                assert!(output.status.success());
                assert_eq!(
                    String::from_utf8_lossy(&output.stdout).trim(),
                    pin.object_id
                );
            }
        }
    }

    /// Two closed checkouts, a complete cohort index, and compaction on with
    /// nothing due, so a pass does only its index work.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    fn compaction_index_fixture() -> (
        tempfile::TempDir,
        crate::test_storage::TestStorage,
        Broker,
        i64,
    ) {
        let (temporary, storage, mut broker, root) = closed_artifact_sweep_fixture();
        let (first, _, _) = closed_artifact_cache(&mut broker, "cohort index first");
        closed_artifact_cache(&mut broker, "cohort index second");
        std::fs::write(
            root.join(".aethyme/broker.toml"),
            "[retention]\ncompact_closed_worktrees = true\nclosed_worktree_grace_hours = 360\nauto_cleanup_worktrees_on_finish = false\nartifact_sweep_budget_ms = 0\n",
        )
        .unwrap();
        (temporary, storage, broker, first)
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    fn cohort_index_state(
        broker: &mut Broker,
    ) -> crate::store::cleanup_cohort::CleanupCohortScanState {
        broker
            .store()
            .cleanup_cohort_scan_state(crate::store::cleanup_cohort::CLEANUP_COHORT_NAMESPACE)
            .unwrap()
            .unwrap()
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    fn run_compaction_index_pass(broker: &mut Broker) {
        broker
            .auto_compact_checkout_recovery_pass(
                Instant::now() + AUTO_COMPACT_CHECKOUT_WORKER_RESERVE,
            )
            .unwrap();
        assert_eq!(
            broker
                .artifact_sweep_meta_get(ARTIFACT_SWEEP_WORKER_STATUS_KEY)
                .unwrap()
                .as_deref(),
            Some("compact_checkout_seeded=0 no_due_candidates"),
            "the pass got past its index gate"
        );
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn a_second_compaction_pass_reuses_the_complete_cohort_index_without_writing() {
        let (_temporary, _storage, mut broker, _first) = compaction_index_fixture();
        run_compaction_index_pass(&mut broker);
        let before = cohort_index_state(&mut broker);
        assert!(before.complete);
        crate::store::cleanup_cohort::install_cohort_write_log_for_test(
            broker.store().connection(),
        );

        run_compaction_index_pass(&mut broker);

        // Rewinding a complete lap on every pass bumped the alias generation
        // and rewrote every session row, ancestor and group each time.
        let after = cohort_index_state(&mut broker);
        assert_eq!(after, before, "no lap is rewound and no page committed");
        assert_eq!(
            crate::store::cleanup_cohort::cohort_writes_for_test(broker.store().connection()),
            Vec::new()
        );
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn a_dirty_session_rewrites_only_its_own_cohort_row() {
        let (_temporary, _storage, mut broker, first) = compaction_index_fixture();
        run_compaction_index_pass(&mut broker);
        let before = cohort_index_state(&mut broker);
        // The stored row no longer matches what the path resolves to, and
        // the session is dirty: the drain rewrites that row and no other.
        assert_eq!(
            broker
                .store()
                .connection()
                .execute(
                    "UPDATE cleanup_cohort_scan_rows SET git_dir = '/stale/git-dir'
                     WHERE session_id = ?1",
                    [first],
                )
                .unwrap(),
            1
        );
        assert_eq!(
            broker
                .store()
                .mark_cleanup_cohort_rows_dirty(
                    crate::store::cleanup_cohort::CLEANUP_COHORT_NAMESPACE,
                    &[first],
                )
                .unwrap(),
            1
        );
        crate::store::cleanup_cohort::install_cohort_write_log_for_test(
            broker.store().connection(),
        );

        run_compaction_index_pass(&mut broker);

        let after = cohort_index_state(&mut broker);
        assert!(after.complete && after.pending_dirty_rows == 0);
        assert_eq!(
            after.alias_refresh_generation, before.alias_refresh_generation,
            "a dirty row is drained in place, not by a new lap"
        );
        let writes =
            crate::store::cleanup_cohort::cohort_writes_for_test(broker.store().connection());
        assert!(
            writes
                .iter()
                .any(|(table, _, session)| table == "rows" && *session == first),
            "{writes:?}"
        );
        assert!(
            writes.iter().all(|(_, _, session)| *session == first),
            "only the dirty session's rows are written: {writes:?}"
        );
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn the_full_cohort_lap_is_still_rewound_once_its_interval_elapsed() {
        let (_temporary, _storage, mut broker, _first) = compaction_index_fixture();
        run_compaction_index_pass(&mut broker);
        let before = cohort_index_state(&mut broker);
        // The lap was first seen at the epoch: far more than the interval ago.
        broker
            .artifact_sweep_meta_set(
                CLEANUP_COHORT_LAP_VERIFIED_KEY,
                &format!("{}:0", before.alias_refresh_generation),
            )
            .unwrap();
        crate::store::cleanup_cohort::install_cohort_write_log_for_test(
            broker.store().connection(),
        );

        run_compaction_index_pass(&mut broker);

        let after = cohort_index_state(&mut broker);
        assert!(after.complete);
        assert_eq!(
            after.alias_refresh_generation,
            before.alias_refresh_generation + 1,
            "an elapsed interval re-verifies every registered path"
        );
        assert!(after.progress_sequence > before.progress_sequence);
        // The re-verification resolved every row and found nothing changed.
        assert_eq!(
            crate::store::cleanup_cohort::cohort_writes_for_test(broker.store().connection()),
            Vec::new()
        );
        let recorded = broker
            .artifact_sweep_meta_get(CLEANUP_COHORT_LAP_VERIFIED_KEY)
            .unwrap()
            .unwrap();
        assert!(
            recorded.starts_with(&format!("{}:", after.alias_refresh_generation)),
            "{recorded}"
        );
        assert_ne!(recorded, format!("{}:0", after.alias_refresh_generation));
    }

    #[test]
    fn the_post_boot_hold_override_only_shortens_it() {
        assert_eq!(
            artifact_worker_post_boot_hold(None),
            ARTIFACT_WORKER_POST_BOOT_HOLD
        );
        assert_eq!(
            artifact_worker_post_boot_hold(Some("1500")),
            Duration::from_millis(1500)
        );
        assert_eq!(artifact_worker_post_boot_hold(Some("0")), Duration::ZERO);
        assert_eq!(
            artifact_worker_post_boot_hold(Some("86400000")),
            ARTIFACT_WORKER_POST_BOOT_HOLD,
            "the override never lengthens the hold"
        );
        assert_eq!(
            artifact_worker_post_boot_hold(Some("soon")),
            ARTIFACT_WORKER_POST_BOOT_HOLD
        );
        assert_eq!(
            post_boot_hold_remaining(
                Some(Duration::from_secs(60)),
                ARTIFACT_WORKER_POST_BOOT_HOLD
            ),
            Some(ARTIFACT_WORKER_POST_BOOT_HOLD - Duration::from_secs(60))
        );
        assert_eq!(
            post_boot_hold_remaining(
                Some(ARTIFACT_WORKER_POST_BOOT_HOLD + Duration::from_secs(1)),
                ARTIFACT_WORKER_POST_BOOT_HOLD
            ),
            None
        );
        assert_eq!(
            post_boot_hold_remaining(
                Some(Duration::from_secs(1)),
                artifact_worker_post_boot_hold(Some("0"))
            ),
            None,
            "a zero override turns the hold off"
        );
        assert_eq!(
            post_boot_hold_remaining(None, ARTIFACT_WORKER_POST_BOOT_HOLD),
            None,
            "an unknown uptime skips the hold"
        );
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn the_post_boot_hold_defers_compaction_and_keeps_its_request() {
        let (_temporary, _storage, mut broker, root) = closed_artifact_sweep_fixture();
        let (session_id, worktree, _) = closed_artifact_cache(&mut broker, "post boot hold");
        std::fs::write(
            root.join(".aethyme/broker.toml"),
            "[retention]\ncompact_closed_worktrees = true\nclosed_worktree_grace_hours = 0\nauto_cleanup_worktrees_on_finish = false\nartifact_sweep_budget_ms = 0\n",
        )
        .unwrap();
        broker
            .store()
            .request_closed_spawned_checkout_compactions(&[session_id], 0, now_ms())
            .unwrap();
        assert!(broker.compact_checkout_work_due(now_ms()).unwrap());

        POST_BOOT_UPTIME_FOR_TEST.with(|uptime| uptime.set(Some(Duration::from_secs(60))));
        let remaining = artifact_worker_post_boot_hold_now().expect("one minute after boot");
        assert!(remaining > Duration::from_secs(8 * 60), "{remaining:?}");
        broker
            .hold_heavy_artifact_worker_lanes_after_boot(remaining, None, true, false)
            .unwrap();

        assert!(
            !broker.compact_checkout_work_due(now_ms()).unwrap(),
            "compaction is not due until the hold ends"
        );
        assert!(
            broker.compact_checkout_work_pending().unwrap(),
            "the compaction request stays durable"
        );
        assert!(worktree.exists(), "nothing is removed during the hold");
        assert!(
            broker
                .artifact_sweep_meta_get(ARTIFACT_SWEEP_WORKER_STATUS_KEY)
                .unwrap()
                .is_some_and(|status| status.starts_with("post_boot_hold")),
        );

        POST_BOOT_UPTIME_FOR_TEST.with(|uptime| {
            uptime.set(Some(
                ARTIFACT_WORKER_POST_BOOT_HOLD + Duration::from_secs(1),
            ))
        });
        assert_eq!(artifact_worker_post_boot_hold_now(), None);
    }

    /// Set one indexed row's resolution error, as a failed lookup stores it.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    fn set_cohort_resolution_error(broker: &mut Broker, session_id: i64, error: Option<&str>) {
        assert_eq!(
            broker
                .store()
                .connection()
                .execute(
                    "UPDATE cleanup_cohort_scan_rows SET resolution_error = ?2
                     WHERE session_id = ?1",
                    rusqlite::params![session_id, error],
                )
                .unwrap(),
            1
        );
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    fn cohort_resolution_error(broker: &mut Broker, session_id: i64) -> Option<Option<String>> {
        broker
            .store()
            .connection()
            .query_row(
                "SELECT resolution_error FROM cleanup_cohort_scan_rows WHERE session_id = ?1",
                [session_id],
                |row| row.get(0),
            )
            .optional()
            .unwrap()
    }

    /// The index never authorizes a removal on its own. A complete index the
    /// compaction lane reuses still records another closed session at a
    /// directory of its own; on disk that session's registered path is now a
    /// symlink to the candidate's checkout. Removing the candidate would
    /// delete what the other session's path names, so the alias re-audit
    /// under the lifecycle claim must refuse and keep the checkout.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn a_reused_index_with_a_retargeted_alias_refuses_the_removal() {
        let (_temporary, _storage, mut broker, root) = closed_artifact_sweep_fixture();
        let (target, target_path, _) = closed_artifact_cache(&mut broker, "alias target");
        std::fs::write(target_path.join("unique-commit.txt"), "alias target work").unwrap();
        git(&target_path, &["add", "unique-commit.txt"]);
        git(
            &target_path,
            &["commit", "-qm", "preserved alias target work"],
        );
        std::fs::write(target_path.join("recover-me.txt"), "alias target work").unwrap();

        let parent = root.parent().unwrap().to_path_buf();
        let elsewhere = parent.join("alias-elsewhere");
        std::fs::create_dir_all(&elsewhere).unwrap();
        let alias = parent.join("alias-registered-path");
        std::os::unix::fs::symlink(&elsewhere, &alias).unwrap();
        broker
            .store()
            .connection()
            .execute(
                "INSERT INTO sessions (
                     worktree_path, branch, origin, status, cleanup_state, closed_at,
                     created_at, updated_at, last_activity_at
                 ) VALUES (?1, 'agent/alias-registered', 'adopted', 'cleaned', 'closed', 1, 1, 1, 1)",
                [alias.to_string_lossy()],
            )
            .unwrap();
        let indexed = broker
            .refresh_cleanup_cohort_aliases(None)
            .unwrap()
            .unwrap();
        assert!(
            indexed.complete && indexed.unresolved_rows == 0,
            "{indexed:?}"
        );

        std::fs::write(
            root.join(".aethyme/config.toml"),
            "[cleanup]\nauto_remove = true\nstrict = false\n",
        )
        .unwrap();
        std::fs::write(
            root.join(".aethyme/broker.toml"),
            "[retention]\ncompact_closed_worktrees = true\nclosed_worktree_grace_hours = 360\nauto_cleanup_worktrees_on_finish = false\nartifact_sweep_budget_ms = 0\n",
        )
        .unwrap();
        broker
            .store()
            .request_closed_spawned_checkout_compactions(&[target], 360, now_ms())
            .unwrap();
        assert_eq!(
            broker
                .store()
                .due_checkout_cleanup_compactions(now_ms(), 8)
                .unwrap(),
            vec![target]
        );
        // The lane saw this lap just now, so it reuses it as it is.
        broker
            .cleanup_cohort_lap_verified_at(indexed.alias_refresh_generation, now_ms())
            .unwrap();

        // SQLite does not see this: the stored index still says elsewhere.
        std::fs::remove_file(&alias).unwrap();
        std::os::unix::fs::symlink(&target_path, &alias).unwrap();

        broker
            .auto_compact_checkout_recovery_pass(
                Instant::now() + AUTO_COMPACT_CHECKOUT_WORKER_RESERVE,
            )
            .unwrap();

        let status = broker
            .artifact_sweep_meta_get(ARTIFACT_SWEEP_WORKER_STATUS_KEY)
            .unwrap();
        assert!(
            target_path.join("recover-me.txt").exists(),
            "the checkout an alias names is kept: {status:?}"
        );
        let after = cohort_index_state(&mut broker);
        assert_eq!(
            after.alias_refresh_generation, indexed.alias_refresh_generation,
            "the stale index was reused, not refreshed first"
        );
        assert!(
            after.pending_dirty_rows >= 1,
            "the alias re-audit found the retargeted path and marked it dirty: {after:?} {status:?}"
        );
        assert!(
            broker
                .store()
                .next_pending_checkout_compaction_at()
                .unwrap()
                .is_some(),
            "the compaction request is kept for a fresh pass"
        );
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn an_unresolved_row_is_retried_once_per_interval_without_a_full_lap() {
        let (_temporary, _storage, mut broker, first) = compaction_index_fixture();
        run_compaction_index_pass(&mut broker);
        let initial = cohort_index_state(&mut broker);

        // A stored lookup failure is re-resolved by itself on the next pass.
        set_cohort_resolution_error(&mut broker, first, Some("transient lookup failure"));
        run_compaction_index_pass(&mut broker);
        assert_eq!(cohort_resolution_error(&mut broker, first), Some(None));
        let retried = cohort_index_state(&mut broker);
        assert!(retried.complete && retried.unresolved_rows == 0);
        assert_eq!(
            retried.alias_refresh_generation, initial.alias_refresh_generation,
            "only the unresolved row is walked"
        );

        // The same row failing again within the interval is not retried:
        // no dirty marker, no revision bump, no index write, no lap.
        set_cohort_resolution_error(&mut broker, first, Some("still failing"));
        let revisions = broker.store().cleanup_authority_revisions().unwrap();
        crate::store::cleanup_cohort::install_cohort_write_log_for_test(
            broker.store().connection(),
        );
        broker
            .auto_compact_checkout_recovery_pass(
                Instant::now() + AUTO_COMPACT_CHECKOUT_WORKER_RESERVE,
            )
            .unwrap();
        assert_eq!(
            broker
                .artifact_sweep_meta_get(ARTIFACT_SWEEP_WORKER_STATUS_KEY)
                .unwrap()
                .as_deref(),
            Some("compact_checkout_alias_index_incomplete")
        );
        assert_eq!(
            cohort_resolution_error(&mut broker, first),
            Some(Some("still failing".to_owned()))
        );
        assert_eq!(
            broker.store().cleanup_authority_revisions().unwrap(),
            revisions,
            "a skipped retry leaves concurrent alias checks valid"
        );
        assert_eq!(
            crate::store::cleanup_cohort::cohort_writes_for_test(broker.store().connection()),
            Vec::new()
        );
        assert_eq!(
            cohort_index_state(&mut broker).alias_refresh_generation,
            initial.alias_refresh_generation
        );

        // Once the interval has passed it is retried again.
        broker
            .artifact_sweep_meta_set(
                CLEANUP_COHORT_UNRESOLVED_RETRIED_KEY,
                &format!("{{\"{first}\":0}}"),
            )
            .unwrap();
        run_compaction_index_pass(&mut broker);
        assert_eq!(cohort_resolution_error(&mut broker, first), Some(None));
        assert_eq!(
            cohort_index_state(&mut broker).alias_refresh_generation,
            initial.alias_refresh_generation
        );
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn an_unresolved_row_whose_session_is_gone_is_removed_without_a_full_lap() {
        let (_temporary, _storage, mut broker, _first) = compaction_index_fixture();
        run_compaction_index_pass(&mut broker);
        let initial = cohort_index_state(&mut broker);
        let orphan = 999_999i64;
        broker
            .store()
            .connection()
            .execute(
                "INSERT INTO cleanup_cohort_scan_rows (
                     namespace, session_id, raw_path, canonical_path, git_dir,
                     resolution_error, cleanup_state
                 ) VALUES (?1, ?2, '/tmp/aethyme-orphaned-row', '/tmp/aethyme-orphaned-row',
                           NULL, 'session row was deleted', 'closed')",
                rusqlite::params![
                    crate::store::cleanup_cohort::CLEANUP_COHORT_NAMESPACE,
                    orphan
                ],
            )
            .unwrap();
        assert_eq!(cohort_index_state(&mut broker).unresolved_rows, 1);

        run_compaction_index_pass(&mut broker);

        assert_eq!(
            cohort_resolution_error(&mut broker, orphan),
            None,
            "the orphaned row is removed, as the delete trigger would have done"
        );
        let after = cohort_index_state(&mut broker);
        assert!(after.complete && after.unresolved_rows == 0 && after.pending_dirty_rows == 0);
        assert_eq!(
            after.alias_refresh_generation, initial.alias_refresh_generation,
            "no full lap is rewound for it"
        );
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn a_critical_memory_stop_leaves_the_cohort_cursor_consistent() {
        use crate::gc::unattended_pacing::{
            self, FakeClock, PressureSample, Scripted, UnattendedPacer, UnlinkRate,
        };
        let (_temporary, _storage, mut broker, _first) = compaction_index_fixture();
        let before = cohort_index_state(&mut broker);
        let scope = unattended_pacing::install(UnattendedPacer::new(
            UnlinkRate::Unlimited,
            Box::new(FakeClock::new()),
            Box::new(Scripted {
                samples: vec![PressureSample {
                    memory_elevated: Some(true),
                    ..PressureSample::default()
                }],
                reads: Default::default(),
            }),
        ));

        let stopped = broker
            .refresh_cleanup_cohort_aliases_paced(
                Some(Instant::now() + Duration::from_secs(5)),
                true,
            )
            .unwrap();
        drop(scope);

        assert!(stopped.pressure_stopped);
        let state = stopped.state.unwrap();
        assert!(!state.complete);
        assert_eq!(
            state.alias_refresh_generation,
            before.alias_refresh_generation + 1
        );
        assert_eq!(state.after_session_id, 0, "no page was taken");
        assert!(state.after_session_id <= state.high_water_session_id);
        assert_eq!(state, cohort_index_state(&mut broker), "what is stored");
        assert!(
            broker.store().connection().is_autocommit(),
            "no transaction is left open"
        );

        // The stopped lap resumes; it is not rewound again.
        let resumed = broker
            .refresh_cleanup_cohort_aliases(None)
            .unwrap()
            .unwrap();
        assert!(resumed.complete);
        assert_eq!(
            resumed.alias_refresh_generation,
            state.alias_refresh_generation
        );
    }

    /// Make the stored row of `session_id` differ from what its path
    /// resolves to and mark it dirty, so a drain must rewrite it.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    fn stale_dirty_cohort_row(broker: &mut Broker, session_id: i64) {
        broker
            .store()
            .connection()
            .execute(
                "UPDATE cleanup_cohort_scan_rows SET git_dir = '/stale/git-dir'
                 WHERE session_id = ?1",
                [session_id],
            )
            .unwrap();
        assert_eq!(
            broker
                .store()
                .mark_cleanup_cohort_rows_dirty(
                    crate::store::cleanup_cohort::CLEANUP_COHORT_NAMESPACE,
                    &[session_id],
                )
                .unwrap(),
            1
        );
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    fn indexed_session_ids(broker: &mut Broker) -> Vec<i64> {
        broker
            .store()
            .connection()
            .prepare("SELECT session_id FROM cleanup_cohort_scan_rows ORDER BY session_id")
            .unwrap()
            .query_map([], |row| row.get(0))
            .unwrap()
            .collect::<Result<Vec<i64>, _>>()
            .unwrap()
    }

    /// The catch-up chose to drain a dirty row from state it read; a
    /// foreground walker drains it and completes the lap before the
    /// catch-up walks. The catch-up must keep that lap, not rewind a new
    /// one (which would make the foreground removal's alias re-audit refuse
    /// and leave the index incomplete for a whole lap).
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn a_lap_completed_after_the_catch_up_read_its_state_is_not_rewound() {
        let (_temporary, _storage, mut broker, first) = compaction_index_fixture();
        run_compaction_index_pass(&mut broker);
        let before = cohort_index_state(&mut broker);
        stale_dirty_cohort_row(&mut broker, first);
        AFTER_COHORT_INDEX_READ_FOR_TEST.with(|hook| {
            *hook.borrow_mut() = Some(Box::new(|broker: &mut Broker| {
                let foreground = broker
                    .refresh_cleanup_cohort_aliases(None)
                    .unwrap()
                    .unwrap();
                assert!(foreground.complete && foreground.pending_dirty_rows == 0);
            }));
        });

        broker
            .compact_checkout_index_catch_up(COMPACT_INDEX_CATCH_UP_BUDGET)
            .unwrap();

        assert!(AFTER_COHORT_INDEX_READ_FOR_TEST.with(|hook| hook.borrow().is_none()));
        let after = cohort_index_state(&mut broker);
        assert!(after.complete, "{after:?}");
        assert_eq!(
            after.alias_refresh_generation, before.alias_refresh_generation,
            "the completed lap is kept"
        );
    }

    /// The catch-up has its own budget: a compaction pass budget below the
    /// old 75 s carve-out still drains the index and runs the pass.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn a_short_pass_budget_still_lets_the_index_catch_up() {
        let (_temporary, _storage, mut broker, first) = compaction_index_fixture();
        run_compaction_index_pass(&mut broker);
        stale_dirty_cohort_row(&mut broker, first);

        broker
            .auto_compact_checkout_recovery_pass(Instant::now() + Duration::from_secs(65))
            .unwrap();

        assert_eq!(
            broker
                .artifact_sweep_meta_get(ARTIFACT_SWEEP_WORKER_STATUS_KEY)
                .unwrap()
                .as_deref(),
            Some("compact_checkout_seeded=0 no_due_candidates")
        );
        let after = cohort_index_state(&mut broker);
        assert!(after.complete && after.pending_dirty_rows == 0, "{after:?}");
    }

    /// With no walk time the unresolved retry is not taken: no dirty mark,
    /// no revision bump, and the row's retry slot is still free next time.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn no_retry_slot_is_used_when_the_catch_up_has_no_time() {
        let (_temporary, _storage, mut broker, first) = compaction_index_fixture();
        run_compaction_index_pass(&mut broker);
        set_cohort_resolution_error(&mut broker, first, Some("lookup failed"));
        let revisions = broker.store().cleanup_authority_revisions().unwrap();
        let recorder = crate::phase_telemetry::Recorder::default();
        let installed = crate::phase_telemetry::install(recorder.clone());

        broker
            .compact_checkout_index_catch_up(Duration::ZERO)
            .unwrap();

        drop(installed);
        assert_eq!(
            recorder
                .totals()
                .1
                .get("auto_compact_cohort_index_catch_up_skipped_no_time"),
            Some(&1)
        );
        assert_eq!(
            broker.store().cleanup_authority_revisions().unwrap(),
            revisions
        );
        assert_eq!(
            broker
                .artifact_sweep_meta_get(CLEANUP_COHORT_UNRESOLVED_RETRIED_KEY)
                .unwrap(),
            None,
            "no retry slot was taken"
        );

        broker
            .compact_checkout_index_catch_up(COMPACT_INDEX_CATCH_UP_BUDGET)
            .unwrap();
        assert_eq!(cohort_resolution_error(&mut broker, first), Some(None));
    }

    /// A retry time or lap marker in the future (the clock stepped back)
    /// counts as expired rather than holding work off until the clock
    /// catches up.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn times_in_the_future_count_as_expired() {
        let (_temporary, _storage, mut broker, first) = compaction_index_fixture();
        run_compaction_index_pass(&mut broker);
        let future = now_ms() + 60 * 60 * 1_000;

        set_cohort_resolution_error(&mut broker, first, Some("lookup failed"));
        broker
            .artifact_sweep_meta_set(
                CLEANUP_COHORT_UNRESOLVED_RETRIED_KEY,
                &format!("{{\"{first}\":{future}}}"),
            )
            .unwrap();
        run_compaction_index_pass(&mut broker);
        assert_eq!(
            cohort_resolution_error(&mut broker, first),
            Some(None),
            "a future retry time does not hold the retry off"
        );

        let before = cohort_index_state(&mut broker);
        broker
            .artifact_sweep_meta_set(
                CLEANUP_COHORT_LAP_VERIFIED_KEY,
                &format!("{}:{future}", before.alias_refresh_generation),
            )
            .unwrap();
        run_compaction_index_pass(&mut broker);
        assert_eq!(
            cohort_index_state(&mut broker).alias_refresh_generation,
            before.alias_refresh_generation + 1,
            "a future lap marker does not hold re-verification off"
        );
        assert!(interval_elapsed(future, now_ms(), 1_000));
        assert!(!interval_elapsed(now_ms(), now_ms(), 60_000));
    }

    /// Unresolved rows are read from a rotating cursor, so rows before it
    /// are reached by wrapping around rather than never.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn unresolved_rows_before_the_cursor_are_reached_by_wrapping() {
        let (_temporary, _storage, mut broker, _first) = compaction_index_fixture();
        run_compaction_index_pass(&mut broker);
        let ids = indexed_session_ids(&mut broker);
        assert!(ids.len() >= 2, "{ids:?}");
        for id in &ids {
            set_cohort_resolution_error(&mut broker, *id, Some("lookup failed"));
        }
        broker
            .artifact_sweep_meta_set(
                CLEANUP_COHORT_UNRESOLVED_CURSOR_KEY,
                &ids.last().unwrap().to_string(),
            )
            .unwrap();

        run_compaction_index_pass(&mut broker);

        for id in &ids {
            assert_eq!(
                cohort_resolution_error(&mut broker, *id),
                Some(None),
                "{id}"
            );
        }
    }

    /// The hold seen through the worker lanes: with compaction and steady
    /// removal due one minute after boot, the run defers both (a retry at
    /// the end of the hold), never enters the compaction pass, and removes
    /// nothing.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn the_worker_lanes_hold_compaction_and_removal_after_boot() {
        let (_temporary, _storage, mut broker, root) = closed_artifact_sweep_fixture();
        let (session_id, worktree, _) = closed_artifact_cache(&mut broker, "held by the lanes");
        std::fs::write(
            root.join(".aethyme/config.toml"),
            "[cleanup]\nauto_remove = true\nstrict = false\n",
        )
        .unwrap();
        std::fs::write(
            root.join(".aethyme/broker.toml"),
            "[retention]\ncompact_closed_worktrees = true\nclosed_worktree_grace_hours = 0\nauto_cleanup_worktrees_on_finish = false\nartifact_sweep_budget_ms = 0\n",
        )
        .unwrap();
        broker
            .store()
            .request_closed_spawned_checkout_compactions(&[session_id], 0, now_ms())
            .unwrap();
        assert!(broker.compact_checkout_work_due(now_ms()).unwrap());

        WORKER_LANE_GATES_OPEN_FOR_TEST.with(|open| open.set(true));
        POST_BOOT_UPTIME_FOR_TEST.with(|uptime| uptime.set(Some(Duration::from_secs(60))));
        let recorder = crate::phase_telemetry::Recorder::default();
        let installed = crate::phase_telemetry::install(recorder.clone());
        let started = now_ms();
        let result = broker.run_artifact_sweep_recovery_worker_lanes();
        drop(installed);
        WORKER_LANE_GATES_OPEN_FOR_TEST.with(|open| open.set(false));
        result.unwrap();

        let counts = recorder.totals().1;
        assert_eq!(
            counts.get("artifact_worker_post_boot_hold"),
            Some(&1),
            "{counts:?}"
        );
        assert_eq!(
            counts.get("artifact_worker_compact_checkout_pass"),
            None,
            "the compaction lane never ran: {counts:?}"
        );
        assert_eq!(counts.get("auto_compact_cohort_index"), None, "{counts:?}");
        assert!(worktree.exists(), "nothing is removed during the hold");
        assert!(broker.compact_checkout_work_pending().unwrap());
        assert!(!broker.compact_checkout_work_due(now_ms()).unwrap());
        let retry_at = broker
            .store()
            .next_pending_checkout_compaction_at()
            .unwrap()
            .unwrap();
        let wait = retry_at - started;
        assert!(
            (8 * 60_000..=9 * 60_000 + 5_000).contains(&wait),
            "due again when the nine minutes left of the hold end: {wait}"
        );
    }

    #[test]
    fn foreground_sweep_reaches_worker_admission_for_compact_only_backlog() {
        let temporary = tempfile::tempdir().unwrap();
        let root = temporary.path();
        git(root, &["init", "-q", "-b", "main"]);
        std::fs::write(root.join("README.md"), "fixture\n").unwrap();
        git(root, &["add", "README.md"]);
        git(root, &["commit", "-qm", "fixture"]);
        let config = root.join(crate::retention::BROKER_CONFIG_RELPATH);
        std::fs::create_dir_all(config.parent().unwrap()).unwrap();
        std::fs::write(&config, "[retention]\ncompact_closed_worktrees = true\n").unwrap();
        let storage = crate::test_storage::TestStorage::new();
        let mut broker = storage.open(root).unwrap();
        assert!(broker.reconcile_compact_checkout_backfill().unwrap());
        assert!(broker.compact_checkout_work_pending().unwrap());
        assert!(!broker.auto_checkout_cleanup_recovery_requested().unwrap());

        assert!(broker.compact_checkout_work_due(now_ms()).unwrap());
        assert!(!broker.artifact_sweep_backlog_pending().unwrap());
        ARTIFACT_WORKER_ADMISSION_ATTEMPTS.with(|attempts| attempts.borrow_mut().clear());
        let report = broker.gc_sweep_artifacts().unwrap();

        assert!(report.complete, "{report:?}");
        assert!(!broker.artifact_sweep_backlog_pending().unwrap());
        assert!(!broker.auto_checkout_cleanup_recovery_requested().unwrap());
        assert!(broker.compact_checkout_work_pending().unwrap());
        assert_eq!(
            ARTIFACT_WORKER_ADMISSION_ATTEMPTS.with(|attempts| attempts.borrow().clone()),
            vec![false],
            "a compact-only backlog must reach the real worker admission boundary"
        );
    }

    #[test]
    fn explicit_sweep_reports_incomplete_until_gc_lock_is_released() {
        let temporary = tempfile::tempdir().unwrap();
        let root = temporary.path();
        git(root, &["init", "-q", "-b", "main"]);
        std::fs::write(root.join("README.md"), "fixture\n").unwrap();
        git(root, &["add", "README.md"]);
        git(root, &["commit", "-qm", "fixture"]);
        let storage = crate::test_storage::TestStorage::new();
        let mut broker = storage.open(root).unwrap();
        broker
            .artifact_sweep_meta_set(ARTIFACT_SWEEP_RECOVERY_REQUESTED_KEY, "7")
            .unwrap();
        broker
            .artifact_sweep_meta_set(ARTIFACT_SWEEP_RECOVERY_COMPLETED_KEY, "3")
            .unwrap();

        let held = GcLock::acquire(root).unwrap();
        let report = broker.gc_sweep_artifacts().unwrap();
        assert!(
            !report.complete,
            "lock contention skipped inspection: {report:?}"
        );
        assert_eq!(report.directories_reclaimed, 0);
        assert!(report.auto_cleanup.is_none());
        assert_eq!(
            broker
                .artifact_sweep_meta_get(ARTIFACT_SWEEP_RECOVERY_COMPLETED_KEY)
                .unwrap()
                .as_deref(),
            Some("3"),
            "a skipped pass must not acknowledge pending recovery"
        );
        drop(held);

        let retry = broker.gc_sweep_artifacts().unwrap();
        assert!(
            retry.complete,
            "the unlocked namespace can be inspected: {retry:?}"
        );
    }

    #[test]
    fn compact_stock_backfill_is_queued_on_opt_in_and_resumes_its_generation() {
        let temporary = tempfile::tempdir().unwrap();
        let root = temporary.path();
        git(root, &["init", "-q", "-b", "main"]);
        std::fs::write(root.join("README.md"), "fixture\n").unwrap();
        git(root, &["add", "README.md"]);
        git(root, &["commit", "-qm", "fixture"]);
        let config = root.join(crate::retention::BROKER_CONFIG_RELPATH);
        std::fs::create_dir_all(config.parent().unwrap()).unwrap();
        std::fs::write(&config, "[retention]\ncompact_closed_worktrees = false\n").unwrap();

        let storage = crate::test_storage::TestStorage::new();
        let mut broker = storage.open(root).unwrap();
        assert!(!broker.reconcile_compact_checkout_backfill().unwrap());
        assert_eq!(
            broker
                .artifact_sweep_meta_get(AUTO_COMPACT_BACKFILL_REQUESTED_KEY)
                .unwrap(),
            None,
            "disabled policy does not queue a historical checkout scan"
        );

        std::fs::write(&config, "[retention]\ncompact_closed_worktrees = true\n").unwrap();
        assert!(broker.reconcile_compact_checkout_backfill().unwrap());
        let first_generation = broker
            .artifact_sweep_meta_get(AUTO_COMPACT_BACKFILL_REQUESTED_KEY)
            .unwrap()
            .unwrap();
        assert_eq!(
            broker
                .artifact_sweep_meta_get(AUTO_COMPACT_BACKFILL_CURSOR_KEY)
                .unwrap()
                .as_deref(),
            Some("0")
        );
        broker
            .artifact_sweep_meta_set(AUTO_COMPACT_BACKFILL_CURSOR_KEY, "24")
            .unwrap();
        broker
            .artifact_sweep_meta_set(AUTO_COMPACT_BACKFILL_HIGH_WATER_KEY, "900")
            .unwrap();
        assert!(broker.reconcile_compact_checkout_backfill().unwrap());
        assert_eq!(
            broker
                .artifact_sweep_meta_get(AUTO_COMPACT_BACKFILL_REQUESTED_KEY)
                .unwrap()
                .as_deref(),
            Some(first_generation.as_str()),
            "an incomplete opt-in backfill resumes its existing generation"
        );
        assert_eq!(
            broker
                .artifact_sweep_meta_get(AUTO_COMPACT_BACKFILL_CURSOR_KEY)
                .unwrap()
                .as_deref(),
            Some("24")
        );

        std::fs::write(&config, "[retention]\ncompact_closed_worktrees = false\n").unwrap();
        assert!(!broker.reconcile_compact_checkout_backfill().unwrap());
        assert_eq!(
            broker
                .artifact_sweep_meta_get(AUTO_COMPACT_BACKFILL_REQUESTED_KEY)
                .unwrap()
                .as_deref(),
            Some(first_generation.as_str()),
            "opt-out pauses rather than erases pending work"
        );
        std::fs::write(&config, "[retention]\ncompact_closed_worktrees = true\n").unwrap();
        assert!(broker.reconcile_compact_checkout_backfill().unwrap());
        assert_eq!(
            broker
                .artifact_sweep_meta_get(AUTO_COMPACT_BACKFILL_CURSOR_KEY)
                .unwrap()
                .as_deref(),
            Some("24"),
            "re-enabling a pending generation resumes from its durable cursor"
        );

        broker
            .artifact_sweep_meta_set(AUTO_COMPACT_BACKFILL_COMPLETED_KEY, &first_generation)
            .unwrap();
        std::fs::write(&config, "[retention]\ncompact_closed_worktrees = false\n").unwrap();
        assert!(!broker.reconcile_compact_checkout_backfill().unwrap());
        std::fs::write(&config, "[retention]\ncompact_closed_worktrees = true\n").unwrap();
        assert!(broker.reconcile_compact_checkout_backfill().unwrap());
        let next_generation = broker
            .artifact_sweep_meta_get(AUTO_COMPACT_BACKFILL_REQUESTED_KEY)
            .unwrap()
            .unwrap();
        assert!(next_generation.parse::<i64>().unwrap() > first_generation.parse::<i64>().unwrap());
        assert_eq!(
            broker
                .artifact_sweep_meta_get(AUTO_COMPACT_BACKFILL_CURSOR_KEY)
                .unwrap()
                .as_deref(),
            Some("0"),
            "a completed backfill is restarted after a later opt-in edge"
        );
        assert_eq!(
            broker
                .artifact_sweep_meta_get(AUTO_COMPACT_BACKFILL_HIGH_WATER_KEY)
                .unwrap()
                .as_deref(),
            Some("")
        );
    }

    #[test]
    fn artifact_sweep_state_is_shared_by_linked_worktrees_but_isolated_by_storage_context() {
        let temporary = tempfile::tempdir().unwrap();
        let root = temporary.path().join("repository");
        std::fs::create_dir_all(&root).unwrap();
        git(&root, &["init", "-q", "-b", "main"]);
        std::fs::write(root.join("README.md"), "fixture\n").unwrap();
        git(&root, &["add", "README.md"]);
        git(&root, &["commit", "-qm", "fixture"]);
        std::fs::create_dir_all(root.join(".aethyme")).unwrap();
        std::fs::write(
            root.join(".aethyme/broker.toml"),
            "[retention]\nartifact_sweep_budget_ms = 0\n",
        )
        .unwrap();
        let linked = temporary.path().join("linked-worktree");
        git(
            &root,
            &[
                "worktree",
                "add",
                "--detach",
                linked.to_str().unwrap(),
                "HEAD",
            ],
        );

        let storage_a = crate::test_storage::TestStorage::new();
        let mut root_broker = storage_a.open(&root).unwrap();
        let root_namespace = root_broker.ensure_artifact_sweep_namespace().unwrap();
        let interrupted_a = root.join("target").to_string_lossy().into_owned();
        root_broker
            .artifact_sweep_meta_set(ARTIFACT_SWEEP_CURSOR_KEY, "41")
            .unwrap();
        root_broker
            .artifact_sweep_meta_set(ARTIFACT_SWEEP_RECOVERY_REQUESTED_KEY, "9")
            .unwrap();
        root_broker
            .artifact_sweep_meta_set(ARTIFACT_SWEEP_RECOVERY_COMPLETED_KEY, "4")
            .unwrap();
        root_broker
            .artifact_sweep_meta_set(ARTIFACT_SWEEP_INTERRUPTED_KEY, &interrupted_a)
            .unwrap();
        let captured_cache_root = root_broker
            .storage_context()
            .preparation_cache_root()
            .unwrap()
            .unwrap();
        assert!(
            root_broker
                .artifact_sweep_budget_roots(ArtifactSweepScope::AutomaticContinuation)
                .contains(&captured_cache_root)
        );
        drop(root_broker);

        let mut linked_broker = storage_a.open(&linked).unwrap();
        let expected_main_root = root.canonicalize().unwrap();
        assert_eq!(linked_broker.main_root(), expected_main_root.as_path());
        assert_eq!(
            linked_broker.ensure_artifact_sweep_namespace().unwrap(),
            root_namespace,
            "a linked checkout in the same repository and storage context reuses its namespace"
        );
        assert_eq!(
            linked_broker
                .artifact_sweep_meta_get(ARTIFACT_SWEEP_CURSOR_KEY)
                .unwrap()
                .as_deref(),
            Some("41")
        );
        assert_eq!(
            linked_broker
                .artifact_sweep_meta_get(ARTIFACT_SWEEP_RECOVERY_REQUESTED_KEY)
                .unwrap()
                .as_deref(),
            Some("9")
        );
        assert_eq!(
            linked_broker
                .artifact_sweep_meta_get(ARTIFACT_SWEEP_RECOVERY_COMPLETED_KEY)
                .unwrap()
                .as_deref(),
            Some("4")
        );
        assert_eq!(
            linked_broker
                .artifact_sweep_meta_get(ARTIFACT_SWEEP_INTERRUPTED_KEY)
                .unwrap()
                .as_deref(),
            Some(interrupted_a.as_str())
        );
        let registered: Vec<String> = serde_json::from_str(
            &linked_broker
                .store()
                .meta_get("gc.artifact_sweep.v2.context_registry")
                .unwrap()
                .unwrap(),
        )
        .unwrap();
        assert_eq!(
            registered,
            vec![root_namespace.clone()],
            "linked-worktree opens do not consume additional namespace slots"
        );
        drop(linked_broker);

        let storage_b = crate::test_storage::TestStorage::new();
        let mut broker_b = storage_b.open(&root).unwrap();
        let namespace_b = broker_b.ensure_artifact_sweep_namespace().unwrap();
        assert_ne!(root_namespace, namespace_b);
        broker_b
            .artifact_sweep_meta_set(ARTIFACT_SWEEP_CURSOR_KEY, "7")
            .unwrap();
        broker_b
            .artifact_sweep_meta_set(ARTIFACT_SWEEP_RECOVERY_REQUESTED_KEY, "12")
            .unwrap();
        broker_b
            .artifact_sweep_meta_set(ARTIFACT_SWEEP_RECOVERY_COMPLETED_KEY, "12")
            .unwrap();
        broker_b
            .artifact_sweep_meta_set(ARTIFACT_SWEEP_INTERRUPTED_KEY, "")
            .unwrap();
        assert_eq!(
            broker_b
                .artifact_sweep_meta_get(ARTIFACT_SWEEP_CURSOR_KEY)
                .unwrap()
                .as_deref(),
            Some("7")
        );
        assert_eq!(
            broker_b
                .artifact_sweep_meta_get(ARTIFACT_SWEEP_RECOVERY_REQUESTED_KEY)
                .unwrap()
                .as_deref(),
            Some("12")
        );
        assert_eq!(
            broker_b
                .artifact_sweep_meta_get(ARTIFACT_SWEEP_RECOVERY_COMPLETED_KEY)
                .unwrap()
                .as_deref(),
            Some("12")
        );
        assert_eq!(
            broker_b
                .artifact_sweep_meta_get(ARTIFACT_SWEEP_INTERRUPTED_KEY)
                .unwrap()
                .as_deref(),
            Some("")
        );
        drop(broker_b);

        let mut reopened_a = storage_a.open(&root).unwrap();
        assert_eq!(
            reopened_a.ensure_artifact_sweep_namespace().unwrap(),
            root_namespace
        );
        assert_eq!(
            reopened_a
                .artifact_sweep_meta_get(ARTIFACT_SWEEP_CURSOR_KEY)
                .unwrap()
                .as_deref(),
            Some("41"),
            "a second effective storage context cannot overwrite the first context's state"
        );
        assert_eq!(
            reopened_a
                .artifact_sweep_meta_get(ARTIFACT_SWEEP_RECOVERY_REQUESTED_KEY)
                .unwrap()
                .as_deref(),
            Some("9"),
            "another context cannot overwrite an outstanding recovery generation"
        );
        assert_eq!(
            reopened_a
                .artifact_sweep_meta_get(ARTIFACT_SWEEP_RECOVERY_COMPLETED_KEY)
                .unwrap()
                .as_deref(),
            Some("4")
        );
        assert_eq!(
            reopened_a
                .artifact_sweep_meta_get(ARTIFACT_SWEEP_INTERRUPTED_KEY)
                .unwrap()
                .as_deref(),
            Some(interrupted_a.as_str()),
            "another context cannot clear interrupted-path debt"
        );
    }

    #[test]
    fn legacy_artifact_sweep_state_is_reported_without_rewriting_raw_values() {
        let temporary = tempfile::tempdir().unwrap();
        let root = temporary.path();
        git(root, &["init", "-q", "-b", "main"]);
        std::fs::write(root.join("README.md"), "fixture\n").unwrap();
        git(root, &["add", "README.md"]);
        git(root, &["commit", "-qm", "fixture"]);
        std::fs::create_dir_all(root.join(".aethyme")).unwrap();
        std::fs::write(
            root.join(".aethyme/broker.toml"),
            "[retention]\nartifact_sweep_budget_ms = 0\n",
        )
        .unwrap();
        let storage = crate::test_storage::TestStorage::new();
        let mut broker = storage.open(root).unwrap();
        let clear_values = [
            (ARTIFACT_SWEEP_STAMP_KEY, "123"),
            (ARTIFACT_SWEEP_CURSOR_KEY, "0"),
            (ARTIFACT_SWEEP_PROGRESS_KEY, "0"),
            (ARTIFACT_SWEEP_INTERRUPTED_KEY, ""),
            (ARTIFACT_SWEEP_BLOCKED_PATHS_KEY, "[]"),
            (ARTIFACT_SWEEP_RECOVERY_REQUESTED_KEY, "5"),
            (ARTIFACT_SWEEP_RECOVERY_COMPLETED_KEY, "5"),
            (ARTIFACT_SWEEP_RETRY_AFTER_KEY, "0"),
            (
                ARTIFACT_SWEEP_WORKER_STATUS_KEY,
                "complete passes=1 entries=0",
            ),
        ];
        for (key, value) in clear_values {
            broker.store().meta_set(key, value).unwrap();
        }

        assert_eq!(
            broker.legacy_artifact_sweep_state(),
            ArtifactSweepLegacyUnscopedState::Clear,
            "a positive old stamp or completed worker status alone is not pending work"
        );
        for (key, value) in clear_values {
            assert_eq!(
                broker.store().meta_get(key).unwrap().as_deref(),
                Some(value)
            );
        }

        let oversized_status = "x".repeat(ARTIFACT_SWEEP_LEGACY_SCALAR_MAX_BYTES + 1);
        broker
            .store()
            .meta_set(ARTIFACT_SWEEP_WORKER_STATUS_KEY, &oversized_status)
            .unwrap();
        assert_eq!(
            broker.legacy_artifact_sweep_state(),
            ArtifactSweepLegacyUnscopedState::UnknownPending,
            "oversized legacy text is not loaded for status inspection"
        );
        assert_eq!(
            broker
                .store()
                .meta_get(ARTIFACT_SWEEP_WORKER_STATUS_KEY)
                .unwrap()
                .as_deref(),
            Some(oversized_status.as_str()),
            "oversized legacy text remains unchanged"
        );
        broker
            .store()
            .meta_set(
                ARTIFACT_SWEEP_WORKER_STATUS_KEY,
                "complete passes=1 entries=0",
            )
            .unwrap();

        broker
            .store()
            .meta_set(ARTIFACT_SWEEP_RECOVERY_REQUESTED_KEY, "7")
            .unwrap();
        assert_eq!(
            broker.legacy_artifact_sweep_state(),
            ArtifactSweepLegacyUnscopedState::UnknownPending,
            "an outstanding legacy request remains visible as unresolved"
        );
        assert_eq!(
            broker
                .store()
                .meta_get(ARTIFACT_SWEEP_RECOVERY_REQUESTED_KEY)
                .unwrap()
                .as_deref(),
            Some("7")
        );
        broker
            .store()
            .meta_set(ARTIFACT_SWEEP_RECOVERY_REQUESTED_KEY, "5")
            .unwrap();
        assert_eq!(
            broker.legacy_artifact_sweep_state(),
            ArtifactSweepLegacyUnscopedState::Clear,
            "the BLOB control begins with otherwise clear legacy state"
        );

        let blob = vec![0xff; 16];
        broker
            .store()
            .connection_mut()
            .execute(
                "UPDATE meta SET value = ?2 WHERE key = ?1",
                rusqlite::params![
                    ARTIFACT_SWEEP_CURSOR_KEY,
                    rusqlite::types::Value::Blob(blob.clone()),
                ],
            )
            .unwrap();
        assert_eq!(
            broker.legacy_artifact_sweep_state(),
            ArtifactSweepLegacyUnscopedState::UnknownPending,
            "unreadable legacy data is retained and reported as unresolved"
        );
        let raw_value: rusqlite::types::Value = broker
            .store()
            .connection()
            .query_row(
                "SELECT value FROM meta WHERE key = ?1",
                [ARTIFACT_SWEEP_CURSOR_KEY],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(raw_value, rusqlite::types::Value::Blob(blob));
    }

    const DETACHED_FIXTURE_MODE_ENV: &str = "AETHYME_TEST_DETACHED_GC_MODE";
    const DETACHED_FIXTURE_ROOT_ENV: &str = "AETHYME_TEST_DETACHED_GC_ROOT";

    fn detached_fixture_command(root: &Path, mode: &str) -> Command {
        let executable = std::env::current_exe().unwrap();
        assert_ne!(
            executable.file_name().and_then(|name| name.to_str()),
            Some("aethyme"),
            "the subprocess fixture must use the test harness, never the installed broker"
        );
        let mut command = Command::new(executable);
        let host_state =
            std::fs::read_to_string(detached_fixture_marker(root, "host-state")).unwrap();
        let host_cache =
            std::fs::read_to_string(detached_fixture_marker(root, "host-cache")).unwrap();
        let preparation_cache =
            std::fs::read_to_string(detached_fixture_marker(root, "preparation-cache")).unwrap();
        let root = root
            .canonicalize()
            .expect("canonicalize detached fixture root");
        command
            .args([
                "--exact",
                "gc::tests::detached_artifact_worker_child_fixture",
                "--nocapture",
            ])
            .env(DETACHED_FIXTURE_MODE_ENV, mode)
            .env(DETACHED_FIXTURE_ROOT_ENV, root)
            .env(ARTIFACT_SWEEP_WORKER_ENV, "1")
            .env_remove(crate::BROKER_DB_ENV)
            .env_remove("AETHYME_TEST_DB_SUFFIX")
            .env_remove("AETHYME_GATE_BROKER_DATABASES")
            .env_remove("AETHYME_PREPARATION_CACHE_ROOT")
            .env_remove("AETHYME_WORKTREE_ROOT")
            .env_remove("AETHYME_BROKER_STORAGE_CONTEXT_V1")
            .env_remove("AETHYME_BROKER_OPEN_HOST_OPERATION_DB")
            .env_remove("AETHYME_BROKER_OPEN_HOST_STATE_EXPLICIT")
            .env_remove("AETHYME_BROKER_OPEN_WORKTREE_ROOT")
            .env_remove("AETHYME_BROKER_OPEN_COLLABORATION_ROOT")
            .env_remove(crate::disk_headroom::TEST_AVAILABLE_BYTES_ENV)
            .env_remove(crate::disk_headroom::TEST_AVAILABLE_INODES_ENV)
            .env("AETHYME_HOST_STATE_DIR", host_state.trim())
            .env("AETHYME_HOST_CACHE_DIR", host_cache.trim())
            .env("AETHYME_PREPARATION_CACHE_ROOT", preparation_cache.trim())
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        command
    }

    fn open_detached_fixture_broker(root: &Path) -> Broker {
        let marker_path = |name| {
            PathBuf::from(
                std::fs::read_to_string(detached_fixture_marker(root, name))
                    .unwrap()
                    .trim(),
            )
        };
        let state = marker_path("host-state");
        let options = crate::BrokerOpenOptions::default()
            .with_host_state_dir(&state)
            .with_host_cache_dir(marker_path("host-cache"))
            .with_preparation_cache_root(marker_path("preparation-cache"))
            .with_host_operation_database(state.join("host-operations.db"))
            .with_worktree_root(marker_path("worktree-root"))
            .with_collaboration_state(state.join("collaboration"));
        Broker::open_with_options(root, options).unwrap()
    }

    fn lap_loop_fixture() -> (tempfile::TempDir, crate::test_storage::TestStorage) {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        git(root, &["init", "-q", "-b", "main"]);
        std::fs::write(root.join("README.md"), "fixture\n").unwrap();
        git(root, &["add", "README.md"]);
        git(root, &["commit", "-qm", "fixture"]);
        std::fs::create_dir_all(root.join(".aethyme")).unwrap();
        (tmp, crate::test_storage::TestStorage::new())
    }

    fn count_artifact_loop_passes(exhausted: bool) -> (usize, bool) {
        let (tmp, storage) = lap_loop_fixture();
        let mut broker = storage.open(tmp.path()).unwrap();
        broker
            .artifact_sweep_meta_set(ARTIFACT_SWEEP_RECOVERY_REQUESTED_KEY, "7")
            .unwrap();
        let policy = load_retention_policy(tmp.path()).unwrap();
        let mut passes = 0usize;
        broker
            .run_artifact_sweep_recovery_worker_loop(
                &policy,
                7,
                Some(ARTIFACT_SWEEP_WORKER_MAX_PASSES),
                None,
                |_broker, _policy, _remaining| {
                    passes += 1;
                    Ok((
                        ArtifactSweepOutcome {
                            lap_exhausted: exhausted,
                            ..ArtifactSweepOutcome::no_work(false, None)
                        },
                        0,
                    ))
                },
            )
            .unwrap();
        let deferred = test_worker_retry_pending(&mut broker, now_ms()).unwrap();
        (passes, deferred)
    }

    #[test]
    fn exhausted_lap_without_progress_stops_the_worker_after_one_pass() {
        let (passes, deferred) = count_artifact_loop_passes(true);
        assert_eq!(
            passes, 1,
            "an exhausted lap that unlinked nothing is not repeated"
        );
        assert!(deferred, "the request waits for its retry time");
        // Control: the same outcome from a pass stopped by its budget keeps
        // the three-pass no-progress allowance.
        let (passes, deferred) = count_artifact_loop_passes(false);
        assert_eq!(passes, ARTIFACT_SWEEP_WORKER_NO_PROGRESS_PASSES);
        assert!(deferred);
    }

    #[test]
    fn an_empty_lap_is_whole_only_when_the_cursor_is_back_where_it_began() {
        let lap = (50, false);
        assert_eq!(empty_lap_step(lap, 50, 90), ((50, false), false));
        assert_eq!(empty_lap_step(lap, 90, 20), ((50, true), false));
        let lap = (50, true);
        assert_eq!(empty_lap_step(lap, 20, 49), ((50, true), false));
        assert_eq!(empty_lap_step(lap, 20, 50), ((50, true), true));
        assert_eq!(empty_lap_step(lap, 20, 10), ((50, true), true));
        // A pass that visited nothing (the GC lock was held) moves nothing on.
        assert_eq!(empty_lap_step(lap, 60, 60), ((50, true), false));
    }

    /// Run one worker loop whose passes move the cursor along `cursors` and
    /// reclaim `reclaimed` entries each; returns how many passes ran.
    fn run_lap_passes(broker: &mut Broker, cursors: &[i64], reclaimed: usize) -> usize {
        let policy = load_retention_policy(broker.main_root()).unwrap();
        let mut passes = 0usize;
        broker
            .run_artifact_sweep_recovery_worker_loop(
                &policy,
                7,
                Some(cursors.len()),
                None,
                |broker, _policy, _remaining| {
                    broker.artifact_sweep_meta_set(
                        ARTIFACT_SWEEP_CURSOR_KEY,
                        &cursors[passes].to_string(),
                    )?;
                    passes += 1;
                    Ok((ArtifactSweepOutcome::no_work(false, None), reclaimed))
                },
            )
            .unwrap();
        passes
    }

    #[test]
    fn a_whole_empty_lap_rests_the_cache_lane_until_space_is_needed() {
        let (tmp, storage) = lap_loop_fixture();
        let mut broker = storage.open(tmp.path()).unwrap();
        broker
            .artifact_sweep_meta_set(ARTIFACT_SWEEP_CURSOR_KEY, "50")
            .unwrap();
        // The lap spans two worker runs.
        assert_eq!(run_lap_passes(&mut broker, &[90, 20], 0), 2);
        assert!(!broker.artifact_sweep_worker_resting(now_ms()).unwrap());
        assert_eq!(run_lap_passes(&mut broker, &[60, 70], 0), 1);
        assert!(broker.artifact_sweep_worker_resting(now_ms()).unwrap());

        broker
            .artifact_sweep_meta_set(ARTIFACT_SWEEP_RETRY_AFTER_KEY, "")
            .unwrap();
        assert!(broker.artifact_sweep_worker_resting(now_ms()).unwrap());
        assert!(
            test_worker_retry_pending(&mut broker, now_ms()).unwrap(),
            "free space is not sampled again on the next open"
        );
        let later = now_ms() + ARTIFACT_SWEEP_EMPTY_LAP_REST_MS + 1;
        assert!(!broker.artifact_sweep_worker_resting(later).unwrap());

        // A request (a session that could not be swept, a command refused for
        // lack of space) ends the rest, and forgets a lap in progress.
        broker.persist_artifact_sweep_recovery_request().unwrap();
        assert!(!broker.artifact_sweep_worker_resting(now_ms()).unwrap());
        assert_eq!(run_lap_passes(&mut broker, &[90, 20], 0), 2);
        broker.persist_artifact_sweep_recovery_request().unwrap();
        assert_eq!(run_lap_passes(&mut broker, &[75], 0), 1);
        assert!(!broker.artifact_sweep_worker_resting(now_ms()).unwrap());
    }

    #[test]
    fn a_lap_follows_the_cursor_moves_of_broker_opens() {
        let (tmp, storage) = lap_loop_fixture();
        let mut broker = storage.open(tmp.path()).unwrap();
        let cursor = |broker: &mut Broker, value: &str| {
            broker
                .artifact_sweep_meta_set(ARTIFACT_SWEEP_CURSOR_KEY, value)
                .unwrap();
        };
        cursor(&mut broker, "50");
        assert_eq!(run_lap_passes(&mut broker, &[90], 0), 1);
        // An open's inline pass wrapped the cursor between two worker runs.
        cursor(&mut broker, "10");
        assert_eq!(run_lap_passes(&mut broker, &[40], 0), 1);
        assert!(!broker.artifact_sweep_worker_resting(now_ms()).unwrap());
        assert_eq!(run_lap_passes(&mut broker, &[55], 0), 1);
        assert!(broker.artifact_sweep_worker_resting(now_ms()).unwrap());
    }

    #[test]
    fn a_request_during_the_pass_keeps_the_lane_from_resting() {
        for (requested, rests) in [(false, true), (true, false)] {
            let (tmp, storage) = lap_loop_fixture();
            let mut broker = storage.open(tmp.path()).unwrap();
            let policy = load_retention_policy(tmp.path()).unwrap();
            broker
                .run_artifact_sweep_recovery_worker_loop(
                    &policy,
                    7,
                    Some(1),
                    None,
                    |broker, _policy, _remaining| {
                        if requested {
                            broker.persist_artifact_sweep_recovery_request()?;
                        }
                        Ok((
                            ArtifactSweepOutcome {
                                lap_exhausted: true,
                                ..ArtifactSweepOutcome::no_work(false, None)
                            },
                            0,
                        ))
                    },
                )
                .unwrap();
            assert_eq!(
                broker.artifact_sweep_worker_resting(now_ms()).unwrap(),
                rests,
                "requested during the pass: {requested}"
            );
        }
    }

    #[test]
    fn only_an_exhausted_lap_with_nothing_put_off_rests() {
        for (reason, rests) in [
            ("live_session", true),
            ("worktree_lifecycle_contended", false),
            ("removal_budget_expired_before_admission", false),
            ("closed_checkout_session_changed", false),
        ] {
            let (tmp, storage) = lap_loop_fixture();
            let mut broker = storage.open(tmp.path()).unwrap();
            let policy = load_retention_policy(tmp.path()).unwrap();
            broker
                .run_artifact_sweep_recovery_worker_loop(
                    &policy,
                    7,
                    Some(1),
                    None,
                    |_broker, _policy, _remaining| {
                        let mut outcome = ArtifactSweepOutcome {
                            lap_exhausted: true,
                            ..ArtifactSweepOutcome::no_work(false, None)
                        };
                        outcome.blockers.by_reason.insert(reason.into(), 1);
                        Ok((outcome, 0))
                    },
                )
                .unwrap();
            assert_eq!(
                broker.artifact_sweep_worker_resting(now_ms()).unwrap(),
                rests,
                "{reason}"
            );
        }
    }

    #[test]
    fn low_disk_space_ends_the_rest_after_an_empty_lap() {
        let (tmp, storage) = lap_loop_fixture();
        let mut broker = storage.open(tmp.path()).unwrap();
        broker
            .artifact_sweep_meta_set(ARTIFACT_SWEEP_CURSOR_KEY, "50")
            .unwrap();
        assert_eq!(run_lap_passes(&mut broker, &[20, 60], 0), 2);
        assert!(broker.artifact_sweep_worker_resting(now_ms()).unwrap());
        // No volume has this much room, so every sample is below it.
        std::fs::write(
            tmp.path().join(".aethyme/broker.toml"),
            format!(
                "[retention]\nartifact_sweep_headroom_bytes = {}\n",
                i64::MAX
            ),
        )
        .unwrap();
        assert!(!broker.artifact_sweep_worker_resting(now_ms()).unwrap());
    }

    #[test]
    fn a_lap_that_reclaims_anything_does_not_rest() {
        let (tmp, storage) = lap_loop_fixture();
        let mut broker = storage.open(tmp.path()).unwrap();
        broker
            .artifact_sweep_meta_set(ARTIFACT_SWEEP_CURSOR_KEY, "50")
            .unwrap();
        assert_eq!(run_lap_passes(&mut broker, &[90, 20], 0), 2);
        assert_eq!(run_lap_passes(&mut broker, &[60], 1), 1);
        assert!(!broker.artifact_sweep_worker_resting(now_ms()).unwrap());
        // The count starts again from here, so passing 50 is no whole lap.
        assert_eq!(run_lap_passes(&mut broker, &[90, 55], 0), 2);
        assert!(!broker.artifact_sweep_worker_resting(now_ms()).unwrap());
    }

    #[test]
    fn exhausted_lap_with_progress_keeps_going() {
        let (tmp, storage) = lap_loop_fixture();
        let mut broker = storage.open(tmp.path()).unwrap();
        broker
            .artifact_sweep_meta_set(ARTIFACT_SWEEP_RECOVERY_REQUESTED_KEY, "7")
            .unwrap();
        let policy = load_retention_policy(tmp.path()).unwrap();
        let mut passes = 0usize;
        broker
            .run_artifact_sweep_recovery_worker_loop(
                &policy,
                7,
                Some(ARTIFACT_SWEEP_WORKER_MAX_PASSES),
                None,
                |_broker, _policy, _remaining| {
                    passes += 1;
                    let reclaimed = usize::from(passes == 1);
                    Ok((
                        ArtifactSweepOutcome {
                            lap_exhausted: true,
                            ..ArtifactSweepOutcome::no_work(false, None)
                        },
                        reclaimed,
                    ))
                },
            )
            .unwrap();
        assert_eq!(
            passes, 2,
            "unlinking entries earns one more pass, then the lap stops"
        );
    }

    #[test]
    fn sweep_pass_that_examines_every_session_but_stays_incomplete_reports_it() {
        let (tmp, storage) = lap_loop_fixture();
        let root = tmp.path().to_path_buf();
        std::fs::write(
            root.join(".aethyme/broker.toml"),
            "[retention]\nartifact_reclaim_days = 0\nartifact_sweep_budget_ms = 5000\n",
        )
        .unwrap();
        let mut broker = storage.open(&root).unwrap();
        let live = broker.start_worktree("live alias owner", None).unwrap();
        let worktree = PathBuf::from(&live.worktree_path);
        let now = now_ms();
        let connection = rusqlite::Connection::open(broker.store().db_path()).unwrap();
        // A closed row that names the live session's checkout: it is
        // sheltered, so the lap cannot finish, but every session is examined.
        connection
            .execute(
                "INSERT INTO sessions (worktree_path, branch, origin, status,
                 cleanup_state, closed_at, created_at, updated_at, last_activity_at)
             VALUES (?1, 'agent/leftover', 'adopted', 'cleaned', 'closed', ?2, ?2, ?2, ?2)",
                rusqlite::params![worktree.to_string_lossy(), now - 10 * 86_400_000],
            )
            .unwrap();
        drop(connection);
        let policy = load_retention_policy(&root).unwrap();
        let (outcome, _) = broker
            .sweep_artifacts_autonomously_with_progress(
                &policy,
                ArtifactSweepScope::AutomaticContinuation,
            )
            .unwrap();
        assert!(!outcome.complete, "{outcome:?}");
        assert!(outcome.lap_exhausted, "{outcome:?}");
    }

    #[test]
    fn incomplete_worker_keeps_request_and_a_new_pressure_request_retries_it() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        git(root, &["init", "-q", "-b", "main"]);
        std::fs::write(root.join("README.md"), "fixture\n").unwrap();
        git(root, &["add", "README.md"]);
        git(root, &["commit", "-qm", "fixture"]);
        std::fs::create_dir_all(root.join(".aethyme")).unwrap();
        let storage = crate::test_storage::TestStorage::new();
        let mut broker = storage.open(root).unwrap();
        broker
            .artifact_sweep_meta_set(ARTIFACT_SWEEP_RECOVERY_REQUESTED_KEY, "7")
            .unwrap();
        broker
            .artifact_sweep_meta_set(ARTIFACT_SWEEP_RECOVERY_COMPLETED_KEY, "3")
            .unwrap();
        let policy = load_retention_policy(root).unwrap();

        broker
            .run_artifact_sweep_recovery_worker_loop(
                &policy,
                7,
                None,
                None,
                |_broker, _policy, _remaining| {
                    Ok((
                        ArtifactSweepOutcome {
                            directories_reclaimed: 0,
                            complete: false,
                            auto_cleanup: None,
                            lap_exhausted: false,
                            ..ArtifactSweepOutcome::no_work(false, None)
                        },
                        0,
                    ))
                },
            )
            .unwrap();
        assert_eq!(
            broker
                .artifact_sweep_meta_get(ARTIFACT_SWEEP_RECOVERY_REQUESTED_KEY)
                .unwrap()
                .as_deref(),
            Some("7"),
            "a stalled cache removal leaves its durable request pending"
        );
        assert_eq!(
            broker
                .artifact_sweep_meta_get(ARTIFACT_SWEEP_RECOVERY_COMPLETED_KEY)
                .unwrap()
                .as_deref(),
            Some("3")
        );
        assert!(test_worker_retry_pending(&mut broker, now_ms()).unwrap());

        broker.persist_artifact_sweep_recovery_request().unwrap();
        let retry_generation = broker
            .artifact_sweep_meta_get(ARTIFACT_SWEEP_RECOVERY_REQUESTED_KEY)
            .unwrap()
            .unwrap();
        assert!(retry_generation.parse::<i64>().unwrap() > 7);
        assert!(!test_worker_retry_pending(&mut broker, now_ms()).unwrap());
        broker
            .run_artifact_sweep_recovery_worker_loop(
                &policy,
                retry_generation.parse().unwrap(),
                None,
                None,
                |_broker, _policy, _remaining| {
                    Ok((
                        ArtifactSweepOutcome {
                            directories_reclaimed: 1,
                            entries_reclaimed: 1,
                            complete: true,
                            auto_cleanup: None,
                            lap_exhausted: false,
                            ..ArtifactSweepOutcome::no_work(true, None)
                        },
                        1,
                    ))
                },
            )
            .unwrap();
        assert_eq!(
            broker
                .artifact_sweep_meta_get(ARTIFACT_SWEEP_RECOVERY_COMPLETED_KEY)
                .unwrap()
                .as_deref(),
            Some(retry_generation.as_str()),
            "a subsequent eligible pass records the requested generation"
        );
        assert!(!test_worker_retry_pending(&mut broker, now_ms()).unwrap());
    }

    #[test]
    fn whole_checkout_requests_require_an_inline_or_drain_deferral() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        git(root, &["init", "-q", "-b", "main"]);
        std::fs::write(root.join("README.md"), "fixture\n").unwrap();
        git(root, &["add", "README.md"]);
        git(root, &["commit", "-qm", "fixture"]);
        std::fs::create_dir_all(root.join(".aethyme")).unwrap();
        std::fs::write(
            root.join(".aethyme/broker.toml"),
            "[retention]\nartifact_sweep_budget_ms = 0\n",
        )
        .unwrap();
        let storage = crate::test_storage::TestStorage::new();
        let mut broker = storage.open(root).unwrap();

        broker
            .artifact_sweep_meta_set(ARTIFACT_SWEEP_RECOVERY_REQUESTED_KEY, "9")
            .unwrap();
        assert!(
            !broker.auto_checkout_cleanup_recovery_requested().unwrap(),
            "a cache-only request does not create checkout-cleanup authority"
        );

        let deferred = crate::auto_cleanup::AutoCleanupReport {
            enabled: true,
            deferred: 1,
            ..crate::auto_cleanup::AutoCleanupReport::default()
        };
        for scope in [
            ArtifactSweepScope::FinishDrain,
            ArtifactSweepScope::AutomaticContinuation,
            ArtifactSweepScope::ClosedSession(7),
        ] {
            broker
                .persist_auto_checkout_cleanup_request(scope, &deferred)
                .unwrap();
            assert!(
                !broker.auto_checkout_cleanup_recovery_requested().unwrap(),
                "{scope:?} must not queue whole-checkout cleanup"
            );
        }
        broker
            .persist_auto_checkout_cleanup_request(
                ArtifactSweepScope::Inline,
                &crate::auto_cleanup::AutoCleanupReport {
                    enabled: true,
                    deferred: 0,
                    ..crate::auto_cleanup::AutoCleanupReport::default()
                },
            )
            .unwrap();
        assert!(
            !broker.auto_checkout_cleanup_recovery_requested().unwrap(),
            "a pass with no deferred candidates must not queue cleanup"
        );
        broker
            .persist_auto_checkout_cleanup_request(
                ArtifactSweepScope::Inline,
                &crate::auto_cleanup::AutoCleanupReport {
                    enabled: false,
                    deferred: 1,
                    ..crate::auto_cleanup::AutoCleanupReport::default()
                },
            )
            .unwrap();
        assert!(
            !broker.auto_checkout_cleanup_recovery_requested().unwrap(),
            "a disabled cleanup policy cannot create a worker request"
        );

        let deferred_retirement = crate::auto_cleanup::AutoCleanupReport {
            enabled: false,
            deferred: 1,
            retirement_deferred_reasons: vec![
                crate::auto_cleanup::SessionRetirementDeferredReason::MoreSessionsRemain {
                    after_session_id: 3,
                    high_water_session_id: 4,
                },
            ],
            ..crate::auto_cleanup::AutoCleanupReport::default()
        };
        for scope in [
            ArtifactSweepScope::FinishDrain,
            ArtifactSweepScope::AutomaticContinuation,
            ArtifactSweepScope::ClosedSession(7),
        ] {
            broker
                .persist_auto_checkout_cleanup_request(scope, &deferred_retirement)
                .unwrap();
            assert!(
                !broker.session_retirement_recovery_requested().unwrap(),
                "{scope:?} must not queue session retirement"
            );
        }
        broker
            .persist_auto_checkout_cleanup_request(ArtifactSweepScope::Inline, &deferred_retirement)
            .unwrap();
        let (retirement_generation, _) = broker.session_retirement_request_state().unwrap();
        assert!(retirement_generation > 0);
        assert!(broker.session_retirement_recovery_requested().unwrap());
        assert!(!broker.auto_checkout_cleanup_recovery_requested().unwrap());
        let (raw, mut retirement_state) = broker.load_session_retirement_state().unwrap();
        retirement_state.completed_generation = retirement_generation;
        assert!(
            broker
                .store_session_retirement_state(raw.as_deref(), &retirement_state)
                .unwrap()
        );

        broker
            .persist_auto_checkout_cleanup_request(ArtifactSweepScope::Drain, &deferred)
            .unwrap();
        let first_generation = broker
            .artifact_sweep_meta_get(AUTO_CHECKOUT_CLEANUP_REQUESTED_KEY)
            .unwrap()
            .expect("ordinary deferrals persist a separate generation");
        assert!(broker.auto_checkout_cleanup_recovery_requested().unwrap());

        let retry_after = now_ms().saturating_add(60_000).to_string();
        broker
            .artifact_sweep_meta_set(AUTO_CHECKOUT_CLEANUP_RETRY_AFTER_KEY, &retry_after)
            .unwrap();
        broker
            .persist_auto_checkout_cleanup_request(ArtifactSweepScope::Inline, &deferred)
            .unwrap();
        assert_eq!(
            broker
                .artifact_sweep_meta_get(AUTO_CHECKOUT_CLEANUP_REQUESTED_KEY)
                .unwrap()
                .as_deref(),
            Some(first_generation.as_str()),
            "an incomplete request remains idempotent"
        );
        assert_eq!(
            broker
                .artifact_sweep_meta_get(AUTO_CHECKOUT_CLEANUP_RETRY_AFTER_KEY)
                .unwrap()
                .as_deref(),
            Some(retry_after.as_str()),
            "repeated deferral cannot bypass the lane backoff"
        );

        broker
            .artifact_sweep_meta_set(AUTO_CHECKOUT_CLEANUP_COMPLETED_KEY, &first_generation)
            .unwrap();
        broker
            .persist_auto_checkout_cleanup_request(ArtifactSweepScope::Drain, &deferred)
            .unwrap();
        let next_generation = broker
            .artifact_sweep_meta_get(AUTO_CHECKOUT_CLEANUP_REQUESTED_KEY)
            .unwrap()
            .unwrap();
        assert!(next_generation.parse::<i64>().unwrap() > first_generation.parse::<i64>().unwrap());
        assert_eq!(
            broker
                .artifact_sweep_meta_get(AUTO_CHECKOUT_CLEANUP_RETRY_AFTER_KEY)
                .unwrap()
                .as_deref(),
            Some(""),
            "a new request after completion clears only its own lane backoff"
        );
    }

    #[test]
    fn checkout_worker_discovery_progress_survives_zero_removal_passes() {
        let temporary = tempfile::tempdir().unwrap();
        let root = temporary.path();
        git(root, &["init", "-q", "-b", "main"]);
        std::fs::write(root.join("README.md"), "fixture\n").unwrap();
        git(root, &["add", "README.md"]);
        git(root, &["commit", "-qm", "fixture"]);
        let storage = crate::test_storage::TestStorage::new();
        let mut broker = storage.open(root).unwrap();
        let connection = rusqlite::Connection::open(broker.store().db_path()).unwrap();
        let closed_at = now_ms();
        for index in 0..289 {
            let worktree = root.join(format!("retained-checkout-{index}"));
            std::fs::create_dir_all(&worktree).unwrap();
            connection
                .execute(
                    "INSERT INTO sessions (worktree_path, branch, origin, status,
                     cleanup_state, closed_at, created_at, updated_at, last_activity_at)
                 VALUES (?1, ?2, 'adopted', 'cleaned', 'closed', ?3, ?3, ?3, ?3)",
                    rusqlite::params![
                        worktree.to_string_lossy(),
                        format!("agent/history-{index}"),
                        closed_at,
                    ],
                )
                .unwrap();
        }
        drop(connection);
        broker
            .artifact_sweep_meta_set(AUTO_CHECKOUT_CLEANUP_REQUESTED_KEY, "1")
            .unwrap();
        broker
            .artifact_sweep_meta_set(AUTO_CHECKOUT_CLEANUP_COMPLETED_KEY, "0")
            .unwrap();
        let mut passes = 0;
        let mut removed = 0usize;
        broker
            .run_auto_checkout_cleanup_recovery_worker_loop(
                1,
                Some(AUTO_CHECKOUT_CLEANUP_WORKER_MAX_PASSES),
                Some(Duration::from_secs(60)),
                |broker, generation, remaining| {
                    passes += 1;
                    let Some(remaining) = remaining else {
                        return Ok(None);
                    };
                    let pass = broker.auto_checkout_cleanup_recovery_pass(
                        generation,
                        Instant::now() + remaining,
                    )?;
                    if let Some((report, _)) = &pass {
                        removed = removed.saturating_add(report.removed.len());
                    }
                    Ok(pass)
                },
            )
            .unwrap();
        assert!(
            passes > ARTIFACT_SWEEP_WORKER_NO_PROGRESS_PASSES,
            "discovery must continue beyond the old zero-removal backoff threshold"
        );
        assert!(
            passes > 8,
            "worker must continue past the former eight-pass worker limit"
        );
        assert_eq!(removed, 0, "the fixture must exercise discovery only");
        let namespace = crate::store::cleanup_cohort::CLEANUP_COHORT_NAMESPACE;
        let group_count = broker
            .store()
            .cleanup_cohort_group_count(namespace, 0, i64::MAX)
            .unwrap();
        assert_eq!(group_count, 289, "the fixture must produce 289 groups");
        let group_cursor = broker
            .store()
            .meta_get("auto_cleanup.cursor")
            .unwrap()
            .expect("the production planner must persist its group cursor");
        let group_cursor: serde_json::Value = serde_json::from_str(&group_cursor).unwrap();
        let group_cursor_after = group_cursor["after_session_id"].as_i64().unwrap();
        let group_cursor_high_water = group_cursor["high_water_session_id"].as_i64().unwrap();
        assert!(
            group_cursor_high_water > 256,
            "the group page limit is 32, so this must cover more than eight pages"
        );
        assert_eq!(
            group_cursor_after, group_cursor_high_water,
            "the group cursor must reach the last of more than eight planner pages"
        );
        assert_eq!(
            broker
                .artifact_sweep_meta_get(AUTO_CHECKOUT_CLEANUP_COMPLETED_KEY)
                .unwrap()
                .as_deref(),
            Some("1"),
            "the production cleanup planner must reach the end of all group pages"
        );
        let state = broker
            .store()
            .cleanup_cohort_scan_state(namespace)
            .unwrap()
            .unwrap();
        assert!(state.complete, "all history rows must be discovered");
        assert!(
            !broker
                .auto_checkout_cleanup_retry_pending(now_ms())
                .unwrap(),
            "actual discovery progress must not be treated as a stalled worker"
        );
    }

    /// A close that finds the GC lock held (the background worker holds it
    /// for most of a run) is the expected case, not a failure: the wake
    /// names the holder without waiting, the request stays in the close
    /// outbox, and the holder's own reconcile (the running worker's, before
    /// its requested-cleanup lane) queues it.
    #[cfg(unix)]
    #[test]
    fn a_close_that_finds_the_gc_lock_held_leaves_its_request_for_the_holder() {
        let temporary = tempfile::tempdir().unwrap();
        let root = temporary.path();
        git(root, &["init", "-q", "-b", "main"]);
        std::fs::write(root.join("README.md"), "fixture\n").unwrap();
        git(root, &["add", "README.md"]);
        git(root, &["commit", "-qm", "fixture"]);
        let storage = crate::test_storage::TestStorage::new();
        let mut broker = storage.open(root).unwrap();
        let connection = rusqlite::Connection::open(broker.store().db_path()).unwrap();
        connection
            .execute(
                "INSERT INTO sessions (worktree_path, branch, origin, status, cleanup_state,
                 created_at, updated_at, last_activity_at, closed_at)
             VALUES (?1, 'agent/just-closed', 'spawned', 'cleaned', 'closed', 1, 1, 1, 1)",
                [root.join("just-closed").to_string_lossy().as_ref()],
            )
            .unwrap();
        let session_id = connection.last_insert_rowid();
        connection
            .execute(
                "INSERT INTO closed_checkout_cleanup_requests
                 (session_id, requested_at_ms, not_before_ms, last_progress_at_ms)
             VALUES (?1, 1, 1, 1)",
                [session_id],
            )
            .unwrap();
        drop(connection);
        std::fs::create_dir_all(root.join(".aethyme")).unwrap();
        // A live process (this one) holds the GC lock, as the worker does.
        std::fs::write(
            root.join(".aethyme/gc.lock"),
            format!("{}\n", std::process::id()),
        )
        .unwrap();
        let started = Instant::now();
        let wake = broker
            .request_checkout_cleanup_after_close(session_id)
            .unwrap();
        assert!(
            started.elapsed() < Duration::from_secs(1),
            "a close never waits"
        );
        assert_eq!(
            wake,
            PostCloseCleanupWake::DeferredToHolder {
                pid: std::process::id().to_string()
            }
        );
        let generation = |broker: &mut Broker| {
            broker
                .artifact_sweep_meta_get(AUTO_CHECKOUT_CLEANUP_REQUESTED_KEY)
                .unwrap()
                .and_then(|value| value.parse::<i64>().ok())
                .unwrap_or(0)
        };
        assert_eq!(
            generation(&mut broker),
            0,
            "no generation queued while the holder has the lock"
        );
        assert!(
            broker
                .store()
                .pending_checkout_cleanup_request(session_id)
                .unwrap()
                .is_some(),
            "the close outbox keeps the request"
        );

        // The holder releases the lock; its reconcile queues the request.
        std::fs::remove_file(root.join(".aethyme/gc.lock")).unwrap();
        broker.reconcile_checkout_cleanup_outbox().unwrap();
        assert!(generation(&mut broker) > 0);
        assert!(broker.auto_checkout_cleanup_recovery_requested().unwrap());
        assert_eq!(
            broker
                .request_checkout_cleanup_after_close(session_id)
                .unwrap(),
            PostCloseCleanupWake::Queued
        );
    }

    #[cfg(unix)]
    #[test]
    fn retained_checkout_outbox_reconciliation_preserves_cooldown() {
        let temporary = tempfile::tempdir().unwrap();
        let root = temporary.path();
        git(root, &["init", "-q", "-b", "main"]);
        std::fs::write(root.join("README.md"), "fixture\n").unwrap();
        git(root, &["add", "README.md"]);
        git(root, &["commit", "-qm", "fixture"]);
        let storage = crate::test_storage::TestStorage::new();
        let mut broker = storage.open(root).unwrap();
        let stale = broker
            .start_worktree("stale open retirement candidate", None)
            .unwrap();
        age_open_session_for_retirement(&mut broker, stale.id, Path::new(&stale.worktree_path));
        let connection = rusqlite::Connection::open(broker.store().db_path()).unwrap();
        let future_checkout_cleanup = now_ms().saturating_add(24 * 60 * 60 * 1_000);
        connection
            .execute(
                "INSERT INTO sessions (worktree_path, branch, origin, status, cleanup_state,
                 created_at, updated_at, last_activity_at, closed_at)
             VALUES (?1, 'agent/retained', 'spawned', 'cleaned', 'closed', 1, 1, 1, 1)",
                [root.join("retained-checkout").to_string_lossy().as_ref()],
            )
            .unwrap();
        let session_id = connection.last_insert_rowid();
        connection
            .execute(
                "INSERT INTO closed_checkout_cleanup_requests
                 (session_id, requested_at_ms, not_before_ms, last_progress_at_ms)
             VALUES (?1, 1, 1, 1)",
                [session_id],
            )
            .unwrap();
        connection
            .execute(
                "UPDATE closed_checkout_cleanup_requests SET not_before_ms = ?1
                 WHERE session_id = ?2",
                rusqlite::params![future_checkout_cleanup, session_id],
            )
            .unwrap();
        drop(connection);
        broker
            .artifact_sweep_meta_set(AUTO_CHECKOUT_CLEANUP_REQUESTED_KEY, "7")
            .unwrap();
        broker
            .artifact_sweep_meta_set(AUTO_CHECKOUT_CLEANUP_COMPLETED_KEY, "7")
            .unwrap();
        let retry_after = future_checkout_cleanup.to_string();
        broker
            .artifact_sweep_meta_set(AUTO_CHECKOUT_CLEANUP_RETRY_AFTER_KEY, &retry_after)
            .unwrap();
        broker.reconcile_checkout_cleanup_outbox().unwrap();
        broker.reconcile_checkout_cleanup_outbox().unwrap();
        assert_eq!(
            broker
                .artifact_sweep_meta_get(AUTO_CHECKOUT_CLEANUP_RETRY_AFTER_KEY)
                .unwrap()
                .as_deref(),
            Some(retry_after.as_str())
        );
        assert!(
            broker
                .auto_checkout_cleanup_retry_pending(now_ms())
                .unwrap()
        );
        assert!(
            broker
                .store()
                .pending_checkout_cleanup_request(session_id)
                .unwrap()
                .unwrap()
                .completed_at_ms
                .is_none(),
            "retained checkout must remain an outstanding obligation"
        );

        let policy = load_retention_policy(root).unwrap();
        let retirement_generation = broker
            .request_session_retirement_if_due(&policy, ArtifactSweepScope::Inline)
            .unwrap()
            .expect("session retirement has an independent request");
        assert!(
            broker
                .auto_checkout_cleanup_retry_pending(now_ms())
                .unwrap(),
            "the physical checkout lane remains in cooldown"
        );
        assert!(
            broker
                .session_retirement_due_generation(now_ms())
                .unwrap()
                .is_some(),
            "retirement admission does not inherit checkout cooldown"
        );
        broker
            .run_session_retirement_recovery_worker_loop(
                retirement_generation,
                Some(SESSION_RETIREMENT_WORKER_MAX_PASSES),
                Some(Duration::from_secs(5)),
            )
            .unwrap();
        assert_eq!(
            broker.store().session(stale.id).unwrap().cleanup_state,
            crate::SessionCleanupState::Closed,
            "the stale open session retires despite a future closed-checkout cleanup"
        );
        assert!(
            broker
                .store()
                .pending_checkout_cleanup_request(session_id)
                .unwrap()
                .unwrap()
                .completed_at_ms
                .is_none(),
            "retirement does not consume the closed checkout's physical-removal request"
        );
        assert!(
            broker
                .auto_checkout_cleanup_retry_pending(now_ms())
                .unwrap(),
            "retirement leaves the physical-removal cooldown intact"
        );
    }

    /// A worker refused the process listing (it inherited a sandboxed
    /// caller's sandbox) closes nothing, an `Unbound` session included, and
    /// stops its retirement lane with the request pending for a worker that
    /// can see.
    #[cfg(unix)]
    #[test]
    fn a_worker_refused_the_process_listing_closes_nothing_and_stops() {
        let temporary = tempfile::tempdir().unwrap();
        let root = temporary.path();
        git(root, &["init", "-q", "-b", "main"]);
        std::fs::write(root.join("README.md"), "fixture\n").unwrap();
        git(root, &["add", "README.md"]);
        git(root, &["commit", "-qm", "fixture"]);
        std::fs::create_dir_all(root.join(".aethyme")).unwrap();
        std::fs::write(
            root.join(".aethyme/broker.toml"),
            "[retention]\nsession_abandoned_after_hours = 72\n",
        )
        .unwrap();
        let storage = crate::test_storage::TestStorage::new();
        let mut broker = storage.open(root).unwrap();
        let stale = broker
            .start_worktree("retirement under a refused listing", None)
            .unwrap();
        age_open_session_for_retirement(&mut broker, stale.id, Path::new(&stale.worktree_path));
        let policy = load_retention_policy(root).unwrap();
        let request_generation = broker
            .request_session_retirement_if_due(&policy, ArtifactSweepScope::Inline)
            .unwrap()
            .expect("a retirement request is queued");

        crate::session_holder::deny_process_tables_for_test(true);
        let result = broker.run_session_retirement_recovery_worker_loop(
            request_generation,
            Some(SESSION_RETIREMENT_WORKER_MAX_PASSES),
            Some(Duration::from_secs(5)),
        );
        crate::session_holder::deny_process_tables_for_test(false);
        result.unwrap();

        assert_eq!(
            broker.store().session(stale.id).unwrap().cleanup_state,
            crate::SessionCleanupState::Open,
            "a pass that cannot list processes closes nothing"
        );
        let (requested, completed) = broker.session_retirement_request_state().unwrap();
        assert_eq!(requested, request_generation);
        assert!(completed < requested, "the request stays pending");
        assert!(
            crate::stale_session_policy::process_table_denied_since(broker.store_ref(), now_ms())
                .is_some(),
            "the refusal is recorded for broker status"
        );

        // A worker that can list processes then closes it.
        broker
            .store()
            .meta_set(
                SESSION_RETIREMENT_STATE_KEY,
                &serde_json::to_string(&SessionRetirementRequestState::default()).unwrap(),
            )
            .unwrap();
        let request_generation = broker
            .request_session_retirement_if_due(&policy, ArtifactSweepScope::Inline)
            .unwrap()
            .expect("a fresh request is queued");
        broker
            .run_session_retirement_recovery_worker_loop(
                request_generation,
                Some(SESSION_RETIREMENT_WORKER_MAX_PASSES),
                Some(Duration::from_secs(5)),
            )
            .unwrap();
        assert_eq!(
            broker.store().session(stale.id).unwrap().cleanup_state,
            crate::SessionCleanupState::Closed
        );
    }

    #[cfg(unix)]
    #[test]
    fn zero_artifact_budget_queues_retirement_even_when_gc_lock_is_busy() {
        let temporary = tempfile::tempdir().unwrap();
        let root = temporary.path();
        git(root, &["init", "-q", "-b", "main"]);
        std::fs::write(root.join("README.md"), "fixture\n").unwrap();
        git(root, &["add", "README.md"]);
        git(root, &["commit", "-qm", "fixture"]);
        std::fs::create_dir_all(root.join(".aethyme")).unwrap();
        std::fs::write(
            root.join(".aethyme/broker.toml"),
            "[retention]\nsession_abandoned_after_hours = 72\nartifact_sweep_budget_ms = 0\n",
        )
        .unwrap();
        let storage = crate::test_storage::TestStorage::new();
        let mut broker = storage.open(root).unwrap();
        let stale = broker
            .start_worktree("zero-budget retirement candidate", None)
            .unwrap();
        age_open_session_for_retirement(&mut broker, stale.id, Path::new(&stale.worktree_path));
        broker
            .store()
            .meta_set(
                SESSION_RETIREMENT_STATE_KEY,
                &serde_json::to_string(&SessionRetirementRequestState::default()).unwrap(),
            )
            .unwrap();
        broker
            .artifact_sweep_meta_set(ARTIFACT_SWEEP_STAMP_KEY, &now_ms().to_string())
            .unwrap();
        let policy = load_retention_policy(root).unwrap();
        let lock = GcLock::acquire(root).unwrap();

        let (outcome, entries) = broker
            .sweep_artifacts_autonomously_with_progress(&policy, ArtifactSweepScope::Inline)
            .unwrap();
        assert!(outcome.complete);
        assert!(outcome.auto_cleanup.is_none());
        assert_eq!(entries, 0);
        assert!(
            broker.session_retirement_recovery_requested().unwrap(),
            "the no-cache pass leaves an independent retirement request while another GC holds the lock"
        );
        let request_generation = broker.session_retirement_request_state().unwrap().0;
        assert!(request_generation > 0);
        drop(lock);

        broker
            .run_session_retirement_recovery_worker_loop(
                request_generation,
                Some(SESSION_RETIREMENT_WORKER_MAX_PASSES),
                Some(Duration::from_secs(5)),
            )
            .unwrap();
        assert_eq!(
            broker.store().session(stale.id).unwrap().cleanup_state,
            crate::SessionCleanupState::Closed
        );
        assert_eq!(
            broker.session_retirement_request_state().unwrap(),
            (request_generation, request_generation),
            "the worker completes only the queued generation"
        );
    }

    /// A retirement pass takes the GC lock too: while a foreground command
    /// waits for it, the retirement worker gives the rest of its tranche up
    /// instead of taking the lock, and the request stays for a later run.
    #[cfg(unix)]
    #[test]
    fn session_retirement_yields_to_a_waiting_foreground_command() {
        let temporary = tempfile::tempdir().unwrap();
        let root = temporary.path();
        git(root, &["init", "-q", "-b", "main"]);
        std::fs::write(root.join("README.md"), "fixture\n").unwrap();
        git(root, &["add", "README.md"]);
        git(root, &["commit", "-qm", "fixture"]);
        std::fs::create_dir_all(root.join(".aethyme")).unwrap();
        std::fs::write(
            root.join(".aethyme/broker.toml"),
            "[retention]\nsession_abandoned_after_hours = 72\nartifact_sweep_budget_ms = 0\n",
        )
        .unwrap();
        let storage = crate::test_storage::TestStorage::new();
        let mut broker = storage.open(root).unwrap();
        let stale = broker
            .start_worktree("retirement yields to a waiter", None)
            .unwrap();
        age_open_session_for_retirement(&mut broker, stale.id, Path::new(&stale.worktree_path));
        broker
            .store()
            .meta_set(
                SESSION_RETIREMENT_STATE_KEY,
                &serde_json::to_string(&SessionRetirementRequestState::default()).unwrap(),
            )
            .unwrap();
        broker
            .artifact_sweep_meta_set(ARTIFACT_SWEEP_STAMP_KEY, &now_ms().to_string())
            .unwrap();
        let policy = load_retention_policy(root).unwrap();
        let lock = GcLock::acquire(root).unwrap();
        broker
            .sweep_artifacts_autonomously_with_progress(&policy, ArtifactSweepScope::Inline)
            .unwrap();
        drop(lock);
        let request_generation = broker.session_retirement_request_state().unwrap().0;
        assert!(request_generation > 0);

        let mut waiter = std::process::Command::new("sleep")
            .arg("60")
            .spawn()
            .unwrap();
        let waiters = gc_lock_waiters_dir(root, true).unwrap();
        std::fs::write(waiters.join(waiter.id().to_string()), b"").unwrap();
        let result = broker.run_session_retirement_recovery_worker_loop(
            request_generation,
            Some(SESSION_RETIREMENT_WORKER_MAX_PASSES),
            Some(Duration::from_millis(600)),
        );
        let _ = waiter.kill();
        let _ = waiter.wait();
        result.unwrap();
        assert_ne!(
            broker.store().session(stale.id).unwrap().cleanup_state,
            crate::SessionCleanupState::Closed,
            "no retirement pass ran while the command waited"
        );
        let (requested, completed) = broker.session_retirement_request_state().unwrap();
        assert_eq!(requested, request_generation);
        assert!(completed < request_generation, "the request stays");
    }

    /// A repository with one open session past the abandonment window and a
    /// queued retirement request, for the retirement lock tests.
    #[cfg(unix)]
    fn queued_retirement_fixture(
        label: &str,
    ) -> (
        tempfile::TempDir,
        crate::test_storage::TestStorage,
        crate::Broker,
        crate::Session,
        i64,
    ) {
        let temporary = tempfile::tempdir().unwrap();
        let root = temporary.path().to_path_buf();
        git(&root, &["init", "-q", "-b", "main"]);
        std::fs::write(root.join("README.md"), "fixture\n").unwrap();
        git(&root, &["add", "README.md"]);
        git(&root, &["commit", "-qm", "fixture"]);
        std::fs::create_dir_all(root.join(".aethyme")).unwrap();
        std::fs::write(
            root.join(".aethyme/broker.toml"),
            "[retention]\nsession_abandoned_after_hours = 72\nartifact_sweep_budget_ms = 0\n",
        )
        .unwrap();
        let storage = crate::test_storage::TestStorage::new();
        let mut broker = storage.open(&root).unwrap();
        let stale = broker.start_worktree(label, None).unwrap();
        age_open_session_for_retirement(&mut broker, stale.id, Path::new(&stale.worktree_path));
        broker
            .store()
            .meta_set(
                SESSION_RETIREMENT_STATE_KEY,
                &serde_json::to_string(&SessionRetirementRequestState::default()).unwrap(),
            )
            .unwrap();
        let policy = load_retention_policy(&root).unwrap();
        let generation = broker
            .request_session_retirement_if_due(&policy, ArtifactSweepScope::Inline)
            .unwrap()
            .expect("a retirement request is queued");
        (temporary, storage, broker, stale, generation)
    }

    /// The retirement pass's GC-lock wait never takes the lock ahead of a
    /// foreground command that announced it waits: with a waiter's notice
    /// present the pass does not run, even once the lock is free, and says
    /// it yielded.
    #[cfg(unix)]
    #[test]
    fn a_retirement_pass_never_takes_the_lock_ahead_of_a_waiting_command() {
        let (temporary, _storage, mut broker, stale, generation) =
            queued_retirement_fixture("retirement behind a waiting command");
        let root = temporary.path();
        let held = GcLock::acquire(root).unwrap();
        let mut waiter = std::process::Command::new("sleep")
            .arg("60")
            .spawn()
            .unwrap();
        let waiters = gc_lock_waiters_dir(root, true).unwrap();
        std::fs::write(waiters.join(waiter.id().to_string()), b"").unwrap();
        drop(held);

        let recorder = crate::phase_telemetry::Recorder::default();
        let installed = crate::phase_telemetry::install(recorder.clone());
        let mut yielded = false;
        let pass = broker.session_retirement_recovery_pass(
            generation,
            Instant::now() + Duration::from_secs(2),
            &mut yielded,
        );
        drop(installed);
        let _ = waiter.kill();
        let _ = waiter.wait();
        assert!(pass.unwrap().is_none(), "no retirement pass ran");
        assert!(yielded);
        let counts = recorder.totals().1;
        assert_eq!(
            counts.get("session_retirement_gc_lock_yielded_to_foreground"),
            Some(&1)
        );
        assert_eq!(counts.get("session_retirement_gc_lock_busy"), None);
        assert_ne!(
            broker.store().session(stale.id).unwrap().cleanup_state,
            crate::SessionCleanupState::Closed
        );
        let (requested, completed) = broker.session_retirement_request_state().unwrap();
        assert_eq!(requested, generation);
        assert!(completed < generation, "the request stays");
    }

    /// The worker's retirement share runs, and closes a session past the
    /// window, while another repository's worker keeps the host deleter
    /// slot: closing deletes nothing, so it does not wait for the slot.
    #[cfg(unix)]
    #[test]
    fn retirement_runs_while_another_worker_holds_the_deleter_slot() {
        let (_temporary, _storage, mut broker, stale, generation) =
            queued_retirement_fixture("retirement beside a deleting worker");
        let host = tempfile::tempdir().unwrap();
        let other = match wait_for_host_deleter_slot(
            Some(host.path()),
            Duration::ZERO,
            Duration::from_millis(1),
            |_| unreachable!("a zero wait never sleeps"),
        )
        .0
        {
            HostDeleterSlot::Held(lock) => lock,
            _ => panic!("another worker deletes"),
        };
        let scope = unattended_pacing::install(
            unattended_pacing::UnattendedPacer::new(
                unattended_pacing::UnlinkRate::Unlimited,
                Box::new(unattended_pacing::FakeClock::new()),
                Box::new(unattended_pacing::Scripted {
                    samples: vec![unattended_pacing::PressureSample::default()],
                    reads: Default::default(),
                }),
            )
            .with_host_directory(Some(host.path().to_path_buf())),
        );
        let recorder = crate::phase_telemetry::Recorder::default();
        let installed = crate::phase_telemetry::install(recorder.clone());
        broker
            .run_worker_retirement_share(generation, Instant::now())
            .unwrap();
        drop(installed);
        let busy = unattended_pacing::current_summary(0)
            .unwrap()
            .host_slot_busy;
        drop(scope);
        drop(other);
        assert_eq!(
            broker.store().session(stale.id).unwrap().cleanup_state,
            crate::SessionCleanupState::Closed
        );
        assert_eq!(busy, 0, "the share never asked for the slot");
        let counts = recorder.totals().1;
        assert_eq!(counts.get("artifact_worker_host_slot_pin_busy"), None);
        assert!(counts.contains_key("artifact_worker_retirement_share_used"));
    }

    /// A GC lock another process keeps through the pass's bounded wait
    /// defers retirement for one minute, not ten.
    #[cfg(unix)]
    #[test]
    fn a_held_gc_lock_defers_retirement_for_one_minute() {
        let (temporary, _storage, mut broker, stale, generation) =
            queued_retirement_fixture("retirement behind a held lock");
        let held = GcLock::acquire(temporary.path()).unwrap();
        let recorder = crate::phase_telemetry::Recorder::default();
        let installed = crate::phase_telemetry::install(recorder.clone());
        let before = now_ms();
        broker
            .run_session_retirement_recovery_worker_loop(
                generation,
                Some(SESSION_RETIREMENT_WORKER_MAX_PASSES),
                Some(Duration::from_millis(400)),
            )
            .unwrap();
        let after = now_ms();
        drop(installed);
        drop(held);
        assert_eq!(
            recorder.totals().1.get("session_retirement_gc_lock_busy"),
            Some(&1)
        );
        assert_ne!(
            broker.store().session(stale.id).unwrap().cleanup_state,
            crate::SessionCleanupState::Closed
        );
        let (_, state) = broker.load_session_retirement_state().unwrap();
        assert_eq!(state.requested_generation, generation);
        assert!(state.completed_generation < generation);
        assert!(
            state.retry_after_ms >= before + SESSION_RETIREMENT_LOCK_BUSY_RETRY_MS
                && state.retry_after_ms <= after + SESSION_RETIREMENT_LOCK_BUSY_RETRY_MS,
            "{state:?}"
        );
        assert_eq!(SESSION_RETIREMENT_LOCK_BUSY_RETRY_MS, 60_000);
    }

    #[test]
    fn stale_session_retirement_completion_cannot_ack_a_newer_cas_generation() {
        let temporary = tempfile::tempdir().unwrap();
        let root = temporary.path();
        git(root, &["init", "-q", "-b", "main"]);
        std::fs::write(root.join("README.md"), "fixture\n").unwrap();
        git(root, &["add", "README.md"]);
        git(root, &["commit", "-qm", "fixture"]);
        std::fs::create_dir_all(root.join(".aethyme")).unwrap();
        let storage = crate::test_storage::TestStorage::new();
        let mut broker = storage.open(root).unwrap();
        let policy = load_retention_policy(root).unwrap();
        let lock = GcLock::acquire(root).unwrap();

        let generation = broker
            .request_session_retirement_if_due(&policy, ArtifactSweepScope::Inline)
            .unwrap()
            .expect("request CAS must not wait for the lifecycle lock");
        let (raw, mut state) = broker.load_session_retirement_state().unwrap();
        state.requested_generation = generation.checked_add(1).unwrap();
        state.completed_generation = generation.saturating_sub(1);
        state.retry_after_ms = 123;
        assert!(
            broker
                .store_session_retirement_state(raw.as_deref(), &state)
                .unwrap()
        );

        broker
            .complete_session_retirement_request(generation)
            .unwrap();
        let (_, after) = broker.load_session_retirement_state().unwrap();
        assert_eq!(after.requested_generation, generation + 1);
        assert_eq!(after.completed_generation, generation - 1);
        assert_eq!(after.retry_after_ms, 123);

        let invalid_state = SessionRetirementRequestState {
            version: SESSION_RETIREMENT_STATE_VERSION.saturating_add(1),
            requested_generation: generation + 2,
            completed_generation: generation + 1,
            retry_after_ms: 0,
        };
        let invalid_raw = serde_json::to_string(&invalid_state).unwrap();
        broker
            .store()
            .meta_set(SESSION_RETIREMENT_STATE_KEY, &invalid_raw)
            .unwrap();
        assert_eq!(
            broker
                .request_session_retirement_if_due(&policy, ArtifactSweepScope::Inline)
                .unwrap(),
            None,
            "an unknown state version is not reset into retirement authority"
        );
        assert_eq!(
            broker.session_retirement_recovery_state().unwrap(),
            None,
            "an invalid private lane does not claim a pending or completed request"
        );
        assert_eq!(
            broker
                .store()
                .meta_get(SESSION_RETIREMENT_STATE_KEY)
                .unwrap()
                .as_deref(),
            Some(invalid_raw.as_str()),
            "unknown state remains fail-closed and inspectable"
        );
        drop(lock);
    }

    #[test]
    fn stale_checkout_generation_cannot_run_or_complete_a_newer_request() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        git(root, &["init", "-q", "-b", "main"]);
        std::fs::write(root.join("README.md"), "fixture\n").unwrap();
        git(root, &["add", "README.md"]);
        git(root, &["commit", "-qm", "fixture"]);
        std::fs::create_dir_all(root.join(".aethyme")).unwrap();
        let storage = crate::test_storage::TestStorage::new();
        let mut broker = storage.open(root).unwrap();
        broker
            .artifact_sweep_meta_set(AUTO_CHECKOUT_CLEANUP_REQUESTED_KEY, "8")
            .unwrap();
        broker
            .artifact_sweep_meta_set(AUTO_CHECKOUT_CLEANUP_COMPLETED_KEY, "3")
            .unwrap();

        broker
            .run_auto_checkout_cleanup_recovery_worker_loop(
                7,
                Some(1),
                Some(Duration::from_secs(1)),
                |broker, generation, pass_budget| {
                    let deadline = Instant::now()
                        + pass_budget.unwrap_or(AUTO_CHECKOUT_CLEANUP_WORKER_PASS_BUDGET);
                    broker.auto_checkout_cleanup_recovery_pass(generation, deadline)
                },
            )
            .unwrap();

        assert_eq!(
            broker
                .artifact_sweep_meta_get(AUTO_CHECKOUT_CLEANUP_REQUESTED_KEY)
                .unwrap()
                .as_deref(),
            Some("8"),
            "a stale pass cannot replace the newer request generation"
        );
        assert_eq!(
            broker
                .artifact_sweep_meta_get(AUTO_CHECKOUT_CLEANUP_COMPLETED_KEY)
                .unwrap()
                .as_deref(),
            Some("3"),
            "a stale pass cannot complete the newer request"
        );
        assert!(
            broker
                .auto_checkout_cleanup_retry_pending(now_ms())
                .unwrap()
        );
    }

    #[test]
    fn cache_lane_error_still_dispatches_due_checkout_cleanup() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        git(root, &["init", "-q", "-b", "main"]);
        std::fs::write(root.join("README.md"), "fixture\n").unwrap();
        git(root, &["add", "README.md"]);
        git(root, &["commit", "-qm", "fixture"]);
        std::fs::create_dir_all(root.join(".aethyme")).unwrap();
        let storage = crate::test_storage::TestStorage::new();
        let mut broker = storage.open(root).unwrap();
        broker
            .artifact_sweep_meta_set(AUTO_CHECKOUT_CLEANUP_REQUESTED_KEY, "7")
            .unwrap();
        broker
            .artifact_sweep_meta_set(AUTO_CHECKOUT_CLEANUP_COMPLETED_KEY, "3")
            .unwrap();
        let mut cleanup_dispatched = false;

        broker
            .run_cleanup_after_cache_lane(
                Err(BrokerOpError::RetentionConfig(
                    crate::RetentionConfigError::Parse("invalid fixture retention policy".into()),
                )),
                |broker| {
                    cleanup_dispatched = true;
                    assert!(broker.auto_checkout_cleanup_recovery_requested()?);
                    Ok(())
                },
            )
            .unwrap();

        assert!(cleanup_dispatched);
        assert!(test_worker_retry_pending(&mut broker, now_ms()).unwrap());
        assert!(broker.auto_checkout_cleanup_recovery_requested().unwrap());
        assert!(
            !broker
                .auto_checkout_cleanup_retry_pending(now_ms())
                .unwrap()
        );

        let mut cleanup_dispatched_after_db_error = false;
        let result = broker.run_cleanup_after_cache_lane(
            Err(BrokerOpError::Store(crate::BrokerError::Sqlite(
                rusqlite::Error::InvalidQuery,
            ))),
            |_broker| {
                cleanup_dispatched_after_db_error = true;
                Ok(())
            },
        );
        assert!(result.is_err(), "database errors remain fatal");
        assert!(!cleanup_dispatched_after_db_error);
    }

    #[test]
    fn checkout_cleanup_timeout_keeps_request_and_cursor_durable() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        git(root, &["init", "-q", "-b", "main"]);
        std::fs::write(root.join("README.md"), "fixture\n").unwrap();
        git(root, &["add", "README.md"]);
        git(root, &["commit", "-qm", "fixture"]);
        std::fs::create_dir_all(root.join(".aethyme")).unwrap();
        let storage = crate::test_storage::TestStorage::new();
        let mut broker = storage.open(root).unwrap();
        broker
            .artifact_sweep_meta_set(AUTO_CHECKOUT_CLEANUP_REQUESTED_KEY, "7")
            .unwrap();
        broker
            .artifact_sweep_meta_set(AUTO_CHECKOUT_CLEANUP_COMPLETED_KEY, "3")
            .unwrap();
        let cursor = r#"{"version":1,"after_session_id":4,"high_water_session_id":9}"#;
        broker
            .store()
            .meta_set("auto_cleanup.cursor", cursor)
            .unwrap();

        broker
            .run_auto_checkout_cleanup_recovery_worker_loop(
                7,
                Some(8),
                Some(Duration::from_millis(10)),
                |_broker, _generation, pass_budget| {
                    assert!(pass_budget.is_some());
                    std::thread::sleep(Duration::from_millis(20));
                    Ok(Some((
                        crate::auto_cleanup::AutoCleanupReport {
                            enabled: true,
                            deferred: 1,
                            ..crate::auto_cleanup::AutoCleanupReport::default()
                        },
                        false,
                    )))
                },
            )
            .unwrap();

        assert_eq!(
            broker
                .artifact_sweep_meta_get(AUTO_CHECKOUT_CLEANUP_REQUESTED_KEY)
                .unwrap()
                .as_deref(),
            Some("7")
        );
        assert_eq!(
            broker
                .artifact_sweep_meta_get(AUTO_CHECKOUT_CLEANUP_COMPLETED_KEY)
                .unwrap()
                .as_deref(),
            Some("3"),
            "a timed-out cleanup pass cannot complete its request"
        );
        assert_eq!(
            broker
                .store()
                .meta_get("auto_cleanup.cursor")
                .unwrap()
                .as_deref(),
            Some(cursor),
            "the worker preserves the durable fair cursor for its next attempt"
        );
        assert!(
            broker
                .auto_checkout_cleanup_retry_pending(now_ms())
                .unwrap()
        );
    }

    #[cfg(unix)]
    #[test]
    fn whole_checkout_worker_uses_its_request_and_leaves_gc_journal_untouched() {
        let tmp = tempfile::tempdir().unwrap();
        let origin = tmp.path().join("origin.git");
        let origin_text = origin.to_string_lossy().into_owned();
        let publisher = tmp.path().join("publisher");
        let repo = tmp.path().join("repo");
        git(
            tmp.path(),
            &["init", "-q", "--bare", "-b", "main", "origin.git"],
        );
        git(
            tmp.path(),
            &["clone", "-q", origin_text.as_str(), "publisher"],
        );
        std::fs::write(publisher.join(".gitignore"), "/.aethyme/\ntarget/\n.env\n").unwrap();
        std::fs::write(publisher.join("README.md"), "fixture\n").unwrap();
        git(&publisher, &["add", "-A"]);
        git(&publisher, &["commit", "-qm", "fixture"]);
        git(&publisher, &["push", "-q", "origin", "main"]);
        git(tmp.path(), &["clone", "-q", origin_text.as_str(), "repo"]);
        std::fs::create_dir_all(repo.join(".aethyme")).unwrap();
        std::fs::write(
            repo.join(".aethyme/broker.toml"),
            "[retention]\nartifact_sweep_budget_ms = 0\nclosed_worktree_grace_hours = 0\n",
        )
        .unwrap();

        let storage = crate::test_storage::TestStorage::new();
        let mut broker = storage.open(&repo).unwrap();
        let session = broker
            .start_worktree("merged worker candidate", None)
            .unwrap();
        let worktree = PathBuf::from(&session.worktree_path);
        std::fs::write(worktree.join("feature.txt"), "landed\n").unwrap();
        git(&worktree, &["add", "feature.txt"]);
        git(&worktree, &["commit", "-qm", "feature"]);
        let remote_branch = format!("HEAD:refs/heads/{}", session.branch);
        git(&worktree, &["push", "-q", "origin", remote_branch.as_str()]);
        git(&publisher, &["fetch", "-q", "origin"]);
        let remote_branch = format!("origin/{}", session.branch);
        git(
            &publisher,
            &[
                "merge",
                "-q",
                "--no-ff",
                "-m",
                "merge",
                remote_branch.as_str(),
            ],
        );
        git(&publisher, &["push", "-q", "origin", "main"]);
        git(&repo, &["fetch", "-q", "origin"]);
        broker.close(session.id).unwrap();

        let journal_path = repo.join(".aethyme/gc-journal.json");
        let journal = GcJournal::from(broker.gc_plan().unwrap());
        write_journal(&journal_path, &journal).unwrap();
        let journal_before = std::fs::read(&journal_path).unwrap();
        let deferred = crate::auto_cleanup::AutoCleanupReport {
            enabled: true,
            deferred: 1,
            ..crate::auto_cleanup::AutoCleanupReport::default()
        };
        broker
            .artifact_sweep_meta_set(AUTO_CHECKOUT_CLEANUP_COMPLETED_KEY, "0")
            .unwrap();
        broker
            .persist_auto_checkout_cleanup_request(ArtifactSweepScope::Drain, &deferred)
            .unwrap();
        let first_generation = broker
            .artifact_sweep_meta_get(AUTO_CHECKOUT_CLEANUP_REQUESTED_KEY)
            .unwrap()
            .unwrap()
            .parse::<i64>()
            .unwrap();

        let cleanup_config = repo.join(".aethyme/config.toml");
        std::fs::write(&cleanup_config, "[cleanup]\nauto_remove = \"invalid\"\n").unwrap();
        let (invalid_report, invalid_completed) = broker
            .auto_checkout_cleanup_recovery_pass(first_generation, Instant::now())
            .unwrap()
            .expect("the invalid-policy pass acquires the cleanup lock");
        assert!(invalid_report.config_error.is_some());
        assert!(!invalid_completed);
        assert!(worktree.is_dir());
        assert_eq!(
            broker
                .artifact_sweep_meta_get(AUTO_CHECKOUT_CLEANUP_COMPLETED_KEY)
                .unwrap()
                .as_deref(),
            Some("0"),
            "an invalid cleanup policy leaves its request pending"
        );

        std::fs::write(&cleanup_config, "[cleanup]\nauto_remove = false\n").unwrap();
        let (disabled_report, disabled_completed) = broker
            .auto_checkout_cleanup_recovery_pass(
                first_generation,
                Instant::now() + Duration::from_secs(60),
            )
            .unwrap()
            .expect("the disabled-policy pass acquires the cleanup lock");
        assert!(!disabled_report.enabled);
        assert_eq!(disabled_report.deferred, 0);
        assert!(disabled_completed);
        assert!(worktree.is_dir(), "disabled policy keeps the checkout");
        broker
            .persist_auto_checkout_cleanup_request(
                ArtifactSweepScope::Drain,
                &crate::auto_cleanup::AutoCleanupReport {
                    enabled: false,
                    deferred: 1,
                    ..crate::auto_cleanup::AutoCleanupReport::default()
                },
            )
            .unwrap();
        assert_eq!(
            broker
                .artifact_sweep_meta_get(AUTO_CHECKOUT_CLEANUP_REQUESTED_KEY)
                .unwrap()
                .as_deref(),
            Some(first_generation.to_string().as_str()),
            "disabled cleanup cannot enqueue another generation"
        );

        std::fs::write(&cleanup_config, "[cleanup]\nauto_remove = true\n").unwrap();
        broker
            .persist_auto_checkout_cleanup_request(ArtifactSweepScope::Inline, &deferred)
            .unwrap();
        let generation = broker
            .artifact_sweep_meta_get(AUTO_CHECKOUT_CLEANUP_REQUESTED_KEY)
            .unwrap()
            .unwrap()
            .parse::<i64>()
            .unwrap();
        assert!(generation > first_generation);
        broker
            .run_auto_checkout_cleanup_recovery_worker_loop(
                generation,
                Some(ARTIFACT_SWEEP_WORKER_MAX_PASSES),
                Some(Duration::from_secs(60)),
                |broker, generation, pass_budget| {
                    let deadline = Instant::now()
                        + pass_budget.unwrap_or(AUTO_CHECKOUT_CLEANUP_WORKER_PASS_BUDGET);
                    broker.auto_checkout_cleanup_recovery_pass(generation, deadline)
                },
            )
            .unwrap();

        assert!(
            !worktree.exists(),
            "the worker removes the eligible checkout through the existing proof path"
        );
        assert_eq!(
            broker.store().session(session.id).unwrap().cleanup_state,
            crate::SessionCleanupState::Cleaned
        );
        assert_eq!(
            broker
                .artifact_sweep_meta_get(AUTO_CHECKOUT_CLEANUP_COMPLETED_KEY)
                .unwrap()
                .as_deref(),
            Some(generation.to_string().as_str()),
            "the exact cleanup request is completed after removal"
        );
        assert_eq!(
            std::fs::read(&journal_path).unwrap(),
            journal_before,
            "whole-checkout cleanup does not resume or rewrite an operator GC journal"
        );
    }

    #[test]
    fn positive_partial_worker_progress_is_capped_and_later_retry_completes() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        git(root, &["init", "-q", "-b", "main"]);
        std::fs::write(root.join("README.md"), "fixture\n").unwrap();
        git(root, &["add", "README.md"]);
        git(root, &["commit", "-qm", "fixture"]);
        std::fs::create_dir_all(root.join(".aethyme")).unwrap();
        let storage = crate::test_storage::TestStorage::new();
        let mut broker = storage.open(root).unwrap();
        broker
            .artifact_sweep_meta_set(ARTIFACT_SWEEP_RECOVERY_REQUESTED_KEY, "7")
            .unwrap();
        broker
            .artifact_sweep_meta_set(ARTIFACT_SWEEP_RECOVERY_COMPLETED_KEY, "3")
            .unwrap();
        let policy = load_retention_policy(root).unwrap();
        let mut passes = 0;

        broker
            .run_artifact_sweep_recovery_worker_loop(
                &policy,
                7,
                Some(2),
                None,
                |_broker, _policy, _remaining| {
                    passes += 1;
                    Ok((
                        ArtifactSweepOutcome {
                            directories_reclaimed: 1,
                            entries_reclaimed: 1,
                            complete: false,
                            auto_cleanup: None,
                            lap_exhausted: false,
                            ..ArtifactSweepOutcome::no_work(false, None)
                        },
                        1,
                    ))
                },
            )
            .unwrap();
        assert_eq!(passes, 2, "positive progress cannot bypass the pass cap");
        assert_eq!(
            broker
                .artifact_sweep_meta_get(ARTIFACT_SWEEP_RECOVERY_COMPLETED_KEY)
                .unwrap()
                .as_deref(),
            Some("3"),
            "partial work must not advance the completed request generation"
        );
        assert_eq!(
            broker
                .artifact_sweep_meta_get(ARTIFACT_SWEEP_RECOVERY_REQUESTED_KEY)
                .unwrap()
                .as_deref(),
            Some("7"),
            "the request remains durable across the bounded worker exit"
        );
        assert!(test_worker_retry_pending(&mut broker, now_ms()).unwrap());
        assert_eq!(
            broker
                .artifact_sweep_meta_get(ARTIFACT_SWEEP_WORKER_STATUS_KEY)
                .unwrap()
                .as_deref(),
            Some("pass_limit passes=2 entries=2")
        );

        broker.persist_artifact_sweep_recovery_request().unwrap();
        let retry_generation = broker
            .artifact_sweep_meta_get(ARTIFACT_SWEEP_RECOVERY_REQUESTED_KEY)
            .unwrap()
            .unwrap();
        broker
            .run_artifact_sweep_recovery_worker_loop(
                &policy,
                retry_generation.parse().unwrap(),
                Some(1),
                None,
                |_broker, _policy, _remaining| {
                    Ok((
                        ArtifactSweepOutcome {
                            directories_reclaimed: 1,
                            entries_reclaimed: 1,
                            complete: true,
                            auto_cleanup: None,
                            lap_exhausted: false,
                            ..ArtifactSweepOutcome::no_work(true, None)
                        },
                        1,
                    ))
                },
            )
            .unwrap();
        assert_eq!(
            broker
                .artifact_sweep_meta_get(ARTIFACT_SWEEP_RECOVERY_COMPLETED_KEY)
                .unwrap()
                .as_deref(),
            Some(retry_generation.as_str()),
            "a later eligible pass completes the retained request"
        );
    }

    #[test]
    fn worker_wall_clock_limit_keeps_request_pending_after_positive_progress() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        git(root, &["init", "-q", "-b", "main"]);
        std::fs::write(root.join("README.md"), "fixture\n").unwrap();
        git(root, &["add", "README.md"]);
        git(root, &["commit", "-qm", "fixture"]);
        std::fs::create_dir_all(root.join(".aethyme")).unwrap();
        let storage = crate::test_storage::TestStorage::new();
        let mut broker = storage.open(root).unwrap();
        broker
            .artifact_sweep_meta_set(ARTIFACT_SWEEP_RECOVERY_REQUESTED_KEY, "7")
            .unwrap();
        broker
            .artifact_sweep_meta_set(ARTIFACT_SWEEP_RECOVERY_COMPLETED_KEY, "3")
            .unwrap();
        broker
            .artifact_sweep_meta_set(ARTIFACT_SWEEP_CURSOR_KEY, "4")
            .unwrap();
        let policy = load_retention_policy(root).unwrap();
        let mut passes = 0;

        broker
            .run_artifact_sweep_recovery_worker_loop(
                &policy,
                7,
                None,
                Some(Duration::from_millis(1)),
                |_broker, _policy, _remaining| {
                    passes += 1;
                    std::thread::sleep(Duration::from_millis(2));
                    Ok((
                        ArtifactSweepOutcome {
                            directories_reclaimed: 0,
                            complete: false,
                            auto_cleanup: None,
                            lap_exhausted: false,
                            ..ArtifactSweepOutcome::no_work(false, None)
                        },
                        1,
                    ))
                },
            )
            .unwrap();

        assert_eq!(
            passes, 1,
            "positive progress cannot exceed the time ceiling"
        );
        assert_eq!(
            broker
                .artifact_sweep_meta_get(ARTIFACT_SWEEP_RECOVERY_REQUESTED_KEY)
                .unwrap()
                .as_deref(),
            Some("7")
        );
        assert_eq!(
            broker
                .artifact_sweep_meta_get(ARTIFACT_SWEEP_RECOVERY_COMPLETED_KEY)
                .unwrap()
                .as_deref(),
            Some("3"),
            "partial work never advances the completed request generation"
        );
        assert_eq!(
            broker
                .artifact_sweep_meta_get(ARTIFACT_SWEEP_CURSOR_KEY)
                .unwrap()
                .as_deref(),
            Some("4"),
            "the timeout preserves the cursor for a later worker"
        );
        assert_eq!(
            broker
                .artifact_sweep_meta_get(ARTIFACT_SWEEP_WORKER_STATUS_KEY)
                .unwrap()
                .as_deref(),
            Some("time_limit passes=1 entries=1")
        );
        assert!(test_worker_retry_pending(&mut broker, now_ms()).unwrap());
    }

    fn detached_fixture_store(root: &Path) -> crate::BrokerStore {
        crate::BrokerStore::open(&root.join(".aethyme/broker.db")).unwrap()
    }

    fn detached_fixture_namespace(root: &Path) -> String {
        let store = detached_fixture_store(root);
        let registry = store
            .meta_get("gc.artifact_sweep.v2.context_registry")
            .unwrap()
            .expect("the setup child registers its captured context");
        let namespaces: Vec<String> = serde_json::from_str(&registry).unwrap();
        assert_eq!(namespaces.len(), 1);
        namespaces[0].clone()
    }

    #[test]
    fn continuation_hands_off_only_to_a_strictly_newer_installed_pair() {
        let running = (
            PathBuf::from("/m/v1/aethyme"),
            PathBuf::from("/m/v1/engine"),
        );
        let installed = (
            PathBuf::from("/m/v2/aethyme"),
            PathBuf::from("/m/v2/engine"),
        );
        let banner = |text: &'static str| move |_: &Path| Some(text.to_string());
        let pick = |running_version, probe: &dyn Fn(&Path) -> Option<String>| {
            newer_installed_pair(running.clone(), installed.clone(), running_version, probe)
        };
        assert_eq!(
            pick("0.8.189", &banner("aethyme 0.8.190 build_date=x")),
            installed
        );
        assert_eq!(pick("0.8.190", &banner("aethyme 0.8.190")), running);
        assert_eq!(pick("0.8.190", &banner("aethyme 0.8.189")), running);
        assert_eq!(pick("0.8.189", &|_: &Path| None), running);
        assert_eq!(pick("0.8.189", &banner("garbage")), running);
    }

    #[test]
    fn test_harness_executable_is_never_selected_as_the_detached_runtime() {
        assert!(
            artifact_worker_binaries().is_none(),
            "Cargo test executables must never be launched as installed workers"
        );
    }

    fn detached_fixture_marker(root: &Path, name: &str) -> PathBuf {
        root.join(".aethyme/test-worker").join(name)
    }

    fn wait_for_fixture_marker(path: &Path, timeout: Duration) -> bool {
        let deadline = Instant::now() + timeout;
        while Instant::now() < deadline {
            if path.is_file() {
                return true;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        path.is_file()
    }

    #[cfg(unix)]
    fn fixture_process_is_alive(pid: u32) -> bool {
        // SAFETY: signal 0 only probes whether the supplied process exists.
        let result = unsafe { libc::kill(pid as libc::pid_t, 0) };
        result == 0 || std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
    }

    fn git(repo: &Path, args: &[&str]) {
        let status = std::process::Command::new("git")
            .args(args)
            .current_dir(repo)
            .env("GIT_AUTHOR_NAME", "t")
            .env("GIT_AUTHOR_EMAIL", "t@t")
            .env("GIT_COMMITTER_NAME", "t")
            .env("GIT_COMMITTER_EMAIL", "t@t")
            .status()
            .unwrap();
        assert!(status.success(), "git {args:?}");
    }

    #[test]
    fn blocker_summary_keeps_exact_reason_counts_before_example_cap() {
        let blocked = (0..40)
            .map(|index| BlockedInterruptedPath {
                path: Some(format!("/worktree/cache-{index}")),
                reason: if index < 23 {
                    "removal_unavailable"
                } else {
                    "queue_update_unavailable"
                },
            })
            .collect::<Vec<_>>();

        let summary = summarize_artifact_sweep_blockers(&blocked);

        assert_eq!(summary.total, 40);
        assert_eq!(summary.by_reason.get("removal_unavailable"), Some(&23));
        assert_eq!(summary.by_reason.get("queue_update_unavailable"), Some(&17));
        assert_eq!(
            summary.examples.len(),
            ARTIFACT_SWEEP_BLOCKED_DIAGNOSTICS_MAX - 1
        );
        assert_eq!(summary.omitted_examples, 9);
    }

    #[test]
    fn last_artifact_sweep_report_survives_broker_reopen() {
        let root = tempfile::tempdir().unwrap();
        git(root.path(), &["init", "-q", "-b", "main"]);
        std::fs::write(root.path().join("README.md"), "fixture\n").unwrap();
        git(root.path(), &["add", "README.md"]);
        git(root.path(), &["commit", "-qm", "init"]);
        std::fs::create_dir_all(root.path().join(".aethyme")).unwrap();
        std::fs::write(
            root.path().join(".aethyme/broker.toml"),
            "[retention]\nartifact_sweep_budget_ms = 0\n",
        )
        .unwrap();

        let storage = crate::test_storage::TestStorage::new();
        let mut broker = storage.open(root.path()).unwrap();
        let mut outcome = ArtifactSweepOutcome::no_work(false, None);
        outcome.directories_reclaimed = 2;
        outcome.entries_reclaimed = 7;
        outcome.observed_logical_file_bytes = 4096;
        outcome.preparation_cache_bytes_reclaimed = 512;
        outcome.blockers = ArtifactSweepBlockerSummary {
            total: 1,
            by_reason: BTreeMap::from([("removal_unavailable".into(), 1)]),
            omitted_examples: 0,
            examples: vec![ArtifactSweepBlockerExample {
                path: Some("/worktree/target".into()),
                reason: "removal_unavailable".into(),
            }],
        };
        broker
            .persist_last_artifact_sweep_report(
                1234,
                ArtifactSweepScope::ClosedSession(77),
                &outcome,
            )
            .unwrap();
        drop(broker);

        let mut reopened = storage.open(root.path()).unwrap();
        reopened.artifact_sweep_namespace.take();
        let report = reopened.last_artifact_sweep_report().unwrap().unwrap();
        assert!(reopened.artifact_sweep_namespace.get().is_none());
        assert_eq!(report.at_ms, 1234);
        assert_eq!(report.scope, "closed_session:77");
        assert!(!report.complete);
        assert_eq!(report.directories_reclaimed, 2);
        assert_eq!(report.entries_reclaimed, 7);
        assert_eq!(report.observed_logical_file_bytes, 4096);
        assert_eq!(report.preparation_cache_bytes_reclaimed, 512);
        assert_eq!(report.blockers.total, 1);
        assert_eq!(
            report.blockers.by_reason.get("removal_unavailable"),
            Some(&1)
        );

        let namespace = reopened
            .storage_context()
            .artifact_sweep_namespace()
            .unwrap();
        let key = scoped_artifact_sweep_key(&namespace, ARTIFACT_SWEEP_LAST_REPORT_KEY);
        reopened.store().meta_set(&key, "{").unwrap();
        assert!(reopened.last_artifact_sweep_report().is_err());
    }

    #[test]
    fn last_artifact_sweep_report_write_failure_is_advisory() {
        let root = tempfile::tempdir().unwrap();
        git(root.path(), &["init", "-q", "-b", "main"]);
        std::fs::write(root.path().join("README.md"), "fixture\n").unwrap();
        git(root.path(), &["add", "README.md"]);
        git(root.path(), &["commit", "-qm", "init"]);
        std::fs::create_dir_all(root.path().join(".aethyme")).unwrap();

        let storage = crate::test_storage::TestStorage::new();
        let mut broker = storage.open(root.path()).unwrap();
        let namespace = broker.storage_context().artifact_sweep_namespace().unwrap();
        let key = scoped_artifact_sweep_key(&namespace, ARTIFACT_SWEEP_LAST_REPORT_KEY);
        let quoted_key = key.replace('\'', "''");
        broker
            .store()
            .connection()
            .execute("DELETE FROM meta WHERE key = ?1", [&key])
            .unwrap();
        broker
            .store()
            .connection()
            .execute_batch(&format!(
                "CREATE TRIGGER reject_last_sweep_report BEFORE INSERT ON meta \
                 WHEN NEW.key = '{quoted_key}' BEGIN \
                 SELECT RAISE(ABORT, 'injected last-report write failure'); END;"
            ))
            .unwrap();

        let outcome = ArtifactSweepOutcome::no_work(false, None);
        assert!(!broker.record_last_artifact_sweep_report(
            1234,
            ArtifactSweepScope::Inline,
            &outcome,
        ));
        assert_eq!(broker.last_artifact_sweep_report().unwrap(), None);
    }

    #[cfg(unix)]
    fn age_open_session_for_retirement(
        broker: &mut crate::Broker,
        session_id: i64,
        worktree_path: &Path,
    ) {
        let missing_worktree =
            worktree_path.with_file_name(format!("missing-retirement-worktree-{session_id}"));
        let old = now_ms().saturating_sub(80 * 60 * 60 * 1_000);
        let connection = rusqlite::Connection::open(broker.store().db_path()).unwrap();
        connection
            .execute(
                "UPDATE sessions SET created_at = ?1, updated_at = ?1,
                 last_activity_at = ?1, worktree_path = ?2 WHERE id = ?3",
                rusqlite::params![old, missing_worktree.to_string_lossy().as_ref(), session_id],
            )
            .unwrap();
    }

    #[test]
    fn bounded_file_hash_stops_after_a_partial_gate_log_read() {
        let started = Instant::now();
        let deadline = started + Duration::from_secs(1);
        let content = vec![b'x'; GC_FILE_READ_CHUNK_BYTES * 3];
        let mut reader = std::io::Cursor::new(content.clone());
        let mut clock_calls = 0;
        let result = sha256_reader_until_with_clock(&mut reader, Some(deadline), || {
            clock_calls += 1;
            if clock_calls == 1 { started } else { deadline }
        })
        .unwrap();

        assert!(
            result.is_none(),
            "a partial digest is not a file fingerprint"
        );
        assert_eq!(
            reader.position(),
            GC_FILE_READ_CHUNK_BYTES as u64,
            "the reader stops before consuming a second chunk"
        );

        let mut retry = std::io::Cursor::new(content.clone());
        let result = sha256_reader_until_with_clock(
            &mut retry,
            Some(Instant::now() + Duration::from_secs(5)),
            Instant::now,
        )
        .unwrap()
        .expect("a fresh positive pass completes after the partial pass");
        assert_eq!(result.0, sha256(&content));
        assert_eq!(result.1, content.len() as u64);
    }

    #[test]
    fn bounded_metrics_read_stops_before_returning_partial_contents() {
        let started = Instant::now();
        let deadline = started + Duration::from_secs(1);
        let content = vec![b'x'; GC_FILE_READ_CHUNK_BYTES * 3];
        let mut reader = std::io::Cursor::new(content.clone());
        let mut clock_calls = 0;
        let result = read_all_until_with_clock(&mut reader, Some(deadline), || {
            clock_calls += 1;
            if clock_calls == 1 { started } else { deadline }
        })
        .unwrap();

        assert!(
            result.is_none(),
            "partial metrics cannot produce a rewrite plan"
        );
        assert_eq!(reader.position(), GC_FILE_READ_CHUNK_BYTES as u64);

        let mut retry = std::io::Cursor::new(content.clone());
        let complete = read_all_until_with_clock(
            &mut retry,
            Some(Instant::now() + Duration::from_secs(5)),
            Instant::now,
        )
        .unwrap()
        .expect("a fresh positive pass completes after the partial pass");
        assert_eq!(complete, content);
    }

    #[test]
    fn leading_metric_row_timestamp_reads_only_the_brokers_row_shape() {
        assert_eq!(
            leading_metric_row_timestamp(b"{\"ts\":42,\"a\":1}\n"),
            Some(42)
        );
        assert_eq!(leading_metric_row_timestamp(b"{\"ts\":42}\n"), Some(42));
        assert_eq!(
            leading_metric_row_timestamp(b"{\"ts\":-7,\"a\":1}"),
            Some(-7)
        );
        assert_eq!(leading_metric_row_timestamp(b"{\"ts\":0}"), Some(0));
        for other in [
            &b"{\"ts\": 42}"[..],
            b"{ \"ts\":42}",
            b"{\"a\":1,\"ts\":42}",
            b"{\"ts\":4.2}",
            b"{\"ts\":4e2}",
            b"{\"ts\":042}",
            b"{\"ts\":42",
            b"{\"ts\":\"42\"}",
            b"{\"ts\":-}",
            b"{\"ts\":99999999999999999999}",
            // `Value` reads `-0` as a float, which `as_i64` does not read.
            b"{\"ts\":-0}",
            b"{\"ts\":-0,\"a\":1}",
            b"not-json",
        ] {
            assert_eq!(leading_metric_row_timestamp(other), None, "{other:?}");
        }
    }

    /// Lines the validating walk must judge exactly as a `Value` parse does.
    fn metric_row_corpus() -> Vec<Vec<u8>> {
        let mut corpus: Vec<Vec<u8>> = [
            // Well-formed broker rows.
            &b"{\"ts\":1,\"command\":\"gc\",\"n\":{\"x\":[1,2]}}\n"[..],
            b"{\"ts\":5000,\"command\":\"gc\"}\n",
            b"{\"ts\":1}",
            // Invalid UTF-8 in a value, a key, and a nested string.
            b"{\"ts\":1,\"a\":\"\xff\"}\n",
            b"{\"ts\":1,\"\xff\":1}\n",
            b"{\"ts\":1,\"a\":[{\"b\":\"\xc3\x28\"}]}\n",
            b"{\"ts\":5000,\"a\":\"\xed\xa0\x80\"}\n",
            // Valid non-ASCII text.
            "{\"ts\":1,\"a\":\"\u{e9}\u{1f600}\"}\n".as_bytes(),
            // Surrogate escapes: lone leading, lone trailing, unpaired, in a
            // key, and a valid pair.
            b"{\"ts\":1,\"a\":\"\\ud800\"}\n",
            b"{\"ts\":1,\"a\":\"\\udc00\"}\n",
            b"{\"ts\":1,\"a\":\"\\ud800\\u0041\"}\n",
            b"{\"ts\":1,\"a\":\"\\ud800x\"}\n",
            b"{\"ts\":1,\"\\ud800\":1}\n",
            b"{\"ts\":1,\"a\":[\"\\udfff\"]}\n",
            b"{\"ts\":1,\"a\":\"\\ud83d\\ude00\"}\n",
            // Other escapes.
            b"{\"ts\":1,\"a\":\"\\n\\t\\\"\\\\\\/\\b\\f\\r\"}\n",
            b"{\"ts\":1,\"a\":\"\\x\"}\n",
            b"{\"ts\":1,\"a\":\"\\u12\"}\n",
            b"{\"ts\":1,\"a\":\"\x01\"}\n",
            // Out-of-range and underflowing numbers.
            b"{\"ts\":1,\"a\":1e400}\n",
            b"{\"ts\":1,\"a\":-1e400}\n",
            b"{\"ts\":1,\"a\":[1e309]}\n",
            b"{\"ts\":1e400}\n",
            b"{\"ts\":1,\"a\":1e-400}\n",
            b"{\"ts\":1,\"a\":1.7976931348623157e308}\n",
            b"{\"ts\":1,\"a\":01}\n",
            b"{\"ts\":1,\"a\":1.}\n",
            b"{\"ts\":1,\"a\":-}\n",
            // Duplicate `ts`: `Value` keeps the last.
            b"{\"ts\":1,\"ts\":5000}\n",
            b"{\"ts\":5000,\"ts\":1}\n",
            b"{\"ts\":1,\"ts\":\"x\"}\n",
            b"{\"ts\":1,\"ts\":1.5}\n",
            b"{\"ts\":1,\"a\":2,\"ts\":3,\"b\":4}\n",
            // Negative zero and other floats.
            b"{\"ts\":-0}\n",
            b"{\"ts\":-0,\"a\":1}\n",
            b"{\"ts\":-0.0}\n",
            b"{\"ts\":0}\n",
            b"{\"ts\":1.0}\n",
            b"{\"ts\":1e2}\n",
            b"{\"ts\":-1}\n",
            // The edges of `i64` and `u64`.
            b"{\"ts\":-9223372036854775808}\n",
            b"{\"ts\":-9223372036854775809}\n",
            b"{\"ts\":9223372036854775807}\n",
            b"{\"ts\":9223372036854775808}\n",
            b"{\"ts\":18446744073709551615}\n",
            b"{\"ts\":18446744073709551616}\n",
            // `ts` keys that are not top-level.
            b"{\"a\":{\"ts\":1}}\n",
            b"{\"a\":[{\"ts\":1}],\"ts\":7}\n",
            b"{\"ts\":{\"ts\":1}}\n",
            b"{\"ts\":[1]}\n",
            b"[{\"ts\":1}]\n",
            b"{\"ts\":1,\"a\":{\"ts\":5000}}\n",
            // Keys spelled with escapes decode to `ts`.
            b"{\"t\\u0073\":1}\n",
            b"{\"\\u0074s\":1,\"a\":2}\n",
            b"{\"ts\":5000,\"t\\u0073\":1}\n",
            b"{\"t\\u0073\":5000,\"ts\":1}\n",
            b"{\"ts \":1}\n",
            b"{\"TS\":1}\n",
            // Whitespace, CRLF and trailing characters.
            b"{\"ts\":1}\r\n",
            b" {\"ts\":1} \n",
            b"{\r\n\"ts\"\t:\n1}\n",
            b"{\"ts\":1}\n\n",
            b"{\"ts\":1}x\n",
            b"{\"ts\":1}{\"ts\":2}\n",
            b"{\"ts\":1}\x0b\n",
            // Other malformed or timestamp-free lines.
            b"{\"ts\":1,}\n",
            b"{\"ts\":1,\"a\":[1,]}\n",
            b"{\"ts\":1,\"a\":[1\n",
            b"{\"ts\":1\n",
            b"{\"ts\":true}\n",
            b"{\"ts\":null}\n",
            b"{\"ts\":\"1\"}\n",
            b"{\"a\":tru}\n",
            b"{}\n",
            b"null\n",
            b"1\n",
            b"\"ts\"\n",
            b"\n",
            b"",
            b"not-json\n",
        ]
        .iter()
        .map(|line| line.to_vec())
        .collect();
        // Around `serde_json`'s nesting limit, in a value and in `ts` itself.
        for depth in [1_usize, 126, 127, 128, 129, 200] {
            let nested = format!("{}{}", "[".repeat(depth), "]".repeat(depth));
            corpus.push(format!("{{\"ts\":1,\"a\":{nested}}}\n").into_bytes());
            corpus.push(format!("{{\"ts\":{nested}}}\n").into_bytes());
            let objects = format!("{}1{}", "{\"ts\":".repeat(depth), "}".repeat(depth));
            corpus.push(format!("{objects}\n").into_bytes());
        }
        corpus
    }

    #[test]
    fn validated_metric_row_timestamp_equals_the_full_parse_on_every_input() {
        for line in metric_row_corpus() {
            assert_eq!(
                validated_metric_row_timestamp(&line),
                metric_row_timestamp(&line),
                "{}",
                String::from_utf8_lossy(&line)
            );
        }
        // Spot checks of what the full parse reads, so the corpus cannot
        // agree on a wrong answer unnoticed.
        for (line, expected) in [
            (&b"{\"ts\":1,\"ts\":5000}"[..], Some(5000)),
            (b"{\"ts\":5000,\"ts\":1}", Some(1)),
            (b"{\"t\\u0073\":1}", Some(1)),
            (b"{\"ts\":-0}", None),
            (b"{\"ts\":-9223372036854775808}", Some(i64::MIN)),
            (b"{\"ts\":9223372036854775808}", None),
            (b"{\"ts\":1,\"a\":\"\\ud800\"}", None),
            (b"{\"ts\":1,\"a\":\"\xff\"}", None),
            (b"{\"ts\":1,\"a\":1e400}", None),
            (b"{\"a\":{\"ts\":1}}", None),
            (b"{\"ts\":1}\r\n", Some(1)),
        ] {
            assert_eq!(metric_row_timestamp(line), expected, "{line:?}");
        }
    }

    #[test]
    fn metric_row_verdict_never_removes_a_line_the_full_parse_keeps() {
        for line in metric_row_corpus() {
            let full = metric_row_timestamp(&line);
            for cutoff in [i64::MIN, -1, 0, 1, 2, 7, 1_000, 5_000, 5_001, i64::MAX] {
                let (removed, timestamp) = metric_row_verdict(&line, cutoff);
                let shown = String::from_utf8_lossy(&line);
                if removed {
                    assert!(
                        full.is_some_and(|full| full < cutoff),
                        "removed a line the full parse keeps at {cutoff}: {shown}"
                    );
                }
                match leading_metric_row_timestamp(&line) {
                    // Kept early, reporting its leading `ts`.
                    Some(leading) if leading >= cutoff => {
                        assert_eq!((removed, timestamp), (false, Some(leading)), "{shown}");
                    }
                    // Otherwise the verdict is the full parse's.
                    _ => assert_eq!(
                        (removed, timestamp),
                        (full.is_some_and(|full| full < cutoff), full),
                        "at {cutoff}: {shown}"
                    ),
                }
            }
        }
    }

    #[test]
    fn metric_row_verdict_keeps_damaged_rows_and_reports_kept_early_ones_by_their_leading_ts() {
        // Expired and well-formed: removed.
        assert_eq!(
            metric_row_verdict(b"{\"ts\":1,\"a\":[1]}\n", 2),
            (true, Some(1))
        );
        // Expired by its leading ts but damaged later: kept, as malformed.
        assert_eq!(
            metric_row_verdict(b"{\"ts\":1,\"a\":[1\n", 2),
            (false, None)
        );
        assert_eq!(
            metric_row_verdict(b"{\"ts\":1,\"a\":\"\\ud800\"}\n", 2),
            (false, None)
        );
        // Expired by its leading ts, but a later duplicate is recent: kept.
        assert_eq!(
            metric_row_verdict(b"{\"ts\":1,\"ts\":5000}\n", 2),
            (false, Some(5000))
        );
        // Inside retention by its leading ts: kept without being read
        // further, so damage after it is not reported as malformed, and the
        // leading ts (not the full parse's `None` or later duplicate) is the
        // one reported. Neither changes what is kept.
        assert_eq!(
            metric_row_verdict(b"{\"ts\":3,\"a\":[1\n", 2),
            (false, Some(3))
        );
        assert_eq!(
            metric_row_verdict(b"{\"ts\":3,\"ts\":1}\n", 2),
            (false, Some(3))
        );
        // Other shapes take the validating walk.
        assert_eq!(
            metric_row_verdict(b"{\"a\":1,\"ts\":1}\n", 2),
            (true, Some(1))
        );
        assert_eq!(metric_row_verdict(b"{ \"ts\": 3 }\n", 2), (false, Some(3)));
        assert_eq!(metric_row_verdict(b"{\"ts\":1.5}\n", 2), (false, None));
        assert_eq!(metric_row_verdict(b"{\"ts\":-0}\n", 2), (false, None));
        assert_eq!(metric_row_verdict(b"{}\n", 2), (false, None));
        assert_eq!(metric_row_verdict(b"not-json\n", 2), (false, None));
    }

    #[test]
    fn metric_row_verdict_matches_the_full_parse_on_well_formed_rows() {
        let cutoff = 1_000;
        for ts in [i64::MIN, -5_i64, 0, 999, 1_000, 1_001, i64::MAX] {
            let row = format!("{{\"ts\":{ts},\"command\":\"gc\",\"n\":{{\"x\":[1,2]}}}}\n");
            let full = metric_row_timestamp(row.as_bytes());
            let expected = (full.is_some_and(|value| value < cutoff), full);
            assert_eq!(
                metric_row_verdict(row.as_bytes(), cutoff),
                expected,
                "{row}"
            );
        }
    }

    #[test]
    fn full_metrics_rewrite_preserves_per_malformed_line_blockers_and_output() {
        let tmp = tempfile::tempdir().unwrap();
        let directory = tmp.path().join(".aethyme/logs");
        std::fs::create_dir_all(&directory).unwrap();
        let path = directory.join("command-metrics.jsonl");
        let before = b"{\"ts\":1}\nnot-json\n{\"ts\":3}\n{}\n";
        let after = b"not-json\n{\"ts\":3}\n{}\n";
        std::fs::write(&path, before).unwrap();
        let mut blockers = Vec::new();

        let MetricsRewrite::Complete(Some(candidate)) =
            metrics_rewrite(tmp.path(), 2, &mut blockers, None).unwrap()
        else {
            panic!("old metrics should yield a complete rewrite candidate");
        };

        let expected_after_sha256 = sha256(after);
        assert_eq!(candidate.before_sha256, sha256(before));
        assert_eq!(
            candidate.after_sha256.as_deref(),
            Some(expected_after_sha256.as_str())
        );
        assert_eq!(retained_metric_bytes(before, 2), after);
        assert_eq!(
            blockers
                .iter()
                .filter(|blocker| blocker.kind == "command_metric_line")
                .count(),
            2,
            "full GC retains its historical per-line blocker count"
        );
    }

    #[test]
    fn gc_age_anchor_stabilizes_near_cutoff_metrics_and_is_in_the_plan_digest() {
        let days = 30;
        let day_start = 40 * MILLIS_PER_DAY;
        let evaluated_first = day_start + MILLIS_PER_DAY / 4;
        let evaluated_later = day_start + 3 * MILLIS_PER_DAY / 4;
        let age_anchor_ms = utc_day_floor_ms(evaluated_first);
        assert_eq!(utc_day_floor_ms(evaluated_later), age_anchor_ms);
        assert_ne!(cutoff(evaluated_first, days), cutoff(evaluated_later, days));

        let stable_cutoff = cutoff(age_anchor_ms, days);
        let within_day = stable_cutoff + MILLIS_PER_DAY / 2;
        let boundary_line = format!("{{\"ts\":{stable_cutoff},\"command\":\"boundary\"}}\n");
        let within_day_line = format!("{{\"ts\":{within_day},\"command\":\"within-day\"}}\n");
        let old_line = format!("{{\"ts\":{},\"command\":\"old\"}}\n", stable_cutoff - 1);
        let before = format!("{old_line}{within_day_line}{boundary_line}").into_bytes();

        let legacy_first = retained_metric_bytes(&before, cutoff(evaluated_first, days));
        let legacy_later = retained_metric_bytes(&before, cutoff(evaluated_later, days));
        assert_ne!(
            legacy_first, legacy_later,
            "the exact-time cutoff moves within the day"
        );

        let retained_first = retained_metric_bytes(&before, stable_cutoff);
        let retained_later =
            retained_metric_bytes(&before, cutoff(utc_day_floor_ms(evaluated_later), days));
        assert_eq!(retained_first, retained_later);
        assert_eq!(
            retained_first,
            format!("{within_day_line}{boundary_line}").as_bytes()
        );

        let next_day_anchor = age_anchor_ms + MILLIS_PER_DAY;
        let retained_next_day = retained_metric_bytes(&before, cutoff(next_day_anchor, days));
        assert!(
            retained_next_day.is_empty(),
            "the boundary row ages out only after the UTC-day cutoff advances"
        );

        let metric_candidate = |after: &[u8]| GcFileCandidate {
            path: ".aethyme/logs/command-metrics.jsonl".into(),
            action: GcFileAction::Rewrite,
            before_sha256: sha256(&before),
            after_sha256: Some(sha256(after)),
            bytes_before: before.len() as u64,
            bytes_after: after.len() as u64,
            source_row_ids: Vec::new(),
        };
        let make_plan = |evaluated_at: i64, anchor: i64, after: &[u8]| -> GcPlan {
            serde_json::from_value(serde_json::json!({
                "schema_version": GC_PLAN_SCHEMA_VERSION,
                "digest": "",
                "evaluated_at": evaluated_at,
                "age_anchor_ms": anchor,
                "policy": RetentionPolicy::default(),
                "rows": [],
                "files": [metric_candidate(after)],
                "worktrees": [],
                "artifacts": [],
                "orphans": [],
                "blockers": [],
                "estimated_reclaimable_bytes": 0,
                "estimated_retained_bytes": 0,
                "estimated_blocked_bytes": 0
            }))
            .unwrap()
        };
        let mut first_plan = make_plan(evaluated_first, age_anchor_ms, &retained_first);
        first_plan.finish_digest().unwrap();
        let mut later_plan = make_plan(evaluated_later, age_anchor_ms, &retained_later);
        later_plan.finish_digest().unwrap();
        assert_eq!(first_plan.digest, later_plan.digest);

        let mut changed_anchor = first_plan.clone();
        changed_anchor.age_anchor_ms = Some(next_day_anchor);
        changed_anchor.finish_digest().unwrap();
        assert_ne!(first_plan.digest, changed_anchor.digest);

        let mut next_day_plan = make_plan(evaluated_later, next_day_anchor, &retained_next_day);
        next_day_plan.finish_digest().unwrap();
        assert_ne!(first_plan.digest, next_day_plan.digest);
    }

    #[cfg(unix)]
    #[test]
    fn bounded_file_open_refuses_a_fifo_without_waiting_for_a_writer() {
        use std::os::unix::ffi::OsStrExt;

        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("gate.log");
        let encoded = std::ffi::CString::new(path.as_os_str().as_bytes()).unwrap();
        // SAFETY: `encoded` is a NUL-terminated path into this live TempDir.
        assert_eq!(unsafe { libc::mkfifo(encoded.as_ptr(), 0o600) }, 0);

        let started = Instant::now();
        let result = open_regular_file_nonblocking(&path);

        assert!(result.is_err(), "a FIFO is not a regular gate log");
        assert!(
            started.elapsed() < Duration::from_secs(1),
            "nonblocking open must not wait for a FIFO writer"
        );
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn an_expired_retention_deadline_marks_unknown_without_partial_candidates() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        git(&root, &["init", "-q", "-b", "main"]);
        std::fs::write(root.join("README.md"), "fixture\n").unwrap();
        git(&root, &["add", "README.md"]);
        git(&root, &["commit", "-qm", "fixture"]);
        std::fs::create_dir_all(root.join(".aethyme")).unwrap();

        let storage = crate::test_storage::TestStorage::new();
        let mut broker = storage.open(&root).unwrap();
        let plan = broker
            .gc_plan_scanned_until(
                crate::SizeScan::Recorded,
                false,
                Some(Instant::now() - Duration::from_millis(1)),
            )
            .unwrap();

        for expected in ["closed_sessions", "gc_rows", "gate_cache_inventory"] {
            assert!(
                plan.deferred_checks.iter().any(|check| check == expected),
                "expired inventory must report {expected} as deferred: {:?}",
                plan.deferred_checks
            );
        }
        assert_eq!(plan.budget_verdict, crate::BudgetVerdict::Unknown);
        assert!(!plan.clears_retained_bytes_budget);
        assert!(plan.rows.is_empty());
        assert!(plan.files.is_empty());
        assert!(plan.gate_caches.is_empty());
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn expired_measured_gc_plan_has_no_apply_digest() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        git(&root, &["init", "-q", "-b", "main"]);
        std::fs::write(root.join("README.md"), "fixture\n").unwrap();
        git(&root, &["add", "README.md"]);
        git(&root, &["commit", "-qm", "fixture"]);
        std::fs::create_dir_all(root.join(".aethyme")).unwrap();

        let storage = crate::test_storage::TestStorage::new();
        let mut broker = storage.open(&root).unwrap();
        let plan = broker
            .gc_plan_scanned_until(
                crate::SizeScan::Measure,
                false,
                Some(Instant::now() - Duration::from_millis(1)),
            )
            .unwrap();

        assert!(plan.digest.is_empty());
        assert!(
            plan.deferred_checks
                .iter()
                .any(|check| check == "plan_deadline")
        );
        assert!(plan.rows.is_empty());
        assert!(plan.files.is_empty());
        assert!(plan.worktrees.is_empty());
        assert!(plan.artifacts.is_empty());
        assert!(plan.orphans.is_empty());
        assert!(plan.gate_caches.is_empty());
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn bounded_artifact_discovery_stops_after_its_entry_budget() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        git(&root, &["init", "-q", "-b", "main"]);
        for index in 0..64 {
            std::fs::write(root.join(format!("fixture-{index}.txt")), "fixture\n").unwrap();
        }
        let checkout = GitRepo::discover(&root).unwrap();

        let (scan, complete) = collect_artifact_scan_until(
            &root,
            &[],
            &checkout,
            Instant::now() + Duration::from_secs(2),
            8,
        );

        assert!(!complete, "exceeding the entry budget is incomplete");
        assert!(scan.classified.is_empty());
        assert!(scan.declined.is_empty());
    }

    #[test]
    fn the_test_discovery_entry_limit_only_lowers_the_cap_of_a_throwaway_repository() {
        let throwaway = tempfile::tempdir().unwrap();
        let entries = |value: &str| {
            artifact_sweep_discovery_entry_budget_from(
                Some(std::ffi::OsStr::new(value)),
                throwaway.path(),
            )
        };
        assert_eq!(entries("0"), 0);
        assert_eq!(entries(" 7 "), 7);
        assert_eq!(
            entries(&(ARTIFACT_SWEEP_DISCOVERY_ENTRY_BUDGET + 1).to_string()),
            ARTIFACT_SWEEP_DISCOVERY_ENTRY_BUDGET,
            "the test limit never raises the production cap"
        );
        assert_eq!(entries("many"), ARTIFACT_SWEEP_DISCOVERY_ENTRY_BUDGET);
        assert_eq!(
            artifact_sweep_discovery_entry_budget_from(None, throwaway.path()),
            ARTIFACT_SWEEP_DISCOVERY_ENTRY_BUDGET
        );

        let checkout = Path::new(env!("CARGO_MANIFEST_DIR"));
        assert!(
            !crate::host_state::path_is_ephemeral(checkout),
            "this test needs a checkout outside the temporary directory"
        );
        assert_eq!(
            artifact_sweep_discovery_entry_budget_from(Some(std::ffi::OsStr::new("0")), checkout),
            ARTIFACT_SWEEP_DISCOVERY_ENTRY_BUDGET,
            "a real checkout keeps the production cap"
        );
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn bounded_artifact_discovery_defers_when_git_ignore_check_fails() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        git(&root, &["init", "-q", "-b", "main"]);
        std::fs::create_dir_all(root.join("unclassified-output")).unwrap();
        let checkout = GitRepo::discover(&root).unwrap();
        std::fs::remove_dir_all(root.join(".git")).unwrap();

        let (scan, complete) = collect_artifact_scan_until(
            &root,
            &[],
            &checkout,
            Instant::now() + Duration::from_secs(2),
            64,
        );

        assert!(
            !complete,
            "a failed check-ignore is an incomplete inventory"
        );
        assert!(scan.classified.is_empty());
        assert!(scan.declined.is_empty());
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn oversized_size_cache_is_deferred_without_overwriting_it() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        git(&root, &["init", "-q", "-b", "main"]);
        std::fs::write(root.join("README.md"), "fixture\n").unwrap();
        git(&root, &["add", "README.md"]);
        git(&root, &["commit", "-qm", "fixture"]);
        let runtime = root.join(".aethyme");
        std::fs::create_dir_all(&runtime).unwrap();
        let cache_path = runtime.join("worktree-sizes.json");
        // The bounded size-cache reader admits at most 8 MiB.
        let original = vec![b'x'; 8 * 1024 * 1024 + 1];
        std::fs::write(&cache_path, &original).unwrap();

        let storage = crate::test_storage::TestStorage::new();
        let mut broker = storage.open(&root).unwrap();
        let plan = broker
            .gc_plan_scanned_until(
                crate::SizeScan::Measure,
                false,
                Some(Instant::now() + Duration::from_secs(5)),
            )
            .unwrap();

        assert!(plan.digest.is_empty());
        assert!(
            plan.deferred_checks
                .iter()
                .any(|check| check == "cleanup_size_records")
        );
        assert_eq!(std::fs::read(cache_path).unwrap(), original);
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn artifact_sweep_preserves_shared_consumers_with_or_without_a_bound_worktree_root() {
        for bound in [false, true] {
            let tmp = tempfile::tempdir().unwrap();
            let root = tmp.path().canonicalize().unwrap();
            git(&root, &["init", "-q", "-b", "main"]);
            std::fs::write(root.join("README.md"), "fixture\n").unwrap();
            git(&root, &["add", "README.md"]);
            git(&root, &["commit", "-qm", "fixture"]);
            let storage = crate::test_storage::TestStorage::new();
            let mut broker = storage.open(&root).unwrap();
            if bound {
                broker
                    .start_worktree("bind only this repository", None)
                    .unwrap();
            }
            let cache_root = broker
                .storage_context()
                .preparation_cache_root()
                .unwrap()
                .unwrap();
            let other_repository = "b".repeat(64);
            let protected = cache_root.join(&other_repository).join("bbbbbbbbbbbb");
            std::fs::create_dir_all(&protected).unwrap();
            std::fs::write(protected.join("payload"), b"live in another repository").unwrap();
            let repository = "a".repeat(64);
            let store = cache_root.join(&repository);
            std::fs::create_dir_all(&store).unwrap();
            std::fs::write(store.join("old-cache"), b"witnessed rotation").unwrap();
            let resource_db_path = broker
                .storage_context()
                .host_resource_db_path
                .clone()
                .unwrap();
            let identity =
                crate::preparation::rotation_debt::DirectoryIdentity::capture(&cache_root).unwrap();
            let debt = crate::preparation::rotation_debt::RotationDebt::new(
                &repository,
                &crate::preparation::rotation_debt::new_transaction_id(),
                identity.clone(),
                crate::preparation::rotation_debt::DirectoryIdentity::capture(&store).unwrap(),
            )
            .unwrap();
            crate::preparation::rotation_journal::publish(
                &resource_db_path,
                &cache_root,
                &identity.encode().unwrap(),
                &repository,
                &crate::preparation::rotation_debt::encode(&debt).unwrap(),
            )
            .unwrap();
            let policy = RetentionPolicy {
                artifact_sweep_budget_ms: 5000,
                ..RetentionPolicy::default()
            };
            let (outcome, entries) = broker
                .sweep_artifacts_autonomously_with_deadlines(
                    &policy,
                    ArtifactSweepScope::Drain,
                    None,
                    None,
                    None,
                    ARTIFACT_SWEEP_DISCOVERY_ENTRY_BUDGET,
                )
                .unwrap();
            assert!(
                !outcome.complete,
                "consumer coverage remains unproven even when bound={bound}"
            );
            assert!(
                entries > 0,
                "independent witnessed recovery must progress when bound={bound}"
            );
            assert!(!store.join("old-cache").exists());
            assert_eq!(
                std::fs::read(protected.join("payload")).unwrap(),
                b"live in another repository"
            );
        }
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    fn closed_artifact_sweep_fixture() -> (
        tempfile::TempDir,
        crate::test_storage::TestStorage,
        Broker,
        PathBuf,
    ) {
        let temporary = tempfile::tempdir().unwrap();
        let root = temporary.path().join("repository");
        std::fs::create_dir_all(&root).unwrap();
        git(&root, &["init", "-q", "-b", "main"]);
        std::fs::write(root.join("README.md"), "fixture\n").unwrap();
        std::fs::write(
            root.join(".gitignore"),
            "/.aethyme/\n/target/\n/ignored-data/\n/ignored-root.txt\n",
        )
        .unwrap();
        git(&root, &["add", "README.md", ".gitignore"]);
        git(&root, &["commit", "-qm", "fixture"]);
        std::fs::create_dir_all(root.join(".aethyme")).unwrap();
        std::fs::write(
            root.join(".aethyme/config.toml"),
            "[cleanup]\nauto_remove = false\nstrict = false\n",
        )
        .unwrap();
        std::fs::write(
            root.join(".aethyme/broker.toml"),
            "[retention]\nclosed_worktrees_days = 1\nclosed_worktree_grace_hours = 0\nauto_cleanup_worktrees_on_finish = false\nartifact_reclaim_days = 0\nartifact_sweep_budget_ms = 0\nartifact_sweep_interval_hours = 1\n",
        )
        .unwrap();

        let storage = crate::test_storage::TestStorage::new();
        let broker = storage.open(&root.canonicalize().unwrap()).unwrap();
        (temporary, storage, broker, root.canonicalize().unwrap())
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    fn closed_artifact_cache(broker: &mut Broker, name: &str) -> (i64, PathBuf, PathBuf) {
        let session = broker.start_worktree(name, None).unwrap();
        let worktree = PathBuf::from(&session.worktree_path);
        broker
            .close_abandoning_unpushed(session.id, "closed artifact sweep fixture")
            .unwrap();
        let alias_snapshot = broker.refresh_cleanup_cohort_aliases(None).unwrap();
        assert!(
            alias_snapshot.is_some_and(|state| {
                state.complete && state.pending_dirty_rows == 0 && state.unresolved_rows == 0
            }),
            "fixture must finish the bounded closed-checkout alias inventory before the sweep"
        );
        let cache = worktree.join("target");
        std::fs::create_dir_all(&cache).unwrap();
        std::fs::write(cache.join("CACHEDIR.TAG"), "Signature: 8a477f597d28d172\n").unwrap();
        std::fs::write(cache.join("payload"), b"fixture cache").unwrap();
        (session.id, worktree, cache)
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    fn enable_closed_artifact_sweep(root: &Path) {
        std::fs::write(
            root.join(".aethyme/broker.toml"),
            "[retention]\nclosed_worktrees_days = 1\nclosed_worktree_grace_hours = 0\nauto_cleanup_worktrees_on_finish = false\nartifact_reclaim_days = 0\nartifact_sweep_budget_ms = 5000\nartifact_sweep_interval_hours = 1\n",
        )
        .unwrap();
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    fn enable_ignored_directory_sweep(root: &Path) {
        std::fs::write(
            root.join(".aethyme/config.toml"),
            "[cleanup]\nauto_remove = false\nstrict = false\nignored_directory_sweep = true\n",
        )
        .unwrap();
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    fn set_closed_worktree_grace(root: &Path, hours: u32) {
        std::fs::write(
            root.join(".aethyme/broker.toml"),
            format!(
                "[retention]\nclosed_worktrees_days = 1\nclosed_worktree_grace_hours = {hours}\nauto_cleanup_worktrees_on_finish = false\nartifact_reclaim_days = 0\nartifact_sweep_budget_ms = 5000\nartifact_sweep_interval_hours = 1\n"
            ),
        )
        .unwrap();
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    fn unknown_ignored_directory(worktree: &Path) -> (PathBuf, PathBuf) {
        let ignored_directory = worktree.join("ignored-data");
        std::fs::create_dir_all(&ignored_directory).unwrap();
        std::fs::write(
            ignored_directory.join("unique-dataset.sqlite"),
            b"opaque ignored payload",
        )
        .unwrap();
        let standalone_ignored_file = worktree.join("ignored-root.txt");
        std::fs::write(&standalone_ignored_file, b"standalone ignored file").unwrap();
        (ignored_directory, standalone_ignored_file)
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    fn managed_test_artifact_producer(
        primary_root: &Path,
        checkout_root: &Path,
        session_id: i64,
        invocation: &str,
    ) -> crate::file_lock::artifact_use::ArtifactUseProducer {
        match crate::file_lock::artifact_use::begin_artifact_use(
            primary_root,
            checkout_root,
            session_id,
            invocation,
        )
        .unwrap()
        {
            crate::file_lock::artifact_use::ArtifactUseAdmission::Admitted(producer) => *producer,
            crate::file_lock::artifact_use::ArtifactUseAdmission::ProtocolUnavailable => {
                panic!("Unix artifact-use admission should be available in this fixture")
            }
        }
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    fn run_closed_artifact_sweep(
        broker: &mut Broker,
        root: &Path,
        session_id: i64,
    ) -> (bool, usize) {
        let policy = load_retention_policy(root).unwrap();
        let (outcome, _) = broker
            .sweep_artifacts_autonomously_with_deadlines(
                &policy,
                ArtifactSweepScope::ClosedSession(session_id),
                None,
                None,
                None,
                ARTIFACT_SWEEP_DISCOVERY_ENTRY_BUDGET,
            )
            .unwrap();
        (outcome.complete, outcome.directories_reclaimed)
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn closed_artifact_sweep_defers_while_managed_producer_is_admitted() {
        let (_temporary, _storage, mut broker, root) = closed_artifact_sweep_fixture();
        let (session_id, worktree, cache) = closed_artifact_cache(&mut broker, "producer busy");
        enable_closed_artifact_sweep(&root);
        let mut producer =
            managed_test_artifact_producer(&root, &worktree, session_id, "gc-test:producer-busy");

        let (complete_while_admitted, removed_while_admitted) =
            run_closed_artifact_sweep(&mut broker, &root, session_id);
        assert!(
            !complete_while_admitted,
            "a contended producer key is incomplete"
        );
        assert_eq!(removed_while_admitted, 0);
        assert!(
            cache.is_dir(),
            "the managed producer's cache remains intact"
        );
        assert!(
            decode_interrupted_paths(
                broker
                    .artifact_sweep_meta_get(ARTIFACT_SWEEP_INTERRUPTED_KEY)
                    .unwrap()
                    .as_deref()
            )
            .unwrap()
            .is_empty(),
            "admission must be acquired before publishing a new removal intent"
        );

        producer.finish_not_started().unwrap();
        drop(producer);
        let (complete_after_settlement, removed_after_settlement) =
            run_closed_artifact_sweep(&mut broker, &root, session_id);
        assert!(complete_after_settlement);
        assert_eq!(removed_after_settlement, 1);
        assert!(!cache.exists());
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn build_output_deferred_by_a_held_gc_lock_is_reclaimed_by_the_next_lap() {
        let (_temporary, _storage, mut broker, root) = closed_artifact_sweep_fixture();
        let (session_id, worktree, cache) = closed_artifact_cache(&mut broker, "deferred by lock");
        // A day of closed-worktree grace, the default; build output has none
        // (`artifact_reclaim_days = 0`), so it must not wait for the grace.
        set_closed_worktree_grace(&root, 24);
        assert!(!broker.artifact_sweep_recovery_requested().unwrap());

        // The detached worker holds the GC lock while finish closes a session.
        let held = GcLock::acquire(&root).unwrap();
        let deferred = broker.reclaim_closed_session_artifacts(session_id).unwrap();
        assert!(!deferred.complete, "a skipped reclaim is not complete");
        assert_eq!(deferred.directories_reclaimed, 0);
        assert!(cache.is_dir());
        assert!(
            broker.artifact_sweep_recovery_requested().unwrap(),
            "the deferred reclaim leaves a durable request for another lap"
        );
        assert!(
            !test_worker_retry_pending(&mut broker, now_ms()).unwrap(),
            "the next open may admit a worker for it at once"
        );
        drop(held);

        let generation = broker
            .artifact_sweep_meta_get(ARTIFACT_SWEEP_RECOVERY_REQUESTED_KEY)
            .unwrap()
            .and_then(|value| value.parse::<i64>().ok())
            .unwrap();
        let policy = load_retention_policy(&root).unwrap();
        broker
            .run_artifact_sweep_recovery_worker_loop(
                &policy,
                generation,
                Some(1),
                None,
                |broker, policy, _remaining| {
                    broker.sweep_artifacts_autonomously_with_test_deadlines(
                        policy,
                        ArtifactSweepScope::AutomaticContinuation,
                        Instant::now() + Duration::from_secs(30),
                        Instant::now() + Duration::from_secs(30),
                    )
                },
            )
            .unwrap();
        assert!(
            !cache.exists(),
            "the next lap reclaims the closed session's build output"
        );
        assert!(
            worktree.join("README.md").is_file(),
            "the checkout itself still waits for its closed-worktree grace"
        );
        assert!(GitRepo::discover(&worktree).is_ok());
    }

    #[test]
    fn worker_laps_again_for_a_request_that_arrived_during_its_lap() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        git(root, &["init", "-q", "-b", "main"]);
        std::fs::write(root.join("README.md"), "fixture\n").unwrap();
        git(root, &["add", "README.md"]);
        git(root, &["commit", "-qm", "fixture"]);
        std::fs::create_dir_all(root.join(".aethyme")).unwrap();
        let storage = crate::test_storage::TestStorage::new();
        let mut broker = storage.open(root).unwrap();
        broker
            .artifact_sweep_meta_set(ARTIFACT_SWEEP_RECOVERY_REQUESTED_KEY, "7")
            .unwrap();
        broker
            .artifact_sweep_meta_set(ARTIFACT_SWEEP_RECOVERY_COMPLETED_KEY, "3")
            .unwrap();
        let policy = load_retention_policy(root).unwrap();
        let complete = || {
            Ok((
                ArtifactSweepOutcome {
                    directories_reclaimed: 1,
                    entries_reclaimed: 1,
                    complete: true,
                    auto_cleanup: None,
                    lap_exhausted: false,
                    ..ArtifactSweepOutcome::no_work(true, None)
                },
                1,
            ))
        };

        let mut passes = 0;
        broker
            .run_artifact_sweep_recovery_worker_loop(
                &policy,
                7,
                None,
                None,
                |broker, _policy, _remaining| {
                    passes += 1;
                    if passes == 1 {
                        // A finish that found the lock held, mid-lap.
                        broker.persist_artifact_sweep_recovery_request()?;
                    }
                    complete()
                },
            )
            .unwrap();
        assert_eq!(passes, 2, "the new request buys one more lap");
        let requested = broker
            .artifact_sweep_meta_get(ARTIFACT_SWEEP_RECOVERY_REQUESTED_KEY)
            .unwrap()
            .unwrap();
        assert!(requested.parse::<i64>().unwrap() > 7);
        assert_eq!(
            broker
                .artifact_sweep_meta_get(ARTIFACT_SWEEP_RECOVERY_COMPLETED_KEY)
                .unwrap(),
            Some(requested.clone()),
            "the second lap completes the newer request"
        );

        // A pass limit still bounds the worker: the newer request stays
        // pending for the next open rather than being acknowledged.
        let mut passes = 0;
        broker
            .run_artifact_sweep_recovery_worker_loop(
                &policy,
                requested.parse().unwrap(),
                Some(1),
                None,
                |broker, _policy, _remaining| {
                    passes += 1;
                    broker.persist_artifact_sweep_recovery_request()?;
                    complete()
                },
            )
            .unwrap();
        assert_eq!(passes, 1);
        assert_eq!(
            broker
                .artifact_sweep_meta_get(ARTIFACT_SWEEP_RECOVERY_COMPLETED_KEY)
                .unwrap(),
            Some(requested),
            "only the generation the lap covered is acknowledged"
        );
        assert!(broker.artifact_sweep_recovery_requested().unwrap());
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn closed_artifact_sweep_retains_a_dropped_unknown_producer_marker() {
        let (_temporary, _storage, mut broker, root) = closed_artifact_sweep_fixture();
        let (session_id, worktree, cache) = closed_artifact_cache(&mut broker, "unknown producer");
        enable_closed_artifact_sweep(&root);
        let producer = managed_test_artifact_producer(
            &root,
            &worktree,
            session_id,
            "gc-test:unknown-producer",
        );
        // Simulate broker death: Drop releases the advisory lock but deliberately
        // leaves the durable pre-dispatch marker unknown to future sweepers.
        drop(producer);

        let (complete, removed) = run_closed_artifact_sweep(&mut broker, &root, session_id);
        assert!(
            !complete,
            "an unknown producer marker keeps the pass incomplete"
        );
        assert_eq!(removed, 0);
        assert!(cache.is_dir());
        let blocked = broker
            .artifact_sweep_meta_get(ARTIFACT_SWEEP_BLOCKED_PATHS_KEY)
            .unwrap()
            .expect("the unknown marker is recorded as a bounded blocker");
        assert!(blocked.contains("artifact_use_unknown_producer"));
        assert!(
            decode_interrupted_paths(
                broker
                    .artifact_sweep_meta_get(ARTIFACT_SWEEP_INTERRUPTED_KEY)
                    .unwrap()
                    .as_deref()
            )
            .unwrap()
            .is_empty(),
            "an unknown marker must not publish a false removal intent"
        );
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn closed_artifact_sweep_advances_to_an_unrelated_checkout_when_one_key_is_busy() {
        let (_temporary, _storage, mut broker, root) = closed_artifact_sweep_fixture();
        let (busy_id, busy_worktree, busy_cache) =
            closed_artifact_cache(&mut broker, "busy closed checkout");
        let (free_id, _free_worktree, free_cache) =
            closed_artifact_cache(&mut broker, "free closed checkout");
        enable_closed_artifact_sweep(&root);
        let mut producer = managed_test_artifact_producer(
            &root,
            &busy_worktree,
            busy_id,
            "gc-test:unrelated-checkout",
        );

        let policy = load_retention_policy(&root).unwrap();
        let (outcome, _) = broker
            .sweep_artifacts_autonomously_with_deadlines(
                &policy,
                ArtifactSweepScope::Drain,
                None,
                None,
                None,
                ARTIFACT_SWEEP_DISCOVERY_ENTRY_BUDGET,
            )
            .unwrap();
        assert!(!outcome.complete, "the busy checkout remains a blocker");
        assert!(busy_cache.is_dir());
        assert!(
            !free_cache.exists(),
            "the unrelated checkout still progresses"
        );

        producer.finish_not_started().unwrap();
        drop(producer);
        assert_eq!(
            broker.store().session(free_id).unwrap().status,
            crate::SessionStatus::Closed
        );
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn a_sweep_skips_a_cleaned_row_whose_folder_is_still_there() {
        let (_temporary, _storage, mut broker, root) = closed_artifact_sweep_fixture();
        let (cleaned_id, _worktree, kept_cache) =
            closed_artifact_cache(&mut broker, "cleaned row, reused folder");
        let (_closed_id, _worktree, free_cache) =
            closed_artifact_cache(&mut broker, "retained closed row");
        enable_closed_artifact_sweep(&root);
        rusqlite::Connection::open(root.join(".aethyme/broker.db"))
            .unwrap()
            .execute(
                "UPDATE sessions SET status = 'cleaned', cleanup_state = 'cleaned' WHERE id = ?1",
                [cleaned_id],
            )
            .unwrap();

        let policy = load_retention_policy(&root).unwrap();
        let sweep = |broker: &mut Broker| {
            broker
                .sweep_artifacts_autonomously_with_deadlines(
                    &policy,
                    ArtifactSweepScope::Drain,
                    None,
                    None,
                    None,
                    ARTIFACT_SWEEP_DISCOVERY_ENTRY_BUDGET,
                )
                .unwrap()
                .0
        };
        let outcome = sweep(&mut broker);
        assert!(outcome.complete, "a skipped row leaves nothing to retry");
        assert_eq!(outcome.blockers.total, 0);
        assert!(kept_cache.is_dir(), "no removal acts for a cleaned row");
        assert!(!free_cache.exists(), "the retained row is still swept");

        // An interrupted removal under the folder is judged as before, and
        // its refusal is not one that trying again soon helps.
        let key = kept_cache.canonicalize().unwrap();
        broker
            .artifact_sweep_meta_set(ARTIFACT_SWEEP_INTERRUPTED_KEY, &key.to_string_lossy())
            .unwrap();
        let outcome = sweep(&mut broker);
        assert!(!outcome.complete);
        assert_eq!(
            outcome.blockers.by_reason.keys().collect::<Vec<_>>(),
            ["closed_checkout_not_retained"]
        );
        assert!(kept_cache.is_dir());
        assert!(!ARTIFACT_SWEEP_POSTPONED_REASONS.contains(&"closed_checkout_not_retained"));
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn closed_artifact_sweep_rechecks_admission_before_resuming_interrupted_removal() {
        let (_temporary, _storage, mut broker, root) = closed_artifact_sweep_fixture();
        let (session_id, worktree, cache) = closed_artifact_cache(&mut broker, "interrupted cache");
        enable_closed_artifact_sweep(&root);
        let cache_key = cache.canonicalize().unwrap().to_string_lossy().into_owned();
        broker
            .artifact_sweep_meta_set(ARTIFACT_SWEEP_INTERRUPTED_KEY, &cache_key)
            .unwrap();
        let mut producer = managed_test_artifact_producer(
            &root,
            &worktree,
            session_id,
            "gc-test:interrupted-resume",
        );

        let (complete_while_admitted, removed_while_admitted) =
            run_closed_artifact_sweep(&mut broker, &root, session_id);
        assert!(!complete_while_admitted);
        assert_eq!(removed_while_admitted, 0);
        assert!(cache.is_dir());
        assert_eq!(
            decode_interrupted_paths(
                broker
                    .artifact_sweep_meta_get(ARTIFACT_SWEEP_INTERRUPTED_KEY)
                    .unwrap()
                    .as_deref()
            )
            .unwrap(),
            vec![cache_key.clone()],
            "a busy resumed path keeps its durable removal intent"
        );

        producer.finish_not_started().unwrap();
        drop(producer);
        let (complete_after_settlement, removed_after_settlement) =
            run_closed_artifact_sweep(&mut broker, &root, session_id);
        assert!(complete_after_settlement);
        assert_eq!(removed_after_settlement, 1);
        assert!(!cache.exists());
        assert!(
            decode_interrupted_paths(
                broker
                    .artifact_sweep_meta_get(ARTIFACT_SWEEP_INTERRUPTED_KEY)
                    .unwrap()
                    .as_deref()
            )
            .unwrap()
            .is_empty()
        );
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn closed_artifact_sweep_completes_missing_paths_but_retains_replaced_checkouts() {
        let (temporary, _storage, mut broker, root) = closed_artifact_sweep_fixture();
        let (missing_id, _missing_worktree, missing_cache) =
            closed_artifact_cache(&mut broker, "missing cache candidate");
        let (replaced_id, replaced_worktree, replaced_cache) =
            closed_artifact_cache(&mut broker, "replaced checkout");
        enable_closed_artifact_sweep(&root);

        let missing_key = missing_cache
            .canonicalize()
            .unwrap()
            .to_string_lossy()
            .into_owned();
        let replaced_key = replaced_cache
            .canonicalize()
            .unwrap()
            .to_string_lossy()
            .into_owned();
        let queued =
            encode_interrupted_paths(&[missing_key.clone(), replaced_key.clone()]).unwrap();
        broker
            .artifact_sweep_meta_set(ARTIFACT_SWEEP_INTERRUPTED_KEY, &queued)
            .unwrap();
        std::fs::remove_dir_all(&missing_cache).unwrap();

        let moved_checkout = temporary.path().join("moved-replaced-checkout");
        std::fs::rename(&replaced_worktree, &moved_checkout).unwrap();
        let replacement = temporary.path().join("replacement-checkout");
        let replacement_cache = replacement.join("target");
        std::fs::create_dir_all(&replacement_cache).unwrap();
        std::fs::write(replacement_cache.join("payload"), b"preserve replacement").unwrap();
        std::os::unix::fs::symlink(&replacement, &replaced_worktree).unwrap();

        let policy = load_retention_policy(&root).unwrap();
        let (outcome, _) = broker
            .sweep_artifacts_autonomously_with_deadlines(
                &policy,
                ArtifactSweepScope::Drain,
                None,
                None,
                None,
                ARTIFACT_SWEEP_DISCOVERY_ENTRY_BUDGET,
            )
            .unwrap();
        assert!(
            !outcome.complete,
            "a present replacement root remains blocked"
        );
        assert_eq!(
            broker.store().session(missing_id).unwrap().status,
            crate::SessionStatus::Closed
        );
        assert_eq!(
            broker.store().session(replaced_id).unwrap().status,
            crate::SessionStatus::Closed
        );
        assert!(replaced_worktree.is_symlink());
        assert_eq!(
            std::fs::read(replacement_cache.join("payload")).unwrap(),
            b"preserve replacement"
        );
        assert_eq!(
            decode_interrupted_paths(
                broker
                    .artifact_sweep_meta_get(ARTIFACT_SWEEP_INTERRUPTED_KEY)
                    .unwrap()
                    .as_deref()
            )
            .unwrap(),
            vec![replaced_key],
            "only the proven-absent candidate may be retired from the queue"
        );
        let blocked = broker
            .artifact_sweep_meta_get(ARTIFACT_SWEEP_BLOCKED_PATHS_KEY)
            .unwrap()
            .expect("the replacement root is recorded as blocked");
        assert!(blocked.contains("worktree_root_replaced"));
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn opted_in_sweep_reclaims_opaque_ignored_roots_but_keeps_files_and_checkout_grace() {
        let (_temporary, _storage, mut broker, root) = closed_artifact_sweep_fixture();
        let (session_id, worktree, cache) = closed_artifact_cache(&mut broker, "ignored data");
        let (ignored_directory, standalone_file) = unknown_ignored_directory(&worktree);
        let protected_record = worktree.join(".aethyme/qualification/manifest.json");
        std::fs::create_dir_all(protected_record.parent().unwrap()).unwrap();
        std::fs::write(&protected_record, b"broker-owned qualification record").unwrap();
        enable_closed_artifact_sweep(&root);
        enable_ignored_directory_sweep(&root);
        set_closed_worktree_grace(&root, 360);

        let (complete, removed) = run_closed_artifact_sweep(&mut broker, &root, session_id);

        assert!(complete);
        assert!(removed > 0);
        assert!(
            !ignored_directory.exists(),
            "the opt-in ignored folder is disposable"
        );
        assert!(
            !cache.exists(),
            "the existing artifact catalog still applies"
        );
        assert_eq!(
            std::fs::read(&standalone_file).unwrap(),
            b"standalone ignored file"
        );
        assert_eq!(
            std::fs::read(&protected_record).unwrap(),
            b"broker-owned qualification record",
            "broker qualification metadata remains protected even when Git ignores its parent"
        );
        assert!(worktree.is_dir(), "artifact cleanup preserves the checkout");
        assert_eq!(
            broker.store().session(session_id).unwrap().status,
            crate::SessionStatus::Closed
        );
        assert_eq!(
            load_retention_policy(&root)
                .unwrap()
                .closed_worktree_grace_hours,
            360
        );
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn ignored_directory_sweep_is_off_by_default_and_strict_mode_keeps_it_off() {
        let (_temporary, _storage, mut broker, root) = closed_artifact_sweep_fixture();
        let (session_id, worktree, cache) = closed_artifact_cache(&mut broker, "opt in required");
        let (ignored_directory, standalone_file) = unknown_ignored_directory(&worktree);
        enable_closed_artifact_sweep(&root);

        assert!(
            !crate::AutoCleanupPolicy::load(&root)
                .unwrap()
                .ignored_directory_sweep
        );
        let (_, _) = run_closed_artifact_sweep(&mut broker, &root, session_id);
        assert!(ignored_directory.is_dir());
        assert!(standalone_file.is_file());
        assert!(!cache.exists());

        std::fs::write(
            root.join(".aethyme/config.toml"),
            "[cleanup]\nauto_remove = false\nstrict = true\nignored_directory_sweep = true\n",
        )
        .unwrap();
        let (complete, _) = run_closed_artifact_sweep(&mut broker, &root, session_id);
        assert!(!complete, "strict mode pauses unattended artifact cleanup");
        assert!(ignored_directory.is_dir());
        assert!(standalone_file.is_file());
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn ignored_directory_recovery_queue_is_typed_and_legacy_paths_stay_catalog_only() {
        let path = std::env::temp_dir()
            .join("closed-checkout/ignored-data")
            .to_string_lossy()
            .into_owned();
        let encoded = encode_interrupted_ignored_directories(std::slice::from_ref(&path)).unwrap();

        assert_eq!(
            decode_interrupted_ignored_directories(Some(&encoded)).unwrap(),
            vec![path.clone()]
        );
        assert_eq!(
            decode_interrupted_paths(Some(&path)).unwrap(),
            vec![path.clone()]
        );
        assert!(decode_interrupted_ignored_directories(Some(&path)).is_err());
        assert!(decode_interrupted_ignored_directories(Some(
            r#"{"version":2,"paths":[{"kind":"ignored_directory_root","path":"/tmp/closed-checkout/ignored-data"}]}"#
        ))
        .is_err());
        assert!(decode_interrupted_ignored_directories(Some(
            r#"{"version":1,"paths":[{"kind":"future_kind","path":"/tmp/closed-checkout/ignored-data"}]}"#
        ))
        .is_err());
        assert!(decode_interrupted_ignored_directories(Some(
            r#"{"version":1,"paths":[{"kind":"ignored_directory_root","path":"relative/ignored-data"}]}"#
        ))
        .is_err());
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn ignored_directory_policy_drift_after_plan_blocks_before_unlink() {
        let (_temporary, _storage, mut broker, root) = closed_artifact_sweep_fixture();
        let (session_id, worktree, _) = closed_artifact_cache(&mut broker, "policy drift");
        let (ignored_directory, _) = unknown_ignored_directory(&worktree);
        enable_closed_artifact_sweep(&root);
        enable_ignored_directory_sweep(&root);

        let _change_policy_after_plan =
            ArtifactSweepTestMutationInterrupt::rewrite_file_before_removal(
                &ignored_directory,
                &root.join(".aethyme/config.toml"),
                "[cleanup]\nauto_remove = false\nstrict = true\nignored_directory_sweep = true\n",
            );
        let (complete, _) = run_closed_artifact_sweep(&mut broker, &root, session_id);

        assert!(!complete);
        assert!(ignored_directory.is_dir());
        assert!(ignored_directory.join("unique-dataset.sqlite").is_file());
        assert_eq!(
            decode_interrupted_ignored_directories(
                broker
                    .artifact_sweep_meta_get(ARTIFACT_SWEEP_IGNORED_DIR_INTERRUPTED_KEY)
                    .unwrap()
                    .as_deref()
            )
            .unwrap(),
            vec![ignored_directory.to_string_lossy().into_owned()],
            "the typed resume witness is retained after policy drift"
        );
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn ignored_directory_status_drift_after_plan_blocks_before_unlink() {
        let (_temporary, _storage, mut broker, root) = closed_artifact_sweep_fixture();
        let (session_id, worktree, _) = closed_artifact_cache(&mut broker, "ignore drift");
        let (ignored_directory, _) = unknown_ignored_directory(&worktree);
        enable_closed_artifact_sweep(&root);
        enable_ignored_directory_sweep(&root);

        let _remove_ignore_after_plan =
            ArtifactSweepTestMutationInterrupt::rewrite_file_before_removal(
                &ignored_directory,
                &worktree.join(".gitignore"),
                "/.aethyme/\n/target/\n/ignored-root.txt\n",
            );
        let (complete, _) = run_closed_artifact_sweep(&mut broker, &root, session_id);

        assert!(!complete);
        assert!(ignored_directory.is_dir());
        assert!(ignored_directory.join("unique-dataset.sqlite").is_file());
        assert_eq!(
            decode_interrupted_ignored_directories(
                broker
                    .artifact_sweep_meta_get(ARTIFACT_SWEEP_IGNORED_DIR_INTERRUPTED_KEY)
                    .unwrap()
                    .as_deref()
            )
            .unwrap(),
            vec![ignored_directory.to_string_lossy().into_owned()]
        );
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn ignored_directory_partial_removal_waits_for_opt_in_before_resuming() {
        let (_temporary, _storage, mut broker, root) = closed_artifact_sweep_fixture();
        let (session_id, worktree, cache) =
            closed_artifact_cache(&mut broker, "partial ignored data");
        std::fs::remove_dir_all(cache).unwrap();
        let ignored_directory = worktree.join("ignored-data");
        std::fs::create_dir_all(&ignored_directory).unwrap();
        std::fs::write(ignored_directory.join("first"), b"first").unwrap();
        std::fs::write(ignored_directory.join("second"), b"second").unwrap();
        enable_closed_artifact_sweep(&root);
        enable_ignored_directory_sweep(&root);

        let _interrupt_after_first_unlink =
            ArtifactSweepTestMutationInterrupt::after_first_unlink(&ignored_directory);
        let (partial, removed) = run_closed_artifact_sweep(&mut broker, &root, session_id);
        assert!(!partial);
        assert_eq!(removed, 0, "a partially removed directory is not reclaimed");
        assert!(ignored_directory.is_dir());
        assert_eq!(
            std::fs::read_dir(&ignored_directory).unwrap().count(),
            1,
            "exactly one payload was removed before interruption"
        );
        let typed_queue = broker
            .artifact_sweep_meta_get(ARTIFACT_SWEEP_IGNORED_DIR_INTERRUPTED_KEY)
            .unwrap()
            .expect("partial generic removal persists its typed path witness");
        assert_eq!(
            decode_interrupted_ignored_directories(Some(&typed_queue)).unwrap(),
            vec![ignored_directory.to_string_lossy().into_owned()]
        );
        drop(_interrupt_after_first_unlink);

        std::fs::write(
            root.join(".aethyme/config.toml"),
            "[cleanup]\nauto_remove = false\nstrict = false\nignored_directory_sweep = false\n",
        )
        .unwrap();
        let (disabled_complete, _) = run_closed_artifact_sweep(&mut broker, &root, session_id);
        assert!(!disabled_complete);
        assert!(ignored_directory.is_dir());
        assert_eq!(
            broker
                .artifact_sweep_meta_get(ARTIFACT_SWEEP_IGNORED_DIR_INTERRUPTED_KEY)
                .unwrap()
                .as_deref(),
            Some(typed_queue.as_str()),
            "opt-out does not weaken the persisted witness or continue deletion"
        );

        enable_ignored_directory_sweep(&root);
        let (complete, _) = run_closed_artifact_sweep(&mut broker, &root, session_id);
        assert!(complete);
        assert!(!ignored_directory.exists());
        assert!(
            decode_interrupted_ignored_directories(
                broker
                    .artifact_sweep_meta_get(ARTIFACT_SWEEP_IGNORED_DIR_INTERRUPTED_KEY)
                    .unwrap()
                    .as_deref()
            )
            .unwrap()
            .is_empty()
        );
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn ignored_directory_replacement_with_symlink_is_retained() {
        let (temporary, _storage, mut broker, root) = closed_artifact_sweep_fixture();
        let (session_id, worktree, _) = closed_artifact_cache(&mut broker, "symlink replacement");
        let (ignored_directory, _) = unknown_ignored_directory(&worktree);
        let moved_directory = temporary.path().join("moved-ignored-directory");
        let replacement = temporary.path().join("replacement-target");
        std::fs::create_dir(&replacement).unwrap();
        std::fs::write(replacement.join("keep"), b"outside target").unwrap();
        enable_closed_artifact_sweep(&root);
        enable_ignored_directory_sweep(&root);

        let _replace_after_plan =
            ArtifactSweepTestMutationInterrupt::replace_directory_with_symlink(
                &ignored_directory,
                &ignored_directory,
                &moved_directory,
                &replacement,
            );
        let (complete, _) = run_closed_artifact_sweep(&mut broker, &root, session_id);

        assert!(!complete);
        assert!(ignored_directory.is_symlink());
        assert!(moved_directory.join("unique-dataset.sqlite").is_file());
        assert_eq!(
            std::fs::read(replacement.join("keep")).unwrap(),
            b"outside target"
        );
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn replaced_checkout_root_after_plan_is_retained() {
        let (temporary, _storage, mut broker, root) = closed_artifact_sweep_fixture();
        let (session_id, worktree, _) = closed_artifact_cache(&mut broker, "checkout root drift");
        let (ignored_directory, _) = unknown_ignored_directory(&worktree);
        let moved_checkout = temporary.path().join("moved-checkout-root");
        let replacement = temporary.path().join("replacement-checkout-root");
        std::fs::create_dir(&replacement).unwrap();
        std::fs::create_dir(replacement.join("ignored-data")).unwrap();
        std::fs::write(
            replacement.join("ignored-data/keep"),
            b"replacement checkout contents",
        )
        .unwrap();
        enable_closed_artifact_sweep(&root);
        enable_ignored_directory_sweep(&root);

        let _replace_checkout_after_plan =
            ArtifactSweepTestMutationInterrupt::replace_directory_with_symlink(
                &ignored_directory,
                &worktree,
                &moved_checkout,
                &replacement,
            );
        let (complete, _) = run_closed_artifact_sweep(&mut broker, &root, session_id);

        assert!(!complete);
        assert!(worktree.is_symlink());
        assert!(
            moved_checkout
                .join("ignored-data/unique-dataset.sqlite")
                .is_file()
        );
        assert_eq!(
            std::fs::read(replacement.join("ignored-data/keep")).unwrap(),
            b"replacement checkout contents"
        );
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn live_checkout_alias_blocks_ignored_directory_reclamation() {
        use std::os::unix::fs::symlink;

        let (temporary, _storage, mut broker, root) = closed_artifact_sweep_fixture();
        let (session_id, worktree, _) = closed_artifact_cache(&mut broker, "live alias");
        let (ignored_directory, _) = unknown_ignored_directory(&worktree);
        let live_alias = temporary.path().join("live-checkout-alias");
        symlink(&worktree, &live_alias).unwrap();
        broker
            .store()
            .register_session(&crate::types::NewSession {
                worktree_path: live_alias.to_string_lossy().into_owned(),
                branch: "live-checkout-alias".into(),
                origin: crate::types::SessionOrigin::Adopted,
                task: Some("live checkout alias blocker".into()),
                diff_base: None,
                adoption_base: None,
                adopted_head: None,
                repository_contract: None,
                pid: None,
                command: None,
                log_path: None,
                agent_identity: None,
            })
            .unwrap();
        enable_closed_artifact_sweep(&root);
        enable_ignored_directory_sweep(&root);

        let (complete, _) = run_closed_artifact_sweep(&mut broker, &root, session_id);

        assert!(!complete);
        assert!(ignored_directory.is_dir());
        assert!(ignored_directory.join("unique-dataset.sqlite").is_file());
    }

    #[test]
    fn ignored_directory_policy_honors_keep_globs() {
        let policy = crate::AutoCleanupPolicy {
            ignored_directory_sweep: true,
            keep: vec!["*-pinned".into()],
            ..Default::default()
        };

        assert!(!ignored_directory_sweep_policy_allows_checkout(
            &policy,
            Path::new("/worktrees/agent-pinned")
        ));
        assert!(ignored_directory_sweep_policy_allows_checkout(
            &policy,
            Path::new("/worktrees/agent-disposable")
        ));
    }

    fn repository_with_pending_gc_journal() -> (
        tempfile::TempDir,
        PathBuf,
        crate::test_storage::TestStorage,
        PathBuf,
    ) {
        let temporary = tempfile::tempdir().unwrap();
        let root = temporary.path().canonicalize().unwrap();
        git(&root, &["init", "-q", "-b", "main"]);
        std::fs::write(root.join("README.md"), "fixture\n").unwrap();
        git(&root, &["add", "README.md"]);
        git(&root, &["commit", "-qm", "fixture"]);
        std::fs::create_dir_all(root.join(".aethyme")).unwrap();
        std::fs::write(
            root.join(".aethyme/broker.toml"),
            "[retention]\nartifact_sweep_budget_ms = 0\nstartup_budget_ms = 5000\n",
        )
        .unwrap();

        let storage = crate::test_storage::TestStorage::new();
        let mut broker = storage.open(&root).unwrap();
        // Fresh storage has no managed-worktree registry yet. Establish its
        // root registration through the real lifecycle so the orphan inventory
        // can finish before publishing a confirmed recovery journal.
        let _binding_session = broker
            .start_worktree("confirmed GC journal fixture", None)
            .unwrap();
        let plan = broker.gc_plan().unwrap();
        assert_eq!(
            plan.digest.len(),
            64,
            "fixture GC plan must be complete: {:?}",
            plan.deferred_checks
        );
        let journal_path = root.join(".aethyme/gc-journal.json");
        // Model a crash after a complete operator-reviewed plan was durably
        // published, before its first apply step.
        write_journal(&journal_path, &GcJournal::from(plan)).unwrap();
        due_check::request_due_check(broker.store_ref());
        drop(broker);
        (temporary, root, storage, journal_path)
    }

    #[test]
    fn cleanup_resolve_open_resumes_a_confirmed_gc_journal_without_starting_maintenance() {
        let (_temporary, root, storage, journal_path) = repository_with_pending_gc_journal();
        ARTIFACT_WORKER_ADMISSION_ATTEMPTS.with(|attempts| attempts.borrow_mut().clear());

        let _broker = Broker::open_for_cleanup_resolve_with_options(&root, storage.options())
            .expect("cleanup resolve keeps the ordinary writable broker open");

        assert!(
            !journal_path.exists(),
            "a confirmed GC journal must still resume during cleanup-resolve open"
        );
        assert_eq!(
            ARTIFACT_WORKER_ADMISSION_ATTEMPTS.with(|attempts| attempts.borrow().clone()),
            Vec::<bool>::new(),
            "cleanup-resolve open must not admit the unrelated artifact-sweep worker"
        );
    }

    #[test]
    fn normal_open_still_resumes_confirmed_gc_journals_and_runs_startup_maintenance() {
        let (_temporary, root, storage, journal_path) = repository_with_pending_gc_journal();
        ARTIFACT_WORKER_ADMISSION_ATTEMPTS.with(|attempts| attempts.borrow_mut().clear());

        let _broker = storage
            .open(&root)
            .expect("normal writable open retains its startup maintenance");

        assert!(
            !journal_path.exists(),
            "normal open must continue resuming confirmed GC journals"
        );
        assert_eq!(
            ARTIFACT_WORKER_ADMISSION_ATTEMPTS.with(|attempts| attempts.borrow().clone()),
            vec![false],
            "normal open must retain its artifact-sweep worker admission"
        );
    }

    /// Worker admission is the largest share of a writable open's recovery
    /// work, so its first step is named on the metric line too.
    #[test]
    fn worker_admission_records_its_cleanup_outbox_step() {
        let (_temporary, root, storage, _journal_path) = repository_with_pending_gc_journal();
        let recorder = crate::phase_telemetry::Recorder::default();
        {
            let _installed = crate::phase_telemetry::install(recorder.clone());
            let _broker = storage.open(&root).expect("normal writable open");
        }
        let (_, counts) = recorder.totals();
        assert_eq!(
            counts.get("open_gc_worker_admission"),
            Some(&1),
            "{counts:?}"
        );
        assert_eq!(
            counts.get("worker_admission_cleanup_outbox"),
            Some(&1),
            "{counts:?}"
        );
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn broker_open_keeps_published_rotation_debt_pending_when_sweep_is_disabled() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        git(&root, &["init", "-q", "-b", "main"]);
        std::fs::write(root.join("README.md"), "fixture\n").unwrap();
        git(&root, &["add", "README.md"]);
        git(&root, &["commit", "-qm", "fixture"]);
        std::fs::create_dir_all(root.join(".aethyme")).unwrap();
        std::fs::write(
            root.join(".aethyme/broker.toml"),
            "[retention]\nartifact_sweep_budget_ms = 0\n",
        )
        .unwrap();

        let storage = crate::test_storage::TestStorage::new();
        let mut broker = storage.open(&root).unwrap();
        // Startup maintenance is deferred until this repository has an
        // identity-bound worktree root. Create the binding through the real
        // managed lifecycle before publishing the debt that the reopen must
        // recover.
        let _binding_session = broker
            .start_worktree("rotation debt fixture", None)
            .unwrap();
        let cache_root = broker
            .storage_context()
            .preparation_cache_root()
            .expect("test storage has a captured preparation-cache root")
            .expect("captured cache root exists");
        std::fs::create_dir_all(&cache_root).unwrap();
        let repository = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
        let store = cache_root.join(repository);
        std::fs::create_dir(&store).unwrap();
        std::fs::write(store.join("payload"), b"preserve until verified recovery").unwrap();
        let root_identity =
            crate::preparation::rotation_debt::DirectoryIdentity::capture(&cache_root).unwrap();
        let debt = crate::preparation::rotation_debt::RotationDebt::new(
            repository,
            &crate::preparation::rotation_debt::new_transaction_id(),
            root_identity.clone(),
            crate::preparation::rotation_debt::DirectoryIdentity::capture(&store).unwrap(),
        )
        .unwrap();
        let resource_db_path = broker
            .storage_context()
            .host_resource_db_path
            .clone()
            .expect("the fixture captures its host-resource database");
        let payload = crate::preparation::rotation_debt::encode(&debt).unwrap();
        crate::preparation::rotation_journal::publish(
            &resource_db_path,
            &cache_root,
            &root_identity.encode().unwrap(),
            repository,
            &payload,
        )
        .unwrap();
        crate::preparation::rotation_debt::publish(&cache_root, debt).unwrap();
        let retained = crate::preparation::rotation_debt::read(&cache_root, repository)
            .unwrap()
            .expect("the witness is published before the cache is retired");
        crate::preparation::rotation_debt::retire_original_store(&cache_root, &retained).unwrap();
        let retired = cache_root.join(format!("{repository}.retired"));
        drop(broker);

        // This is a normal startup path. No explicit maintenance call repairs
        // the state: Broker::open must notice the published witness itself.
        let mut reopened = storage.open(&root).unwrap();
        let requested = reopened
            .artifact_sweep_meta_get(ARTIFACT_SWEEP_RECOVERY_REQUESTED_KEY)
            .unwrap()
            .and_then(|value| value.parse::<i64>().ok())
            .unwrap_or(0);
        let completed = reopened
            .artifact_sweep_meta_get(ARTIFACT_SWEEP_RECOVERY_COMPLETED_KEY)
            .unwrap()
            .and_then(|value| value.parse::<i64>().ok())
            .unwrap_or(0);
        assert!(
            requested > completed,
            "the recovered request remains pending"
        );
        assert!(
            crate::preparation::rotation_debt::read(&cache_root, repository)
                .unwrap()
                .is_some(),
            "zero-budget startup must retain the durable debt witness"
        );
        assert_eq!(
            std::fs::read(retired.join("payload")).unwrap(),
            b"preserve until verified recovery",
            "zero-budget startup must not delete the old cache store"
        );
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn an_open_broker_keeps_recovery_pending_when_explicit_cache_parent_disappears() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        git(&root, &["init", "-q", "-b", "main"]);
        std::fs::write(root.join("README.md"), "fixture\n").unwrap();
        git(&root, &["add", "README.md"]);
        git(&root, &["commit", "-qm", "fixture"]);
        std::fs::create_dir_all(root.join(".aethyme")).unwrap();
        std::fs::write(
            root.join(".aethyme/broker.toml"),
            "[retention]\nartifact_sweep_budget_ms = 5000\n",
        )
        .unwrap();

        let storage = crate::test_storage::TestStorage::new();
        let cache_root_override = storage.root().join("cache-owner").join("preparation-cache");
        let cache_parent = cache_root_override.parent().unwrap().to_path_buf();
        std::fs::create_dir_all(&cache_root_override).unwrap();
        let options = storage
            .options()
            .with_preparation_cache_root(cache_root_override.clone());
        let mut first = Broker::open_with_options(&root, options).unwrap();
        let cache_namespace = first
            .storage_context()
            .preparation_cache_root()
            .expect("test storage has a captured preparation-cache root")
            .expect("captured cache root exists");
        assert_eq!(
            cache_namespace.parent(),
            Some(cache_root_override.as_path())
        );
        std::fs::create_dir_all(&cache_namespace).unwrap();
        for key in [
            ARTIFACT_SWEEP_STAMP_KEY,
            ARTIFACT_SWEEP_PROGRESS_KEY,
            ARTIFACT_SWEEP_RECOVERY_REQUESTED_KEY,
            ARTIFACT_SWEEP_RECOVERY_COMPLETED_KEY,
            ARTIFACT_SWEEP_RETRY_AFTER_KEY,
        ] {
            first.store().meta_set(key, "").unwrap();
        }
        let namespace = first.ensure_artifact_sweep_namespace().unwrap();
        let requested_key =
            scoped_artifact_sweep_key(&namespace, ARTIFACT_SWEEP_RECOVERY_REQUESTED_KEY);
        let completed_key =
            scoped_artifact_sweep_key(&namespace, ARTIFACT_SWEEP_RECOVERY_COMPLETED_KEY);
        first
            .artifact_sweep_meta_set(ARTIFACT_SWEEP_RECOVERY_REQUESTED_KEY, "7")
            .unwrap();
        first
            .artifact_sweep_meta_set(ARTIFACT_SWEEP_RECOVERY_COMPLETED_KEY, "3")
            .unwrap();
        std::fs::remove_dir_all(&cache_parent).unwrap();

        first.resume_gc_maintenance().unwrap();
        let requested = first
            .store()
            .meta_get(&requested_key)
            .unwrap()
            .and_then(|value| value.parse::<i64>().ok())
            .unwrap_or(0);
        let completed = first
            .store()
            .meta_get(&completed_key)
            .unwrap()
            .and_then(|value| value.parse::<i64>().ok())
            .unwrap_or(0);
        assert!(
            requested > completed,
            "unknown cache location must leave its durable recovery request pending"
        );
        assert!(
            !cache_parent.exists(),
            "maintenance must not recreate a missing cache-owner directory"
        );
        assert!(
            storage.root().is_dir(),
            "removing the cache owner must not remove the TestStorage owner"
        );
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn fresh_open_refuses_a_missing_explicit_cache_root_without_recreating_it() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        git(&root, &["init", "-q", "-b", "main"]);
        std::fs::write(root.join("README.md"), "fixture\n").unwrap();
        git(&root, &["add", "README.md"]);
        git(&root, &["commit", "-qm", "fixture"]);
        std::fs::create_dir_all(root.join(".aethyme")).unwrap();

        let storage = crate::test_storage::TestStorage::new();
        let cache_root_override = storage.root().join("cache-owner").join("preparation-cache");
        let cache_parent = cache_root_override.parent().unwrap().to_path_buf();
        std::fs::create_dir_all(&cache_root_override).unwrap();
        let options = storage
            .options()
            .with_preparation_cache_root(cache_root_override.clone());
        let first = Broker::open_with_options(&root, options).unwrap();
        let cache_namespace = first
            .storage_context()
            .preparation_cache_root()
            .expect("test storage has a captured preparation-cache root")
            .expect("captured cache root exists");
        assert_eq!(
            cache_namespace.parent(),
            Some(cache_root_override.as_path())
        );
        drop(first);
        std::fs::remove_dir_all(&cache_parent).unwrap();

        let error = match Broker::open_with_options(
            &root,
            storage
                .options()
                .with_preparation_cache_root(cache_root_override.clone()),
        ) {
            Ok(_) => panic!("a fresh open must refuse a missing explicit cache root"),
            Err(error) => error,
        };
        assert!(
            matches!(&error, crate::BrokerOpError::InvalidStorageContext { .. }),
            "fresh open returned an unexpected error: {error:?}"
        );
        assert!(
            !cache_root_override.exists(),
            "fresh open must not recreate a missing explicit cache root"
        );
        assert!(
            storage.root().is_dir(),
            "removing the cache owner must not remove the TestStorage owner"
        );
    }

    /// On a repository with hundreds of retained worktrees the build-output
    /// walk ran for minutes inside `doctor` (#460). A health check stops at
    /// its budget and counts what it did not scan; a complete scan still
    /// finds the cache.
    #[test]
    fn a_health_check_counts_worktrees_it_had_no_budget_to_scan() {
        let tmp = tempfile::tempdir().unwrap();
        git(tmp.path(), &["init", "-q", "-b", "main"]);
        std::fs::write(tmp.path().join("README.md"), "fixture\n").unwrap();
        std::fs::write(tmp.path().join(".gitignore"), "/.aethyme/\n").unwrap();
        git(tmp.path(), &["add", "-A"]);
        git(tmp.path(), &["commit", "-qm", "init"]);
        std::fs::create_dir_all(tmp.path().join(".aethyme")).unwrap();
        std::fs::write(
            tmp.path().join(".aethyme/broker.toml"),
            "[retention]\nclosed_worktrees_days = 30\nartifact_reclaim_days = 0\nartifact_sweep_budget_ms = 0\n",
        )
        .unwrap();
        std::fs::write(tmp.path().join(".git/info/exclude"), "target/\n").unwrap();
        let storage = crate::test_storage::TestStorage::new();
        let mut broker = storage.open(tmp.path()).unwrap();
        let session = broker.start_worktree("retained build", None).unwrap();
        let worktree = PathBuf::from(&session.worktree_path);
        std::fs::write(worktree.join("done.txt"), "done\n").unwrap();
        git(&worktree, &["add", "done.txt"]);
        git(&worktree, &["commit", "-qm", "done"]);
        aethyme_testkit::land_as_pull_request(
            broker.main_root(),
            &session.branch,
            aethyme_testkit::MergeStyle::MergeCommit,
        );
        assert!(
            broker
                .finish_with_options(
                    session.id,
                    crate::FinishOptions {
                        keep_worktree: true,
                    },
                )
                .unwrap()
                .closed
        );
        let cache = worktree.join("target");
        std::fs::create_dir_all(cache.join("debug")).unwrap();
        std::fs::write(cache.join("CACHEDIR.TAG"), "Signature: 8a477f597d28d172\n").unwrap();

        let policy = load_retention_policy(broker.main_root()).unwrap();
        let cleanup = broker.cleanup_plan_recorded().unwrap();
        let sessions = broker
            .store()
            .cleaned_sessions()
            .unwrap()
            .into_iter()
            .map(|session| (session.id, session))
            .collect::<BTreeMap<_, _>>();
        let scan = |budget| {
            broker.artifact_candidates_within(
                now_ms(),
                &policy,
                &cleanup.worktrees,
                &sessions,
                ArtifactExclusions {
                    already_removed: &[],
                    live_worktrees: &[],
                },
                crate::SizeScan::Recorded,
                budget,
                None,
            )
        };

        let complete = scan(None);
        assert_eq!(complete.not_scanned, 0);
        assert_eq!(complete.candidates.len(), 1);
        assert_eq!(complete.candidates[0].relative_dir, "target");
        assert!(
            complete.declined.is_empty(),
            "a recorded pass reports no declined directories"
        );

        let bounded = scan(Some(std::time::Duration::ZERO));
        assert_eq!(bounded.not_scanned, 1);
        assert!(bounded.candidates.is_empty());
    }

    /// A broker open runs before every command and every hook call, so its
    /// share of the sweep is small and fixed. Disk pressure used to multiply
    /// it to a minute per command.
    #[test]
    fn a_broker_open_never_spends_more_than_the_inline_cap_even_under_pressure() {
        for urgency in [SweepUrgency::Routine, SweepUrgency::Pressured] {
            assert_eq!(
                artifact_sweep_budget_ms(5_000, ArtifactSweepScope::Inline, urgency),
                INLINE_ARTIFACT_SWEEP_BUDGET_MS,
                "{urgency:?}"
            );
            assert_eq!(
                artifact_sweep_budget_ms(60_000, ArtifactSweepScope::Inline, urgency),
                INLINE_ARTIFACT_SWEEP_BUDGET_MS,
                "{urgency:?}"
            );
        }
        // A policy budget below the cap is honoured as given.
        assert_eq!(
            artifact_sweep_budget_ms(100, ArtifactSweepScope::Inline, SweepUrgency::Pressured),
            100
        );
        assert!(!scope_runs_checkout_cleanup(
            ArtifactSweepScope::AutomaticContinuation
        ));
        assert!(!scope_runs_checkout_cleanup(
            ArtifactSweepScope::FinishDrain
        ));
        assert!(scope_runs_checkout_cleanup(ArtifactSweepScope::Drain));
        assert!(!scope_runs_checkout_cleanup(
            ArtifactSweepScope::ClosedSession(1)
        ));
    }

    #[test]
    fn foreground_sweep_reserves_checkout_time_inside_the_existing_budget() {
        let started_at = Instant::now();
        let budget_ms = 60_000;
        let reserve =
            foreground_checkout_cleanup_reserve(budget_ms, ArtifactSweepScope::Drain, true);
        let deadlines = artifact_sweep_deadlines(started_at, budget_ms, reserve, None, None, None);

        assert_eq!(reserve, Duration::from_secs(30));
        assert_eq!(
            deadlines.discovery,
            started_at + Duration::from_secs(30),
            "cache discovery uses only the first part of the sweep budget"
        );
        assert_eq!(deadlines.removal, deadlines.discovery);
        assert_eq!(
            deadlines.checkout_cleanup,
            started_at + Duration::from_secs(60),
            "checkout cleanup retains the budget's original end"
        );
        assert_eq!(
            deadlines
                .checkout_cleanup
                .duration_since(deadlines.discovery),
            reserve,
            "the cleanup tranche is reserved inside, not added to, the command budget"
        );

        assert_eq!(
            foreground_checkout_cleanup_reserve(100, ArtifactSweepScope::Drain, true),
            Duration::from_millis(50),
            "a small pass splits its budget without exceeding half"
        );
        assert_eq!(
            foreground_checkout_cleanup_reserve(60_000, ArtifactSweepScope::Drain, false),
            Duration::ZERO,
            "disabled checkout cleanup does not reduce cache time"
        );
        assert_eq!(
            foreground_checkout_cleanup_reserve(
                60_000,
                ArtifactSweepScope::AutomaticContinuation,
                true
            ),
            Duration::ZERO,
            "the cache-only continuation has no foreground cleanup tranche"
        );

        let override_deadline = started_at + Duration::from_secs(1);
        let overridden = artifact_sweep_deadlines(
            started_at,
            budget_ms,
            reserve,
            Some(override_deadline),
            None,
            None,
        );
        assert_eq!(
            overridden.checkout_cleanup, override_deadline,
            "the existing test deadline override still caps both lanes"
        );
        let cache_deadline = started_at - Duration::from_millis(1);
        let later_cleanup_deadline = started_at + Duration::from_secs(30);
        let split = artifact_sweep_deadlines(
            started_at,
            budget_ms,
            reserve,
            Some(cache_deadline),
            Some(cache_deadline),
            Some(later_cleanup_deadline),
        );
        assert_eq!(split.discovery, cache_deadline);
        assert_eq!(split.removal, cache_deadline);
        assert_eq!(split.checkout_cleanup, later_cleanup_deadline);
    }

    #[cfg(unix)]
    #[test]
    fn expired_cache_deadlines_still_dispatch_checkout_cleanup() {
        let temporary = tempfile::tempdir().unwrap();
        let root = temporary.path().join("repository");
        std::fs::create_dir_all(&root).unwrap();
        git(&root, &["init", "-q", "-b", "main"]);
        std::fs::write(root.join(".gitignore"), "/.aethyme/\n/target/\n").unwrap();
        std::fs::write(root.join("README.md"), "fixture\n").unwrap();
        git(&root, &["add", ".gitignore", "README.md"]);
        git(&root, &["commit", "-qm", "fixture"]);
        git(&root, &["remote", "add", "origin", "."]);
        git(
            &root,
            &["fetch", "-q", "origin", "main:refs/remotes/origin/main"],
        );
        git(&root, &["remote", "set-head", "origin", "main"]);

        std::fs::create_dir_all(root.join(".aethyme")).unwrap();
        std::fs::write(
            root.join(".aethyme/config.toml"),
            "[cleanup]\nauto_remove = true\n",
        )
        .unwrap();
        std::fs::write(
            root.join(".aethyme/broker.toml"),
            "[retention]\nclosed_worktrees_days = 1\nclosed_worktree_grace_hours = 0\nauto_cleanup_worktrees_on_finish = false\nartifact_reclaim_days = 0\nartifact_sweep_budget_ms = 5000\nartifact_sweep_interval_hours = 1\n",
        )
        .unwrap();

        let storage = crate::test_storage::TestStorage::new();
        let mut broker = storage.open(&root).unwrap();
        let cache_owner = broker
            .start_worktree("unrepresented cache owner", None)
            .unwrap();
        let cache_owner_worktree = PathBuf::from(&cache_owner.worktree_path);
        std::fs::write(cache_owner_worktree.join("unrepresented.txt"), "local\n").unwrap();
        git(&cache_owner_worktree, &["add", "unrepresented.txt"]);
        git(&cache_owner_worktree, &["commit", "-qm", "unrepresented"]);
        broker
            .close_abandoning_unpushed(cache_owner.id, "fixture cache owner")
            .unwrap();
        assert!(
            broker
                .store()
                .active_leases()
                .unwrap()
                .iter()
                .all(|lease| lease.session_id != cache_owner.id),
            "the closed fixture owner must not retain active leases"
        );

        let cache = cache_owner_worktree.join("target");
        std::fs::create_dir_all(&cache).unwrap();
        std::fs::write(cache.join("CACHEDIR.TAG"), "Signature: 8a477f597d28d172\n").unwrap();
        std::fs::write(cache.join("payload"), b"unreached cache backlog").unwrap();

        let disposable = broker
            .start_worktree("eligible closed checkout", None)
            .unwrap();
        let disposable_worktree = PathBuf::from(&disposable.worktree_path);
        broker.close(disposable.id).unwrap();

        let stale_open = broker
            .start_worktree("stale session retirement candidate", None)
            .unwrap();
        age_open_session_for_retirement(
            &mut broker,
            stale_open.id,
            Path::new(&stale_open.worktree_path),
        );

        let now = Instant::now();
        let cache_deadline = now - Duration::from_millis(1);
        let checkout_cleanup_deadline = now + Duration::from_secs(30);
        let policy = load_retention_policy(&root).unwrap();
        let (outcome, _) = broker
            .sweep_artifacts_autonomously_with_test_lane_deadlines(
                &policy,
                ArtifactSweepScope::Drain,
                cache_deadline,
                cache_deadline,
                checkout_cleanup_deadline,
            )
            .unwrap();

        assert!(!outcome.complete, "expired cache discovery is incomplete");
        assert_eq!(outcome.directories_reclaimed, 0);
        assert!(
            cache.join("payload").is_file(),
            "the cache lane stays stopped"
        );
        let cleanup = outcome
            .auto_cleanup
            .expect("the independent checkout lane still runs");
        assert_eq!(
            cleanup.sessions_retired, 1,
            "an expired cache deadline cannot consume the retirement tranche"
        );
        assert_eq!(
            broker.store().session(stale_open.id).unwrap().cleanup_state,
            crate::SessionCleanupState::Closed
        );
        assert!(cleanup.removed.iter().any(|removed| {
            removed.sessions.contains(&disposable.id)
                && removed.worktree == disposable_worktree.to_string_lossy().as_ref()
        }));
        assert!(
            !disposable_worktree.exists(),
            "the eligible clean checkout is removed"
        );
        assert!(
            cache_owner_worktree.join("unrepresented.txt").is_file(),
            "the owner with an unrepresented commit remains protected"
        );
        assert!(
            cache.join("payload").is_file(),
            "checkout cleanup does not consume the unscanned cache"
        );
    }

    #[test]
    fn finish_drains_artifacts_without_running_whole_checkout_cleanup() {
        let temporary = tempfile::tempdir().unwrap();
        let root = temporary.path().join("repository");
        std::fs::create_dir_all(&root).unwrap();
        git(&root, &["init", "-q", "-b", "main"]);
        std::fs::write(root.join(".gitignore"), "/.aethyme/\n/target/\n").unwrap();
        std::fs::write(root.join("README.md"), "fixture\n").unwrap();
        git(&root, &["add", ".gitignore", "README.md"]);
        git(&root, &["commit", "-qm", "fixture"]);
        git(&root, &["remote", "add", "origin", "."]);
        git(
            &root,
            &["fetch", "-q", "origin", "main:refs/remotes/origin/main"],
        );
        git(&root, &["remote", "set-head", "origin", "main"]);
        git(&root, &["rev-parse", "refs/remotes/origin/HEAD"]);

        std::fs::create_dir_all(root.join(".aethyme")).unwrap();
        std::fs::write(
            root.join(".aethyme/config.toml"),
            "[cleanup]\nauto_remove = true\n",
        )
        .unwrap();
        // Use the minimum valid retention age; the later origin-containment
        // proof makes this just-closed checkout eligible immediately.
        std::fs::write(
            root.join(".aethyme/broker.toml"),
            "[retention]\nclosed_worktrees_days = 1\nclosed_worktree_grace_hours = 0\nauto_cleanup_worktrees_on_finish = false\nartifact_reclaim_days = 0\nartifact_sweep_budget_ms = 5000\nartifact_sweep_interval_hours = 1\n",
        )
        .unwrap();

        let storage = crate::test_storage::TestStorage::new();
        let mut broker = storage.open(&root).unwrap();
        let abandoned = broker
            .start_worktree("unrepresented artifact fixture", None)
            .unwrap();
        let abandoned_worktree = PathBuf::from(&abandoned.worktree_path);
        std::fs::write(abandoned_worktree.join("unrepresented.txt"), "local\n").unwrap();
        git(&abandoned_worktree, &["add", "unrepresented.txt"]);
        git(&abandoned_worktree, &["commit", "-qm", "unrepresented"]);
        // This deliberately closed cache owner has an unrepresented commit,
        // so it must stay out of whole-checkout cleanup. The public finish
        // path rejects that state before its --abandon-unpushed check; use the
        // low-level close API to create the closed owner this sweep fixture
        // needs. No explicit paths were leased, and low-level close leaves
        // active leases in place, so assert this fixture is lease-free.
        broker
            .close_abandoning_unpushed(abandoned.id, "fixture backlog owner")
            .unwrap();
        let abandoned_status = broker.store().session(abandoned.id).unwrap().status;
        assert_eq!(
            abandoned_status,
            crate::SessionStatus::Closed,
            "the backlog owner must already be closed before its cache is seeded"
        );
        assert!(
            abandoned_worktree.join("README.md").is_file(),
            "low-level close must retain the checkout for this fixture"
        );
        assert!(
            broker
                .store()
                .active_leases()
                .unwrap()
                .iter()
                .all(|lease| lease.session_id != abandoned.id),
            "the fixture must not leave active leases on a low-level-closed session"
        );

        let cache = abandoned_worktree.join("target");
        std::fs::create_dir_all(&cache).unwrap();
        std::fs::write(cache.join("CACHEDIR.TAG"), "Signature: 8a477f597d28d172\n").unwrap();
        std::fs::write(cache.join("payload"), b"interrupted artifact backlog").unwrap();
        let cache_key = cache.canonicalize().unwrap().to_string_lossy().into_owned();

        let current = broker
            .start_worktree("retained finish fixture", None)
            .unwrap();
        let current_worktree = PathBuf::from(&current.worktree_path);
        git(
            &current_worktree,
            &[
                "merge-base",
                "--is-ancestor",
                "HEAD",
                "refs/remotes/origin/main",
            ],
        );
        broker
            .artifact_sweep_meta_set(ARTIFACT_SWEEP_INTERRUPTED_KEY, &cache_key)
            .unwrap();
        broker
            .artifact_sweep_meta_set(ARTIFACT_SWEEP_PROGRESS_KEY, "1")
            .unwrap();
        let queued_paths = broker
            .artifact_sweep_meta_get(ARTIFACT_SWEEP_INTERRUPTED_KEY)
            .unwrap();
        assert_eq!(
            decode_interrupted_paths(queued_paths.as_deref()).unwrap(),
            vec![cache_key.clone()]
        );
        assert!(cache.join("CACHEDIR.TAG").is_file());
        std::fs::remove_file(cache.join("CACHEDIR.TAG")).unwrap();
        assert!(!cache.join("CACHEDIR.TAG").exists());
        assert!(cache.join("payload").is_file());
        assert!(broker.artifact_sweep_backlog_pending().unwrap());

        let report = broker
            .finish_with_options(
                current.id,
                crate::FinishOptions {
                    keep_worktree: true,
                },
            )
            .unwrap();
        assert!(
            report.closed,
            "finish should close the represented current session: status={:?}, unsubmitted_commits={}, warnings={:?}, next_commands={:?}",
            report.status, report.unsubmitted_commits, report.warnings, report.next_commands
        );
        assert!(
            report.cleanup.kept,
            "finish should keep the current checkout: status={:?}, warnings={:?}",
            report.status, report.warnings
        );
        assert!(
            !report.cleanup.worktree_removed,
            "finish removed the current checkout: status={:?}, warnings={:?}",
            report.status, report.warnings
        );
        assert!(current_worktree.join("README.md").is_file());
        assert!(
            abandoned_worktree.join("README.md").is_file(),
            "finish must not clean up the whole unrepresented cache-owner checkout"
        );
        assert!(
            abandoned_worktree.join("unrepresented.txt").is_file(),
            "finish must preserve the unrepresented commit that excludes this checkout from cleanup"
        );
        assert!(
            !cache.exists(),
            "finish should drain the pending cache backlog"
        );
        assert!(
            report
                .warnings
                .iter()
                .any(|warning| warning.contains("continued the build-artifact sweep"))
        );
        assert!(
            decode_interrupted_paths(
                broker
                    .artifact_sweep_meta_get(ARTIFACT_SWEEP_INTERRUPTED_KEY)
                    .unwrap()
                    .as_deref()
            )
            .unwrap()
            .is_empty()
        );
        let plan = broker.auto_cleanup_plan_now(None).unwrap().unwrap();
        let selected = plan.selected_worktrees();
        assert!(
            selected.contains(&current_worktree.to_string_lossy().into_owned()),
            "the retained checkout must remain eligible under explicit auto_remove=true"
        );
        assert!(
            !selected.contains(&abandoned_worktree.to_string_lossy().into_owned()),
            "the unrepresented cache owner must remain ineligible for whole-checkout cleanup"
        );
    }

    #[test]
    fn strict_policy_blocks_real_autonomous_artifact_sweep_until_disabled() {
        let temporary = tempfile::tempdir().unwrap();
        let root = temporary.path().join("repository");
        std::fs::create_dir_all(&root).unwrap();
        git(&root, &["init", "-q", "-b", "main"]);
        std::fs::write(root.join(".gitignore"), "/.aethyme/\n/target/\n").unwrap();
        std::fs::write(root.join("README.md"), "fixture\n").unwrap();
        git(&root, &["add", ".gitignore", "README.md"]);
        git(&root, &["commit", "-qm", "fixture"]);
        git(&root, &["remote", "add", "origin", "."]);
        git(
            &root,
            &["fetch", "-q", "origin", "main:refs/remotes/origin/main"],
        );
        git(&root, &["remote", "set-head", "origin", "main"]);
        git(&root, &["rev-parse", "refs/remotes/origin/HEAD"]);

        std::fs::create_dir_all(root.join(".aethyme")).unwrap();
        std::fs::write(
            root.join(".aethyme/config.toml"),
            "[cleanup]\nstrict = true\n",
        )
        .unwrap();
        std::fs::write(
            root.join(".aethyme/broker.toml"),
            "[retention]\nclosed_worktrees_days = 30\nclosed_worktree_grace_hours = 0\nauto_cleanup_worktrees_on_finish = false\nartifact_reclaim_days = 0\nartifact_sweep_budget_ms = 5000\nartifact_sweep_interval_hours = 1\n",
        )
        .unwrap();

        let storage = crate::test_storage::TestStorage::new();
        let mut broker = storage.open(&root).unwrap();
        let abandoned = broker
            .start_worktree("strict artifact sweep fixture", None)
            .unwrap();
        let worktree = PathBuf::from(&abandoned.worktree_path);
        std::fs::write(worktree.join("unrepresented.txt"), "local\n").unwrap();
        git(&worktree, &["add", "unrepresented.txt"]);
        git(&worktree, &["commit", "-qm", "unrepresented"]);
        broker
            .close_abandoning_unpushed(abandoned.id, "fixture backlog owner")
            .unwrap();

        let cache = worktree.join("target");
        std::fs::create_dir_all(&cache).unwrap();
        std::fs::write(cache.join("CACHEDIR.TAG"), "Signature: 8a477f597d28d172\n").unwrap();
        std::fs::write(cache.join("payload"), b"known ignored cache").unwrap();
        assert!(cache.join("CACHEDIR.TAG").is_file());

        let disposable = broker
            .start_worktree("ignored-free closed checkout", None)
            .unwrap();
        let disposable_worktree = PathBuf::from(&disposable.worktree_path);
        broker.close(disposable.id).unwrap();
        broker
            .artifact_sweep_meta_set(ARTIFACT_SWEEP_STAMP_KEY, &now_ms().to_string())
            .unwrap();
        let policy = load_retention_policy(&root).unwrap();
        let skipped = broker
            .sweep_artifacts_autonomously(&policy, ArtifactSweepScope::Inline)
            .unwrap();
        assert!(
            skipped.auto_cleanup.is_none(),
            "strict inline mode must preserve the normal cadence"
        );
        assert!(disposable_worktree.exists());
        assert!(cache.join("payload").exists());
        let strict_report = broker.gc_sweep_artifacts().unwrap();
        assert!(
            !disposable_worktree.exists(),
            "strict mode must still remove an eligible ignored-free checkout: {strict_report:#?}"
        );
        assert!(strict_report.auto_cleanup.as_ref().is_some_and(|report| {
            report
                .removed
                .iter()
                .any(|removed| removed.sessions.contains(&disposable.id))
        }));
        assert_eq!(
            strict_report.directories_reclaimed, 0,
            "strict policy must suppress the real autonomous artifact sweep"
        );
        assert!(cache.join("payload").is_file());
        assert!(worktree.join("unrepresented.txt").is_file());
        assert!(worktree.join("README.md").is_file());

        std::fs::write(
            root.join(".aethyme/config.toml"),
            "[cleanup]\nstrict = false\n",
        )
        .unwrap();
        let disposable_report = broker.gc_sweep_artifacts().unwrap();
        assert_eq!(
            disposable_report.directories_reclaimed, 1,
            "the same eligible ignored target should be reclaimed after strict is disabled"
        );
        assert!(!cache.exists());
        assert!(
            worktree.join("unrepresented.txt").is_file(),
            "artifact reclamation must leave the checkout protected by its unrepresented commit"
        );
        assert!(worktree.join("README.md").is_file());
    }

    #[test]
    fn automatic_continuation_pass_records_its_step_spans() {
        let temporary = tempfile::tempdir().unwrap();
        let root = temporary.path().join("repository");
        std::fs::create_dir_all(&root).unwrap();
        git(&root, &["init", "-q", "-b", "main"]);
        std::fs::write(root.join(".gitignore"), "/.aethyme/\n/target/\n").unwrap();
        std::fs::write(root.join("README.md"), "fixture\n").unwrap();
        git(&root, &["add", ".gitignore", "README.md"]);
        git(&root, &["commit", "-qm", "fixture"]);
        git(&root, &["remote", "add", "origin", "."]);
        git(
            &root,
            &["fetch", "-q", "origin", "main:refs/remotes/origin/main"],
        );
        git(&root, &["remote", "set-head", "origin", "main"]);
        std::fs::create_dir_all(root.join(".aethyme")).unwrap();
        std::fs::write(
            root.join(".aethyme/broker.toml"),
            "[retention]\nclosed_worktrees_days = 30\nclosed_worktree_grace_hours = 0\nauto_cleanup_worktrees_on_finish = false\nartifact_reclaim_days = 0\nartifact_sweep_budget_ms = 5000\nartifact_sweep_interval_hours = 1\n",
        )
        .unwrap();
        let storage = crate::test_storage::TestStorage::new();
        let mut broker = storage.open(&root).unwrap();
        let session = broker.start_worktree("span fixture", None).unwrap();
        let worktree = PathBuf::from(&session.worktree_path);
        broker.close(session.id).unwrap();
        let cache = worktree.join("target");
        std::fs::create_dir_all(&cache).unwrap();
        std::fs::write(cache.join("CACHEDIR.TAG"), "Signature: 8a477f597d28d172\n").unwrap();
        std::fs::write(cache.join("payload"), b"cache").unwrap();
        let policy = load_retention_policy(&root).unwrap();

        let recorder = crate::phase_telemetry::Recorder::default();
        let installed = crate::phase_telemetry::install(recorder.clone());
        broker
            .sweep_artifacts_autonomously(&policy, ArtifactSweepScope::AutomaticContinuation)
            .unwrap();
        drop(installed);

        let counts = recorder.totals().1;
        for name in [
            "artifact_sweep_cache_bindings",
            "artifact_sweep_cache_recovery",
            "artifact_sweep_session_page",
            "artifact_sweep_sessions_visited",
            "artifact_sweep_ownership_proof",
            "artifact_sweep_git_discover",
            "artifact_sweep_artifact_walk",
            "artifact_sweep_git_ignore_check",
        ] {
            assert!(
                counts.get(name).is_some_and(|count| *count > 0),
                "{name} was not recorded: {counts:?}"
            );
        }
    }

    #[test]
    fn interrupted_tree_reports_entries_unlinked_before_its_cursor_stalls() {
        let tmp = tempfile::tempdir().unwrap();
        let cache = tmp.path().join("target");
        // An expired budget may unlink one flat leaf, but must not descend
        // into an arbitrary directory chain before checking that budget.
        std::fs::create_dir_all(&cache).unwrap();
        std::fs::write(cache.join("first"), b"first").unwrap();
        std::fs::write(cache.join("second"), b"second").unwrap();

        let (outcome, entries_reclaimed) =
            super::tree_removal::remove_condemned_tree_with_progress(
                &cache,
                None,
                Some(Instant::now()),
            )
            .unwrap();

        assert_eq!(outcome, TreeRemoval::Interrupted);
        assert_eq!(
            entries_reclaimed, 1,
            "report the single successful unlink before the expired budget stops this pass"
        );
        assert_eq!(std::fs::read_dir(&cache).unwrap().count(), 1);
        assert!(cache.exists(), "the interrupted cache remains resumable");
    }

    #[test]
    fn writable_open_inline_spacing_uses_the_shortest_cadence() {
        use crate::disk_headroom::SweepUrgency::{Pressured, Routine};

        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        git(root, &["init", "-q", "-b", "main"]);
        git(root, &["commit", "--allow-empty", "-qm", "fixture"]);
        let storage = crate::test_storage::TestStorage::new();
        let mut broker = storage.open(root).unwrap();
        let policy = load_retention_policy(root).unwrap();
        let now = now_ms();
        for (key, window) in [
            (
                ARTIFACT_SWEEP_STAMP_KEY,
                i64::from(policy.artifact_sweep_interval_hours) * 3_600_000,
            ),
            (ARTIFACT_SWEEP_PROGRESS_KEY, INLINE_PARTIAL_PASS_SPACING_MS),
        ] {
            let threshold = now - window / Pressured.interval_divisor();
            broker
                .artifact_sweep_meta_set(key, &(threshold + 1).to_string())
                .unwrap();
            assert!(
                broker
                    .inline_artifact_sweep_is_spaced(&policy, now, Pressured)
                    .unwrap()
            );

            broker
                .artifact_sweep_meta_set(key, &threshold.to_string())
                .unwrap();
            assert!(
                !broker
                    .inline_artifact_sweep_is_spaced(&policy, now, Pressured)
                    .unwrap()
            );
            assert!(
                broker
                    .inline_artifact_sweep_is_spaced(&policy, now, Routine)
                    .unwrap()
            );

            broker.artifact_sweep_meta_set(key, "0").unwrap();
        }
        assert!(
            !broker
                .inline_artifact_sweep_is_spaced(&policy, now, Pressured)
                .unwrap()
        );
    }

    #[test]
    fn inline_partial_cache_removal_respects_spacing_and_resumes_afterward() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        git(root, &["init", "-q", "-b", "main"]);
        std::fs::write(root.join("README.md"), "fixture\n").unwrap();
        std::fs::write(root.join(".gitignore"), "/.aethyme/\n/target/\n").unwrap();
        git(root, &["add", "README.md", ".gitignore"]);
        git(root, &["commit", "-qm", "fixture"]);
        std::fs::create_dir_all(root.join(".aethyme")).unwrap();
        std::fs::write(
            root.join(".aethyme/broker.toml"),
            "[retention]\nclosed_worktrees_days = 30\nclosed_worktree_grace_hours = 0\nartifact_reclaim_days = 0\nartifact_sweep_budget_ms = 0\nartifact_sweep_interval_hours = 1\n",
        )
        .unwrap();
        let storage = crate::test_storage::TestStorage::new();
        let mut broker = storage.open(root).unwrap();

        let session = broker
            .start_worktree("partial cache fixture", None)
            .unwrap();
        let worktree = PathBuf::from(&session.worktree_path);
        std::fs::write(worktree.join("landed.txt"), "landed\n").unwrap();
        git(&worktree, &["add", "landed.txt"]);
        git(&worktree, &["commit", "-qm", "landed"]);
        // Land it on the local default branch: this fixture has no remote,
        // and the sweep below must see the same repository it always has.
        git(root, &["merge", "-q", "--ff-only", &session.branch]);
        assert!(
            broker
                .finish_with_options(
                    session.id,
                    crate::FinishOptions {
                        keep_worktree: true,
                    },
                )
                .unwrap()
                .closed
        );

        let cache = worktree.join("target");
        std::fs::create_dir_all(&cache).unwrap();
        std::fs::write(cache.join("CACHEDIR.TAG"), "Signature: 8a477f597d28d172\n").unwrap();
        std::fs::write(cache.join("first"), b"first").unwrap();
        std::fs::write(cache.join("second"), b"second").unwrap();
        let cache_key = cache.canonicalize().unwrap().to_string_lossy().into_owned();

        std::fs::write(
            root.join(".aethyme/broker.toml"),
            "[retention]\nclosed_worktrees_days = 30\nclosed_worktree_grace_hours = 0\nartifact_reclaim_days = 0\nartifact_sweep_budget_ms = 5000\nartifact_sweep_interval_hours = 1\n",
        )
        .unwrap();
        let policy = load_retention_policy(root).unwrap();
        let (partial, entries_reclaimed) = {
            let _interrupt_after_first_unlink =
                ArtifactSweepTestMutationInterrupt::after_first_unlink(&cache);
            broker
                .sweep_artifacts_autonomously_with_test_deadlines(
                    &policy,
                    ArtifactSweepScope::Inline,
                    Instant::now() + Duration::from_secs(30),
                    Instant::now() + Duration::from_secs(30),
                )
                .unwrap()
        };
        assert!(
            !partial.complete,
            "an interrupted removal is not a full lap"
        );
        assert_eq!(entries_reclaimed, 1);
        assert!(cache.join("CACHEDIR.TAG").is_file(), "the witness remains");
        let queued = decode_interrupted_paths(
            broker
                .artifact_sweep_meta_get(ARTIFACT_SWEEP_INTERRUPTED_KEY)
                .unwrap()
                .as_deref(),
        )
        .unwrap();
        assert_eq!(queued, vec![cache_key.clone()]);
        let partial_stamp = broker
            .artifact_sweep_meta_get(ARTIFACT_SWEEP_PROGRESS_KEY)
            .unwrap()
            .expect("the incomplete inline pass records its spacing stamp");
        assert_ne!(partial_stamp, "0");

        let entries_after_partial = std::fs::read_dir(&cache).unwrap().count();
        assert_eq!(entries_after_partial, 2);
        assert!(cache.join("first").exists() || cache.join("second").exists());
        let (_, spaced_entries) = broker
            .sweep_artifacts_autonomously_with_test_deadlines(
                &policy,
                ArtifactSweepScope::Inline,
                Instant::now() + Duration::from_secs(30),
                Instant::now() + Duration::from_secs(30),
            )
            .unwrap();
        assert_eq!(spaced_entries, 0, "spacing prevents an immediate retry");
        assert_eq!(
            std::fs::read_dir(&cache).unwrap().count(),
            entries_after_partial,
            "the queued cache is untouched inside the spacing interval"
        );
        assert_eq!(
            broker
                .artifact_sweep_meta_get(ARTIFACT_SWEEP_INTERRUPTED_KEY)
                .unwrap()
                .as_deref(),
            Some(cache_key.as_str()),
            "the partial path remains queued while the retry is spaced"
        );

        // Advance only the persisted schedule marker; the per-unlink hook
        // forced the partial deletion deterministically without sleeping.
        broker
            .artifact_sweep_meta_set(ARTIFACT_SWEEP_PROGRESS_KEY, "0")
            .unwrap();
        let (resumed, resumed_entries) = broker
            .sweep_artifacts_autonomously_with_test_deadlines(
                &policy,
                ArtifactSweepScope::Inline,
                Instant::now() + Duration::from_secs(30),
                Instant::now() + Duration::from_secs(30),
            )
            .unwrap();
        assert!(resumed.complete, "the eligible retry finishes the cache");
        assert!(resumed_entries > 0);
        assert!(!cache.exists());
        assert!(
            worktree.join("landed.txt").is_file(),
            "the checkout remains"
        );
        assert_eq!(
            broker
                .artifact_sweep_meta_get(ARTIFACT_SWEEP_INTERRUPTED_KEY)
                .unwrap()
                .as_deref(),
            Some(""),
            "completion clears the durable interrupted-path queue"
        );
        assert_eq!(
            broker
                .artifact_sweep_meta_get(ARTIFACT_SWEEP_PROGRESS_KEY)
                .unwrap()
                .as_deref(),
            Some("0")
        );
    }

    #[test]
    fn an_automatic_recovery_request_advances_its_durable_generation() {
        let tmp = tempfile::tempdir().unwrap();
        git(tmp.path(), &["init", "-q", "-b", "main"]);
        std::fs::write(tmp.path().join("README.md"), "fixture\n").unwrap();
        git(tmp.path(), &["add", "README.md"]);
        git(tmp.path(), &["commit", "-qm", "init"]);
        let storage = crate::test_storage::TestStorage::new();
        let mut broker = storage.open(tmp.path()).unwrap();

        let prior_generation = broker
            .artifact_sweep_meta_get(ARTIFACT_SWEEP_RECOVERY_REQUESTED_KEY)
            .unwrap()
            .and_then(|value| value.parse::<i64>().ok())
            .unwrap_or(0);
        broker.persist_artifact_sweep_recovery_request().unwrap();
        assert!(broker.artifact_sweep_recovery_requested().unwrap());
        let first = broker
            .artifact_sweep_meta_get(ARTIFACT_SWEEP_RECOVERY_REQUESTED_KEY)
            .unwrap();
        let first_generation = first.as_ref().unwrap().parse::<i64>().unwrap();
        assert!(
            first_generation > prior_generation,
            "a fresh request advances any generation produced during startup"
        );
        broker.persist_artifact_sweep_recovery_request().unwrap();
        let second = broker
            .artifact_sweep_meta_get(ARTIFACT_SWEEP_RECOVERY_REQUESTED_KEY)
            .unwrap();
        let second_generation = second.unwrap().parse::<i64>().unwrap();
        assert!(
            second_generation > first_generation,
            "a later pressure request must not be erased by a worker finishing an older lap"
        );
    }

    /// This test-harness fixture is invoked in child processes by
    /// `detached_worker_survives_its_launcher_and_resumes_after_a_crash`.
    /// It deliberately exercises the real advisory lock, metadata store, and
    /// cache-tree remover without resolving or launching an installed broker.
    // The test-only launcher holds its owned process group until the parent
    // tears it down. Its grandchild worker uses the same process-group setup
    // as the installed continuation command and must survive that teardown.
    #[test]
    #[allow(clippy::zombie_processes)]
    fn detached_artifact_worker_child_fixture() {
        let Ok(mode) = std::env::var(DETACHED_FIXTURE_MODE_ENV) else {
            return;
        };
        let root = PathBuf::from(std::env::var_os(DETACHED_FIXTURE_ROOT_ENV).unwrap());
        match mode.as_str() {
            "setup" => {
                let mut broker = open_detached_fixture_broker(&root);
                broker.ensure_artifact_sweep_namespace().unwrap();
                let closed = broker.start_worktree("closed cache fixture", None).unwrap();
                let closed_worktree = PathBuf::from(&closed.worktree_path);
                std::fs::write(closed_worktree.join("landed.txt"), "landed\n").unwrap();
                git(&closed_worktree, &["add", "landed.txt"]);
                git(&closed_worktree, &["commit", "-qm", "landed"]);
                aethyme_testkit::land_as_pull_request(
                    broker.main_root(),
                    &closed.branch,
                    aethyme_testkit::MergeStyle::MergeCommit,
                );
                assert!(
                    broker
                        .finish_with_options(
                            closed.id,
                            crate::FinishOptions {
                                keep_worktree: true,
                            },
                        )
                        .unwrap()
                        .closed
                );

                let active = broker.start_worktree("active cache fixture", None).unwrap();
                let active_worktree = PathBuf::from(&active.worktree_path);
                let closed_cache = closed_worktree.join("target");
                // Flat leaves make the deliberate zero-budget crash deterministic:
                // one leaf is removed before interruption; directory descent
                // remains forbidden after the deadline has already expired.
                std::fs::create_dir_all(&closed_cache).unwrap();
                std::fs::write(
                    closed_cache.join("CACHEDIR.TAG"),
                    "Signature: 8a477f597d28d172\n",
                )
                .unwrap();
                for index in 0..128 {
                    std::fs::write(
                        closed_cache.join(format!("entry-{index:03}")),
                        vec![b'x'; 4096],
                    )
                    .unwrap();
                }
                let active_cache = active_worktree.join("target");
                std::fs::create_dir_all(active_cache.join("debug")).unwrap();
                std::fs::write(
                    active_cache.join("CACHEDIR.TAG"),
                    "Signature: 8a477f597d28d172\n",
                )
                .unwrap();
                std::fs::write(active_cache.join("debug/keep.txt"), "live cache\n").unwrap();
                let idle = broker
                    .start_worktree("idle open cache fixture", None)
                    .unwrap();
                let idle_worktree = PathBuf::from(&idle.worktree_path);
                let idle_cache = idle_worktree.join("target");
                let nested = idle_cache.join("debug/incremental/hash");
                std::fs::create_dir_all(&nested).unwrap();
                std::fs::write(
                    idle_cache.join("CACHEDIR.TAG"),
                    "Signature: 8a477f597d28d172\n",
                )
                .unwrap();
                let old_time = SystemTime::now() - Duration::from_secs(48 * 60 * 60);
                let old_cache_paths = [
                    idle_cache.clone(),
                    idle_cache.join("CACHEDIR.TAG"),
                    idle_cache.join("debug"),
                ];
                for path in &old_cache_paths {
                    std::fs::File::open(path)
                        .unwrap()
                        .set_modified(old_time)
                        .unwrap();
                }
                std::fs::write(nested.join("fresh.bin"), b"recent deep write").unwrap();
                let quiet_since = now_ms() - 48 * 60 * 60 * 1000;
                broker
                    .store()
                    .connection_mut()
                    .execute(
                        "UPDATE sessions SET created_at = ?2, last_activity_at = ?2 WHERE id = ?1",
                        rusqlite::params![idle.id, quiet_since],
                    )
                    .unwrap();
                if let Some(name) = idle_worktree.file_name() {
                    for file in ["index", "HEAD"] {
                        let path = root.join(".git/worktrees").join(name).join(file);
                        if path.exists() {
                            std::fs::File::open(path)
                                .unwrap()
                                .set_modified(old_time)
                                .unwrap();
                        }
                    }
                }
                for (name, value) in [
                    ("closed-worktree", closed.worktree_path.as_str()),
                    ("active-worktree", active.worktree_path.as_str()),
                    ("idle-worktree", idle.worktree_path.as_str()),
                    ("closed-branch", closed.branch.as_str()),
                ] {
                    std::fs::write(detached_fixture_marker(&root, name), value).unwrap();
                }
                std::fs::write(
                    detached_fixture_marker(&root, "closed-session-id"),
                    closed.id.to_string(),
                )
                .unwrap();
                drop(broker);
            }
            "contend" => {
                assert!(
                    try_artifact_sweep_worker_lock(&root).unwrap().is_none(),
                    "a second process must not enter while the singleton lock is held"
                );
                std::fs::write(
                    detached_fixture_marker(&root, "contender-blocked"),
                    b"blocked",
                )
                .unwrap();
            }
            "launch-crash-child" => {
                let mut command = detached_fixture_command(&root, "crash-child");
                configure_artifact_worker_process_group(&mut command);
                let mut child = command.spawn().unwrap();
                std::fs::write(
                    detached_fixture_marker(&root, "child-pid"),
                    child.id().to_string(),
                )
                .unwrap();
                if !wait_for_fixture_marker(
                    &detached_fixture_marker(&root, "child-ready"),
                    Duration::from_secs(10),
                ) {
                    let _ = child.kill();
                    let _ = child.wait();
                    panic!("detached child did not acquire its worker lock");
                }
                // Keep this process, and therefore its process group, live
                // until the parent test cancels that exact owned group. If
                // the worker didn't get its own group, teardown kills it too.
                #[cfg(unix)]
                assert!(wait_for_fixture_marker(
                    &detached_fixture_marker(&root, "launcher-release"),
                    Duration::from_secs(20),
                ));
            }
            "crash-child" => {
                let lock = acquire_artifact_sweep_worker_lock(&root).unwrap();
                let mut broker = open_detached_fixture_broker(&root);
                std::fs::write(detached_fixture_marker(&root, "child-ready"), b"ready").unwrap();
                assert!(wait_for_fixture_marker(
                    &detached_fixture_marker(&root, "parent-exited"),
                    Duration::from_secs(20),
                ));

                let closed_worktree = PathBuf::from(
                    std::fs::read_to_string(detached_fixture_marker(&root, "closed-worktree"))
                        .unwrap(),
                );
                let active_worktree = PathBuf::from(
                    std::fs::read_to_string(detached_fixture_marker(&root, "active-worktree"))
                        .unwrap(),
                );
                let idle_worktree = PathBuf::from(
                    std::fs::read_to_string(detached_fixture_marker(&root, "idle-worktree"))
                        .unwrap(),
                );
                let closed_session_id =
                    std::fs::read_to_string(detached_fixture_marker(&root, "closed-session-id"))
                        .unwrap()
                        .trim()
                        .parse::<i64>()
                        .unwrap();
                let cache = closed_worktree.join("target");
                let active_cache = active_worktree.join("target");
                let idle_cache = idle_worktree.join("target");
                assert!(cache.is_dir());
                assert!(active_cache.join("debug/keep.txt").is_file());
                assert!(
                    idle_cache
                        .join("debug/incremental/hash/fresh.bin")
                        .is_file()
                );
                let session = broker.store().session(closed_session_id).unwrap();
                assert!(
                    broker
                        .store()
                        .cleaned_sessions()
                        .unwrap()
                        .iter()
                        .any(|closed| closed.id == closed_session_id)
                );
                assert!(broker.is_broker_owned_worktree(&session, &closed_worktree));
                let policy = load_retention_policy(broker.main_root()).unwrap();
                let mut entries_reclaimed: usize = 0;
                {
                    let _interrupt_after_first_unlink =
                        ArtifactSweepTestMutationInterrupt::after_first_unlink(&cache);
                    broker
                        .run_artifact_sweep_recovery_worker_loop(
                            &policy,
                            77,
                            Some(1),
                            None,
                            |broker, policy, _remaining| {
                                let result = broker
                                    .sweep_artifacts_autonomously_with_test_deadlines(
                                        policy,
                                        ArtifactSweepScope::AutomaticContinuation,
                                        Instant::now() + Duration::from_secs(5),
                                        Instant::now() + Duration::from_secs(30),
                                    );
                                if let Ok((_, count)) = &result {
                                    entries_reclaimed = *count;
                                }
                                result
                            },
                        )
                        .unwrap();
                }
                assert!(
                    entries_reclaimed > 0,
                    "the detached cache-only child must make filesystem progress"
                );
                assert_eq!(
                    broker
                        .artifact_sweep_meta_get(ARTIFACT_SWEEP_RECOVERY_COMPLETED_KEY)
                        .unwrap()
                        .as_deref(),
                    Some("0"),
                    "an incomplete worker pass must not advance the completed generation"
                );
                assert!(
                    cache.is_dir(),
                    "partial cache deletion must remain resumable"
                );
                let queued_after_partial = decode_interrupted_paths(
                    broker
                        .artifact_sweep_meta_get(ARTIFACT_SWEEP_INTERRUPTED_KEY)
                        .unwrap()
                        .as_deref(),
                )
                .unwrap();
                assert!(queued_after_partial.contains(&cache.to_string_lossy().into_owned()));
                assert!(active_cache.is_dir(), "a live session cache is protected");
                assert!(
                    idle_cache
                        .join("debug/incremental/hash/fresh.bin")
                        .is_file(),
                    "an idle open cache with a deep write stays protected"
                );

                std::fs::write(
                    detached_fixture_marker(&root, "child-progress"),
                    entries_reclaimed.to_string(),
                )
                .unwrap();
                drop(broker);
                drop(lock);
                // Model a process crash after durable progress was recorded.
                // The request and cursor intentionally remain outstanding.
                std::process::exit(86);
            }
            "resume-child" => {
                let lock = acquire_artifact_sweep_worker_lock(&root).unwrap();
                let mut broker = open_detached_fixture_broker(&root);
                let closed_worktree = PathBuf::from(
                    std::fs::read_to_string(detached_fixture_marker(&root, "closed-worktree"))
                        .unwrap(),
                );
                let active_worktree = PathBuf::from(
                    std::fs::read_to_string(detached_fixture_marker(&root, "active-worktree"))
                        .unwrap(),
                );
                let idle_worktree = PathBuf::from(
                    std::fs::read_to_string(detached_fixture_marker(&root, "idle-worktree"))
                        .unwrap(),
                );
                let closed_session_id =
                    std::fs::read_to_string(detached_fixture_marker(&root, "closed-session-id"))
                        .unwrap();
                let cache = closed_worktree.join("target");
                let active_cache = active_worktree.join("target");
                let idle_cache = idle_worktree.join("target");
                {
                    let requested = broker
                        .artifact_sweep_meta_get(ARTIFACT_SWEEP_RECOVERY_REQUESTED_KEY)
                        .unwrap()
                        .unwrap();
                    assert_eq!(requested, "77");
                    assert_eq!(
                        broker
                            .artifact_sweep_meta_get(ARTIFACT_SWEEP_CURSOR_KEY)
                            .unwrap()
                            .as_deref(),
                        Some(closed_session_id.trim()),
                        "the restart must see the saved session cursor"
                    );
                    assert_eq!(
                        broker
                            .artifact_sweep_meta_get(ARTIFACT_SWEEP_INTERRUPTED_KEY)
                            .unwrap()
                            .as_deref(),
                        Some(cache.to_string_lossy().as_ref()),
                        "the restart must see the interrupted cache path"
                    );
                }

                let policy = load_retention_policy(broker.main_root()).unwrap();
                let mut entries_reclaimed: usize = 0;
                broker
                    .run_artifact_sweep_recovery_worker_loop(
                        &policy,
                        77,
                        None,
                        None,
                        |broker, policy, remaining| {
                            let deadline = remaining.map(|remaining| Instant::now() + remaining);
                            let result = broker.sweep_artifacts_autonomously_with_deadline(
                                policy,
                                ArtifactSweepScope::AutomaticContinuation,
                                deadline,
                            );
                            if let Ok((_, count)) = &result {
                                entries_reclaimed = entries_reclaimed.saturating_add(*count);
                            }
                            result
                        },
                    )
                    .unwrap();
                assert!(entries_reclaimed > 0);
                assert!(!cache.exists(), "the closed session cache is reclaimed");
                assert!(active_cache.join("debug/keep.txt").is_file());
                assert!(
                    idle_cache
                        .join("debug/incremental/hash/fresh.bin")
                        .is_file(),
                    "the idle open cache remains protected after recovery"
                );
                assert!(closed_worktree.is_dir(), "the retained checkout survives");
                assert!(GitRepo::discover(&closed_worktree).is_ok());
                let branch =
                    std::fs::read_to_string(detached_fixture_marker(&root, "closed-branch"))
                        .unwrap();
                assert!(
                    std::process::Command::new("git")
                        .args([
                            "show-ref",
                            "--verify",
                            &format!("refs/heads/{}", branch.trim()),
                        ])
                        .current_dir(&root)
                        .status()
                        .unwrap()
                        .success(),
                    "cache-only continuation must preserve the closed session branch"
                );
                let requested = broker
                    .artifact_sweep_meta_get(ARTIFACT_SWEEP_RECOVERY_REQUESTED_KEY)
                    .unwrap()
                    .unwrap();
                assert_eq!(
                    broker
                        .artifact_sweep_meta_get(ARTIFACT_SWEEP_RECOVERY_COMPLETED_KEY)
                        .unwrap()
                        .as_deref(),
                    Some(requested.as_str()),
                    "the worker loop advances the generation after a complete lap"
                );
                std::fs::write(
                    detached_fixture_marker(&root, "child-resumed"),
                    entries_reclaimed.to_string(),
                )
                .unwrap();
                drop(broker);
                drop(lock);
            }
            other => panic!("unknown detached worker fixture mode {other:?}"),
        }
    }

    #[cfg(unix)]
    #[test]
    fn artifact_worker_lock_refuses_hard_links_without_mutating_the_target() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path();
        let run = root.join(".aethyme/run");
        std::fs::create_dir_all(&run).unwrap();
        let protected = root.join("protected-data");
        std::fs::write(&protected, b"keep this file intact\n").unwrap();
        let lock_path = run.join("gc-artifact-worker.lock");
        std::fs::hard_link(&protected, &lock_path).unwrap();

        assert!(artifact_sweep_worker_lock_file(root).is_err());
        assert_eq!(
            std::fs::read(&protected).unwrap(),
            b"keep this file intact\n",
            "the worker must never truncate a hard-linked target"
        );
    }

    #[test]
    fn detached_worker_survives_its_launcher_and_resumes_after_a_crash() {
        let tmp = tempfile::tempdir().unwrap();
        let root_path = tmp.path().canonicalize().unwrap();
        let root = root_path.as_path();
        git(root, &["init", "-q", "-b", "main"]);
        std::fs::write(root.join("README.md"), "fixture\n").unwrap();
        std::fs::write(root.join(".gitignore"), "/.aethyme/\n/target/\n").unwrap();
        git(root, &["add", "README.md", ".gitignore"]);
        git(root, &["commit", "-qm", "fixture"]);
        std::fs::create_dir_all(root.join(".aethyme")).unwrap();
        std::fs::write(
            root.join(".aethyme/broker.toml"),
            "[retention]\nclosed_worktrees_days = 30\nclosed_worktree_grace_hours = 0\nartifact_reclaim_days = 0\nartifact_sweep_budget_ms = 5000\nartifact_sweep_interval_hours = 24\nidle_session_artifact_hours = 24\n",
        )
        .unwrap();
        std::fs::create_dir_all(root.join(".aethyme/test-worker")).unwrap();

        let worktree_root = tempfile::tempdir().unwrap();
        let host_state = tempfile::tempdir().unwrap();
        let host_cache = tempfile::tempdir().unwrap();
        let preparation_cache = tempfile::tempdir().unwrap();
        for (name, path) in [
            ("worktree-root", worktree_root.path()),
            ("host-state", host_state.path()),
            ("host-cache", host_cache.path()),
            ("preparation-cache", preparation_cache.path()),
        ] {
            let path = path.canonicalize().unwrap();
            let path = if name == "worktree-root" {
                let selected = path.join("worktrees");
                assert!(!selected.exists());
                selected
            } else {
                path
            };
            std::fs::write(
                detached_fixture_marker(root, name),
                path.to_string_lossy().as_ref(),
            )
            .unwrap();
        }
        // Seed a valid operator-authorized journal before the fixture child
        // opens the broker in worker mode. Broker::open must return through
        // the worker-only early exit without resuming or rewriting it.
        let journal_path = root.join(".aethyme/gc-journal.json");
        let journal_before = {
            let mut broker = open_detached_fixture_broker(root);
            let journal = GcJournal::from(broker.gc_plan().unwrap());
            write_journal(&journal_path, &journal).unwrap();
            std::fs::read(&journal_path).unwrap()
        };
        let setup = detached_fixture_command(root, "setup").status().unwrap();
        assert!(setup.success());
        assert_eq!(
            std::fs::read(&journal_path).unwrap(),
            journal_before,
            "Broker::open in detached worker mode must leave operator GC journals untouched"
        );
        let closed_worktree = PathBuf::from(
            std::fs::read_to_string(detached_fixture_marker(root, "closed-worktree")).unwrap(),
        );
        let active_worktree = PathBuf::from(
            std::fs::read_to_string(detached_fixture_marker(root, "active-worktree")).unwrap(),
        );
        let closed_cache = closed_worktree.join("target");
        let active_cache = active_worktree.join("target");

        {
            let namespace = detached_fixture_namespace(root);
            let store = detached_fixture_store(root);
            store
                .meta_set(
                    &scoped_artifact_sweep_key(&namespace, ARTIFACT_SWEEP_RECOVERY_REQUESTED_KEY),
                    "77",
                )
                .unwrap();
            store
                .meta_set(
                    &scoped_artifact_sweep_key(&namespace, ARTIFACT_SWEEP_RECOVERY_COMPLETED_KEY),
                    "0",
                )
                .unwrap();
            store
                .meta_set(
                    &scoped_artifact_sweep_key(&namespace, ARTIFACT_SWEEP_CURSOR_KEY),
                    "0",
                )
                .unwrap();
            store
                .meta_set(
                    &scoped_artifact_sweep_key(&namespace, ARTIFACT_SWEEP_PROGRESS_KEY),
                    "1",
                )
                .unwrap();
            store
                .meta_set(
                    &scoped_artifact_sweep_key(&namespace, ARTIFACT_SWEEP_INTERRUPTED_KEY),
                    "",
                )
                .unwrap();
        }
        let cache_entries_before = std::fs::read_dir(&closed_cache).unwrap().count();

        // Hold the OS lock in this process and prove a separate test-binary
        // process cannot enter its cache-only section.
        let held_lock = acquire_artifact_sweep_worker_lock(root).unwrap();
        let contender = detached_fixture_command(root, "contend").status().unwrap();
        assert!(contender.success());
        assert_eq!(
            std::fs::read(detached_fixture_marker(root, "contender-blocked")).unwrap(),
            b"blocked"
        );
        assert_eq!(
            std::fs::read_dir(&closed_cache).unwrap().count(),
            cache_entries_before
        );
        drop(held_lock);

        // Run the worker launcher as a supervised user command. The real
        // cleanup watcher tears down that owned group after the command and
        // supervisor exit; the worker must use the production process-group
        // configuration to survive it.
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt as _;
            let executable = std::env::current_exe().unwrap();
            let command_text = "exec \"$AETHYME_TEST_DETACHED_GC_EXECUTABLE\" --exact gc::tests::detached_artifact_worker_child_fixture --nocapture --quiet";
            let log_path = root.join(".aethyme/test-worker/agent-supervisor.log");
            let log = std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(log_path)
                .unwrap();
            let (mut supervisor_command, nonce) =
                crate::agent_supervisor::process(command_text, root, &log, None).unwrap();
            supervisor_command
                .current_dir(root)
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(log)
                .env(DETACHED_FIXTURE_MODE_ENV, "launch-crash-child")
                .env(DETACHED_FIXTURE_ROOT_ENV, root)
                .env("AETHYME_TEST_DETACHED_GC_EXECUTABLE", executable)
                .process_group(0);
            let mut supervisor = supervisor_command.spawn().unwrap();
            let supervisor_group = i32::try_from(supervisor.id()).unwrap();
            crate::agent_supervisor::await_ready(supervisor.stdout.as_mut().unwrap(), &nonce)
                .unwrap();
            supervisor.stdout.take();
            writeln!(
                supervisor.stdin.take().unwrap(),
                "{}",
                crate::agent_supervisor::GO
            )
            .unwrap();
            assert!(wait_for_fixture_marker(
                &detached_fixture_marker(root, "child-ready"),
                Duration::from_secs(10),
            ));
            std::fs::write(
                detached_fixture_marker(root, "launcher-release"),
                b"release",
            )
            .unwrap();
            assert!(supervisor.wait().unwrap().success());
            let group_deadline = Instant::now() + Duration::from_secs(5);
            loop {
                // SAFETY: signal zero only probes the captured positive child
                // process-group ID and never delivers a signal after its leader
                // is reaped. ESRCH proves teardown; EPERM (on macOS, a group
                // whose last member is still exiting or a zombie) and EINTR
                // prove nothing and are polled until the deadline; other
                // errors refuse.
                let result = unsafe { libc::kill(-supervisor_group, 0) };
                if result == -1 {
                    let error = std::io::Error::last_os_error();
                    match error.raw_os_error() {
                        Some(libc::ESRCH) => break,
                        Some(libc::EINTR | libc::EPERM) => {}
                        _ => panic!("could not prove supervisor group teardown: {error}"),
                    }
                }
                assert!(
                    Instant::now() < group_deadline,
                    "supervisor process group remained after its cleanup watcher completed"
                );
                std::thread::sleep(Duration::from_millis(10));
            }
        }
        #[cfg(not(unix))]
        {
            let launcher = detached_fixture_command(root, "launch-crash-child")
                .status()
                .unwrap();
            assert!(launcher.success());
        }
        std::fs::write(detached_fixture_marker(root, "parent-exited"), b"exited").unwrap();
        assert!(wait_for_fixture_marker(
            &detached_fixture_marker(root, "child-progress"),
            Duration::from_secs(10),
        ));
        assert!(wait_for_fixture_marker(
            &detached_fixture_marker(root, "child-pid"),
            Duration::from_secs(1),
        ));
        #[cfg(unix)]
        let child_pid = std::fs::read_to_string(detached_fixture_marker(root, "child-pid"))
            .unwrap()
            .parse::<u32>()
            .unwrap();

        // The crash marker is only written after SQLite progress is durable;
        // wait for the child's advisory lock to be released before restart.
        let lock_deadline = Instant::now() + Duration::from_secs(10);
        let released_lock = loop {
            if Instant::now() >= lock_deadline {
                panic!("crashed worker did not release its singleton lock");
            }
            match try_artifact_sweep_worker_lock(root).unwrap() {
                Some(lock) => break lock,
                None => std::thread::sleep(Duration::from_millis(20)),
            }
        };
        drop(released_lock);
        #[cfg(unix)]
        {
            let exit_deadline = Instant::now() + Duration::from_secs(5);
            while fixture_process_is_alive(child_pid) && Instant::now() < exit_deadline {
                std::thread::sleep(Duration::from_millis(20));
            }
            assert!(
                !fixture_process_is_alive(child_pid),
                "the interrupted worker must exit instead of remaining detached forever"
            );
        }
        let partially_remaining = std::fs::read_dir(&closed_cache).unwrap().count();
        assert!(partially_remaining < cache_entries_before && partially_remaining > 0);
        assert!(active_cache.join("debug/keep.txt").is_file());
        {
            let namespace = detached_fixture_namespace(root);
            let store = detached_fixture_store(root);
            assert_eq!(
                store
                    .meta_get(&scoped_artifact_sweep_key(
                        &namespace,
                        ARTIFACT_SWEEP_RECOVERY_REQUESTED_KEY,
                    ))
                    .unwrap()
                    .as_deref(),
                Some("77")
            );
            assert_eq!(
                store
                    .meta_get(&scoped_artifact_sweep_key(
                        &namespace,
                        ARTIFACT_SWEEP_CURSOR_KEY
                    ))
                    .unwrap()
                    .as_deref(),
                Some(
                    std::fs::read_to_string(detached_fixture_marker(root, "closed-session-id",))
                        .unwrap()
                        .trim()
                )
            );
            assert_eq!(
                store
                    .meta_get(&scoped_artifact_sweep_key(
                        &namespace,
                        ARTIFACT_SWEEP_INTERRUPTED_KEY,
                    ))
                    .unwrap()
                    .as_deref(),
                Some(closed_cache.to_string_lossy().as_ref())
            );
        }

        let resumed = detached_fixture_command(root, "resume-child")
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .output()
            .unwrap();
        assert!(
            resumed.status.success(),
            "resume child failed with status {:?}: stdout={} stderr={}",
            resumed.status.code(),
            String::from_utf8_lossy(&resumed.stdout),
            String::from_utf8_lossy(&resumed.stderr),
        );
        assert!(detached_fixture_marker(root, "child-resumed").is_file());
        assert!(!closed_cache.exists());
        assert!(active_cache.join("debug/keep.txt").is_file());
        assert!(closed_worktree.is_dir());
        assert!(GitRepo::discover(&closed_worktree).is_ok());
        assert!(root.join("README.md").is_file());
        assert!(root.join(".git/HEAD").is_file());
        let namespace = detached_fixture_namespace(root);
        let store = detached_fixture_store(root);
        assert_eq!(
            store
                .meta_get(&scoped_artifact_sweep_key(
                    &namespace,
                    ARTIFACT_SWEEP_RECOVERY_REQUESTED_KEY,
                ))
                .unwrap()
                .as_deref(),
            Some("77"),
            "the request is durable history; completion advances separately"
        );
        assert_eq!(
            store
                .meta_get(&scoped_artifact_sweep_key(
                    &namespace,
                    ARTIFACT_SWEEP_RECOVERY_COMPLETED_KEY,
                ))
                .unwrap()
                .as_deref(),
            Some("77")
        );
        assert_eq!(
            store
                .meta_get(&scoped_artifact_sweep_key(
                    &namespace,
                    ARTIFACT_SWEEP_CURSOR_KEY
                ))
                .unwrap()
                .as_deref(),
            Some("0")
        );
        assert_eq!(
            store
                .meta_get(&scoped_artifact_sweep_key(
                    &namespace,
                    ARTIFACT_SWEEP_INTERRUPTED_KEY,
                ))
                .unwrap()
                .as_deref(),
            Some("")
        );
    }

    /// Each case is rejected by exactly one guard, so each guard is proved on
    /// its own rather than masked by the others.
    #[test]
    fn a_remembered_tree_is_resumed_only_when_every_guard_holds() {
        let root_dir = tempfile::tempdir().unwrap();
        let root = root_dir.path();
        let outside = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(root.join(".pnpm-store")).unwrap();
        std::fs::create_dir_all(root.join("web/node_modules")).unwrap();
        std::fs::create_dir_all(root.join("src")).unwrap();
        std::fs::create_dir_all(root.join("a")).unwrap();
        std::fs::create_dir_all(outside.path().join("node_modules")).unwrap();
        std::os::unix::fs::symlink(outside.path(), root.join("link")).unwrap();
        std::fs::create_dir_all(root.join("real/node_modules")).unwrap();
        std::os::unix::fs::symlink(root.join("real"), root.join("inner-link")).unwrap();

        assert_eq!(
            interrupted_tree_state(root, &root.join(".pnpm-store"), &[]),
            InterruptedTreeState::Resume
        );
        assert_eq!(
            interrupted_tree_state(root, &root.join("web/node_modules"), &[]),
            InterruptedTreeState::Resume
        );
        // Component guard only: canonically inside root, no symlink, an
        // artefact name -- but it is spelled with `..`.
        assert_eq!(
            interrupted_tree_state(root, &root.join("a/../.pnpm-store"), &[]),
            InterruptedTreeState::Revoked("unsafe_path_components")
        );
        // Name guard only: a real directory inside root, but not a cache.
        assert_eq!(
            interrupted_tree_state(root, &root.join("src"), &[]),
            InterruptedTreeState::Revoked("not_unattended_artifact")
        );
        assert_eq!(
            interrupted_tree_state(root, &root.join("src"), &["src".to_string()]),
            InterruptedTreeState::Revoked("not_unattended_artifact")
        );
        std::fs::create_dir(root.join("custom-cache")).unwrap();
        assert_eq!(
            interrupted_tree_state(
                root,
                &root.join("custom-cache"),
                &["custom-cache".to_string()]
            ),
            InterruptedTreeState::Resume
        );
        // Symlink guard only: the link resolves inside root.
        assert_eq!(
            interrupted_tree_state(root, &root.join("inner-link/node_modules"), &[]),
            InterruptedTreeState::Blocked("symlink_component")
        );
        // A link leaving root.
        assert_eq!(
            interrupted_tree_state(root, &root.join("link/node_modules"), &[]),
            InterruptedTreeState::Blocked("symlink_component")
        );
        // Not under root at all, and root itself.
        assert_eq!(
            interrupted_tree_state(root, &outside.path().join("node_modules"), &[]),
            InterruptedTreeState::Revoked("outside_worktree")
        );
        assert_eq!(
            interrupted_tree_state(root, root, &[]),
            InterruptedTreeState::Revoked("unsafe_path_components")
        );
        // Gone.
        assert_eq!(
            interrupted_tree_state(root, &root.join("node_modules"), &[]),
            InterruptedTreeState::Revoked("path_missing")
        );
    }

    /// Explicit reclaim commands keep the pressure-scaled policy budget.
    #[test]
    fn explicit_and_closed_session_sweeps_keep_the_pressure_scaled_budget() {
        for scope in [
            ArtifactSweepScope::Drain,
            ArtifactSweepScope::FinishDrain,
            ArtifactSweepScope::AutomaticContinuation,
            ArtifactSweepScope::ClosedSession(7),
        ] {
            assert_eq!(
                artifact_sweep_budget_ms(5_000, scope, SweepUrgency::Routine),
                5_000
            );
            assert_eq!(
                artifact_sweep_budget_ms(5_000, scope, SweepUrgency::Pressured),
                60_000
            );
        }
    }

    #[test]
    fn low_space_configured_worktree_root_remains_a_bounded_pressure_sample() {
        let preferred = PathBuf::from("/configured/repository-key");
        let fallback = PathBuf::from("/host/worktrees/repository-key");
        let legacy = PathBuf::from("/repository/.aethyme/worktrees");
        let plan = crate::WorktreeRootPlan {
            schema_version: 1,
            repository_root: PathBuf::from("/repository"),
            repository_key: "repository-key".into(),
            preferred_root: Some(preferred.clone()),
            preferred_source: Some(crate::WorktreeRootSource::RepositoryConfig),
            root_container: Some(PathBuf::from("/configured")),
            legacy_fallback_root: legacy.clone(),
            preferred_outside_repository: true,
            host_state_fallback_root: Some(fallback.clone()),
            preferred_unavailable_reason: Some(
                "/configured has low free space (worktrees.min_free_bytes)".into(),
            ),
            storage_context_refusal: None,
        };

        let roots = artifact_sweep_worktree_roots_from_plan(&plan);
        assert_eq!(roots.len(), 3, "placement sampling stays bounded");
        assert!(roots.contains(&preferred));
        assert!(roots.contains(&fallback));
        assert!(roots.contains(&legacy));

        let mut unavailable_root = plan;
        unavailable_root.preferred_unavailable_reason =
            Some("configured volume is not mounted".into());
        assert!(
            !artifact_sweep_worktree_roots_from_plan(&unavailable_root)
                .contains(&PathBuf::from("/configured/repository-key")),
            "a missing or refused root must not be mistaken for an affected volume"
        );
    }

    #[test]
    fn artifact_sweep_headroom_roots_cover_bounded_and_targeted_scopes() {
        let main_root = PathBuf::from("/repository");
        let bounded_worktree_roots = vec![PathBuf::from("/external/worktrees")];
        let session_worktree_roots = vec![PathBuf::from("/older/custom/session")];
        let preparation_cache_roots = vec![PathBuf::from("/external/cache")];
        let targeted_worktree_root = PathBuf::from("/targeted/closed/session");

        for scope in [
            ArtifactSweepScope::Inline,
            ArtifactSweepScope::Drain,
            ArtifactSweepScope::FinishDrain,
        ] {
            let roots = artifact_sweep_budget_roots_for_scope(
                scope,
                &main_root,
                &bounded_worktree_roots,
                &session_worktree_roots,
                &preparation_cache_roots,
                None,
            );
            assert!(roots.contains(&main_root), "{scope:?}");
            assert!(roots.contains(&bounded_worktree_roots[0]), "{scope:?}");
            assert!(roots.contains(&preparation_cache_roots[0]), "{scope:?}");
            assert!(
                !roots.contains(&session_worktree_roots[0]),
                "foreground scope {scope:?} must not enumerate every session root"
            );
        }

        let roots = artifact_sweep_budget_roots_for_scope(
            ArtifactSweepScope::ClosedSession(42),
            &main_root,
            &bounded_worktree_roots,
            &session_worktree_roots,
            &preparation_cache_roots,
            Some(&targeted_worktree_root),
        );
        assert_eq!(
            roots,
            BTreeSet::from([main_root.clone(), targeted_worktree_root.clone()]),
            "a close-triggered pass samples only its exact worktree and the main root"
        );

        let roots = artifact_sweep_budget_roots_for_scope(
            ArtifactSweepScope::AutomaticContinuation,
            &main_root,
            &bounded_worktree_roots,
            &session_worktree_roots,
            &preparation_cache_roots,
            None,
        );
        assert!(roots.contains(&session_worktree_roots[0]));
        assert!(roots.contains(&preparation_cache_roots[0]));
    }

    #[test]
    fn proactive_sweep_headroom_uses_configured_threshold_but_keeps_gate_floor() {
        let gib = 1024u64 * 1024 * 1024;
        let configured = 16 * gib;
        let threshold = artifact_sweep_headroom_threshold(configured);
        assert_eq!(threshold, configured);
        assert_eq!(
            crate::disk_headroom::sweep_urgency_with_inodes(
                Some(12 * gib),
                threshold,
                Some(crate::disk_headroom::MIN_GATE_HEADROOM_INODES),
                crate::disk_headroom::MIN_GATE_HEADROOM_INODES,
            ),
            SweepUrgency::Pressured,
            "the proactive threshold should accelerate cleanup before the 8 GiB gate floor"
        );
        assert_eq!(
            artifact_sweep_headroom_threshold(0),
            crate::disk_headroom::DEFAULT_GATE_HEADROOM_BYTES
        );
    }

    #[test]
    fn legacy_gc_journal_defaults_new_protection_work() {
        let mut policy = serde_json::to_value(RetentionPolicy::default()).unwrap();
        policy
            .as_object_mut()
            .unwrap()
            .remove("publication_exposure_days");
        let journal = serde_json::json!({
            "schema_version": GC_LEGACY_PLAN_SCHEMA_VERSION,
            "digest": "a".repeat(64),
            "evaluated_at": 1,
            "policy": policy,
            "remaining_rows": [],
            "remaining_files": [],
            "remaining_worktrees": [],
            "rows_removed": 0,
            "files_completed": [],
            "sessions_cleaned": [],
            "reclaimed_bytes": 0
        });
        let parsed: GcJournal = serde_json::from_value(journal).unwrap();
        assert_eq!(
            parsed.policy.publication_exposure_days,
            RetentionPolicy::default().publication_exposure_days
        );
        assert!(parsed.remaining_checkpoint_pin_releases.is_empty());
        assert!(parsed.remaining_publication_exposure_expiries.is_empty());
        assert_eq!(parsed.age_anchor_ms, None);
        assert_eq!(
            gc_journal_age_reference_ms(&parsed).unwrap(),
            parsed.evaluated_at
        );
        assert!(gc_journal_schema_is_resumable(parsed.schema_version));
    }

    #[test]
    fn schema_four_gc_journals_require_the_bound_utc_day_anchor() {
        let evaluated_at = 42 * MILLIS_PER_DAY + 12_345;
        let mut plan: GcPlan = serde_json::from_value(serde_json::json!({
            "schema_version": GC_PLAN_SCHEMA_VERSION,
            "digest": "a".repeat(64),
            "evaluated_at": evaluated_at,
            "age_anchor_ms": utc_day_floor_ms(evaluated_at),
            "policy": RetentionPolicy::default(),
            "rows": [],
            "files": [],
            "worktrees": [],
            "artifacts": [],
            "orphans": [],
            "blockers": [],
            "estimated_reclaimable_bytes": 0,
            "estimated_retained_bytes": 0,
            "estimated_blocked_bytes": 0
        }))
        .unwrap();
        let journal = GcJournal::from(plan.clone());
        assert_eq!(
            gc_journal_age_reference_ms(&journal).unwrap(),
            utc_day_floor_ms(evaluated_at)
        );

        plan.age_anchor_ms = None;
        let missing = GcJournal::from(plan.clone());
        assert!(gc_journal_age_reference_ms(&missing).is_err());

        plan.age_anchor_ms = Some(utc_day_floor_ms(evaluated_at) - MILLIS_PER_DAY);
        let invalid = GcJournal::from(plan);
        assert!(gc_journal_age_reference_ms(&invalid).is_err());
    }

    #[test]
    fn gc_journal_archive_budget_has_literal_count_and_byte_boundaries() {
        assert!(gc_journal_archive_budget_admits(31, 0, 67_108_864));
        assert!(!gc_journal_archive_budget_admits(32, 0, 0));
        assert!(!gc_journal_archive_budget_admits(31, 67_108_864, 1));
        assert!(!gc_journal_archive_budget_admits(0, 0, 67_108_865));
    }

    #[test]
    fn gc_journal_archive_scans_have_literal_64_65_entry_boundary() {
        // Archive inventory, temporary cleanup, and hardlink recovery share
        // this predicate so each directory scan stops after the same bound.
        assert!(gc_journal_archive_directory_scan_has_budget(64));
        assert!(!gc_journal_archive_directory_scan_has_budget(65));
    }

    #[test]
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    fn gc_abandon_wrong_digest_preserves_the_pending_journal_without_archive() {
        let (_fixture, mut broker, root, digest) = registered_orphan_fixture();
        let journal_path = broker.main_root().join(".aethyme/gc-journal.json");
        let original = std::fs::read(&journal_path).unwrap();
        let wrong_digest = if digest.starts_with('a') {
            "b".repeat(64)
        } else {
            "a".repeat(64)
        };

        let error = broker.gc_abandon_pending(&wrong_digest).unwrap_err();
        assert!(matches!(
            error,
            BrokerOpError::GcAbandonConfirmationMismatch { .. }
        ));
        assert_eq!(std::fs::read(&journal_path).unwrap(), original);
        assert!(
            !broker
                .main_root()
                .join(".aethyme/gc-journal-archives")
                .exists()
        );
        assert!(root.join("retained.txt").is_file());
    }

    #[test]
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    fn gc_abandon_refuses_a_mismatched_archive_collision_without_clearing_journal() {
        use std::os::unix::fs::PermissionsExt;

        let (_fixture, mut broker, root, digest) = registered_orphan_fixture();
        let journal_path = broker.main_root().join(".aethyme/gc-journal.json");
        let original = std::fs::read(&journal_path).unwrap();
        let state_directory = broker.main_root().join(".aethyme");
        let state_identity = gc_state_directory_identity(&state_directory).unwrap();
        let (archive_directory, _) =
            ensure_gc_journal_archive_directory(&state_directory, state_identity).unwrap();
        let archive_path = archive_directory.join(format!(
            "{GC_JOURNAL_ARCHIVE_PREFIX}{digest}{GC_JOURNAL_ARCHIVE_SUFFIX}"
        ));
        std::fs::write(&archive_path, b"different journal bytes").unwrap();
        std::fs::set_permissions(&archive_path, std::fs::Permissions::from_mode(0o600)).unwrap();

        let error = broker.gc_abandon_pending(&digest).unwrap_err();
        assert!(matches!(
            error,
            BrokerOpError::GcJournalAbandonRefused { .. }
        ));
        assert_eq!(std::fs::read(&journal_path).unwrap(), original);
        assert_eq!(
            std::fs::read(&archive_path).unwrap(),
            b"different journal bytes"
        );
        assert!(root.join("retained.txt").is_file());
    }

    #[test]
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    fn gc_abandon_revokes_schema_two_without_removing_retained_data() {
        let (_fixture, mut broker, root, _initial_digest) = registered_orphan_fixture();
        let journal_path = broker.main_root().join(".aethyme/gc-journal.json");
        let mut old_plan = broker.gc_plan().unwrap();
        old_plan.schema_version = 2;
        old_plan.age_anchor_ms = None;
        old_plan.finish_digest().unwrap();
        let old_digest = old_plan.digest.clone();
        let mut old_journal = GcJournal::from(old_plan);
        old_journal.schema_version = 2;
        write_journal(&journal_path, &old_journal).unwrap();
        let exact_legacy_bytes = std::fs::read(&journal_path).unwrap();

        let resume_error = broker.gc_apply(&old_digest).unwrap_err();
        assert!(matches!(
            &resume_error,
            BrokerOpError::InvalidGcJournal { reason }
                if reason.contains("schema 2 is no longer resumable")
                    && reason.contains("gc abandon --confirm")
        ));
        assert_eq!(std::fs::read(&journal_path).unwrap(), exact_legacy_bytes);
        assert!(root.join("retained.txt").is_file());

        let report = broker.gc_abandon_pending(&old_digest).unwrap();
        assert_eq!(report.digest, old_digest);
        assert!(!journal_path.exists());
        assert_eq!(
            std::fs::read(broker.main_root().join(&report.archive_path)).unwrap(),
            exact_legacy_bytes
        );
        assert!(root.join("retained.txt").is_file());
        let fresh_plan = broker.gc_plan().unwrap();
        assert_eq!(fresh_plan.schema_version, 4);
        assert_ne!(fresh_plan.digest, old_digest);
    }

    #[test]
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    fn gc_apply_resumes_legacy_schema_three_journal_without_age_anchor() {
        let (_fixture, mut broker, root, _initial_digest) = registered_orphan_fixture();
        let journal_path = broker.main_root().join(".aethyme/gc-journal.json");
        std::fs::remove_file(&journal_path).unwrap();

        let mut legacy_plan = broker.gc_plan().unwrap();
        legacy_plan.schema_version = GC_LEGACY_PLAN_SCHEMA_VERSION;
        legacy_plan.age_anchor_ms = None;
        legacy_plan.finish_digest().unwrap();
        let digest = legacy_plan.digest.clone();
        write_journal(&journal_path, &GcJournal::from(legacy_plan)).unwrap();
        let saved: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&journal_path).unwrap()).unwrap();
        assert_eq!(saved["schema_version"], GC_LEGACY_PLAN_SCHEMA_VERSION);
        assert!(saved.get("age_anchor_ms").is_none());

        let report = broker.gc_apply(&digest).unwrap();
        assert!(report.complete, "{report:?}");
        assert!(!root.exists());
        assert!(!journal_path.exists());
    }

    #[test]
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    fn gc_forget_abandoned_allows_same_digest_new_cursor_then_abandon() {
        let (_fixture, mut broker, root, digest) = registered_orphan_fixture();
        let journal_path = broker.main_root().join(".aethyme/gc-journal.json");
        let first_bytes = std::fs::read(&journal_path).unwrap();
        let first = broker.gc_abandon_pending(&digest).unwrap();
        let archive_path = broker.main_root().join(&first.archive_path);
        assert_eq!(std::fs::read(&archive_path).unwrap(), first_bytes);

        // A plan digest identifies the reviewed plan, not the journal cursor.
        // Model a later journal with that same plan digest and newer progress.
        let mut next_journal: GcJournal = serde_json::from_slice(&first_bytes).unwrap();
        next_journal.rows_removed = next_journal.rows_removed.saturating_add(1);
        write_journal(&journal_path, &next_journal).unwrap();
        let next_bytes = std::fs::read(&journal_path).unwrap();
        assert_ne!(next_bytes, first_bytes);

        let collision = broker.gc_abandon_pending(&digest).unwrap_err();
        assert!(matches!(
            collision,
            BrokerOpError::GcJournalAbandonRefused { .. }
        ));
        assert_eq!(std::fs::read(&journal_path).unwrap(), next_bytes);
        assert_eq!(std::fs::read(&archive_path).unwrap(), first_bytes);

        broker.gc_forget_abandoned(&digest).unwrap();
        assert!(!archive_path.exists());
        assert_eq!(std::fs::read(&journal_path).unwrap(), next_bytes);

        let second = broker.gc_abandon_pending(&digest).unwrap();
        assert!(!journal_path.exists());
        assert_eq!(
            std::fs::read(broker.main_root().join(second.archive_path)).unwrap(),
            next_bytes
        );
        assert!(root.join("retained.txt").is_file());
    }

    #[test]
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    fn gc_abandon_reuses_exact_crash_window_archive_and_forget_only_removes_journal() {
        use std::os::unix::fs::PermissionsExt;

        let (_fixture, mut broker, root, digest) = registered_orphan_fixture();
        let journal_path = broker.main_root().join(".aethyme/gc-journal.json");
        let exact_pending_bytes = std::fs::read(&journal_path).unwrap();
        let state_directory = broker.main_root().join(".aethyme");
        let state_identity = gc_state_directory_identity(&state_directory).unwrap();
        let (archive_directory, archive_identity) =
            ensure_gc_journal_archive_directory(&state_directory, state_identity).unwrap();
        let archive_path = archive_directory.join(format!(
            "{GC_JOURNAL_ARCHIVE_PREFIX}{digest}{GC_JOURNAL_ARCHIVE_SUFFIX}"
        ));
        archive_gc_journal_bytes(
            &archive_directory,
            archive_identity,
            &archive_path,
            &exact_pending_bytes,
        )
        .unwrap();

        let forget_error = broker.gc_forget_abandoned(&digest).unwrap_err();
        assert!(matches!(
            forget_error,
            BrokerOpError::GcJournalAbandonRefused { .. }
        ));
        assert!(
            journal_path.exists(),
            "the active crash-window journal remains"
        );
        assert_eq!(std::fs::read(&archive_path).unwrap(), exact_pending_bytes);

        // Model termination after the synced temporary file was hard-linked
        // into its deterministic archive name but before the temporary name
        // was dropped. The public retry must verify and retire only this exact
        // same-inode temporary link before it clears the active journal.
        std::fs::remove_file(&archive_path).unwrap();
        sync_gc_state_directory(&archive_directory, archive_identity).unwrap();
        let archive_name = archive_path.file_name().unwrap().to_str().unwrap();
        let temporary_path = archive_directory.join(format!(".{archive_name}-crash-window"));
        let mut temporary = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temporary_path)
            .unwrap();
        use std::io::Write;
        temporary.write_all(&exact_pending_bytes).unwrap();
        temporary.sync_all().unwrap();
        drop(temporary);
        std::fs::set_permissions(&temporary_path, std::fs::Permissions::from_mode(0o600)).unwrap();
        std::fs::hard_link(&temporary_path, &archive_path).unwrap();
        sync_gc_state_directory(&archive_directory, archive_identity).unwrap();

        let report = broker.gc_abandon_pending(&digest).unwrap();
        assert_eq!(report.digest, digest);
        assert!(!journal_path.exists());
        assert_eq!(std::fs::read(&archive_path).unwrap(), exact_pending_bytes);
        assert!(!temporary_path.exists());
        assert!(root.join("retained.txt").is_file());

        let forgotten = broker.gc_forget_abandoned(&digest).unwrap();
        assert_eq!(forgotten.digest, digest);
        assert_eq!(forgotten.bytes_forgotten, exact_pending_bytes.len() as u64);
        assert!(!archive_path.exists());
        assert!(root.join("retained.txt").is_file());
    }

    #[test]
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    fn gc_forget_abandoned_retires_private_partial_and_synced_temporary_files() {
        use std::os::unix::fs::PermissionsExt;

        let (_fixture, mut broker, root, digest) = registered_orphan_fixture();
        let journal_path = broker.main_root().join(".aethyme/gc-journal.json");
        let exact_active_bytes = std::fs::read(&journal_path).unwrap();
        let state_directory = broker.main_root().join(".aethyme");
        let state_identity = gc_state_directory_identity(&state_directory).unwrap();
        let (archive_directory, archive_identity) =
            ensure_gc_journal_archive_directory(&state_directory, state_identity).unwrap();
        let archive_name =
            format!("{GC_JOURNAL_ARCHIVE_PREFIX}{digest}{GC_JOURNAL_ARCHIVE_SUFFIX}");
        let temporary_paths = [
            archive_directory.join(format!(".{archive_name}-partial1")),
            archive_directory.join(format!(".{archive_name}-synced1")),
        ];
        let partial_bytes = b"{\"schema_version\":";
        for (path, bytes) in temporary_paths
            .iter()
            .zip([partial_bytes.as_slice(), exact_active_bytes.as_slice()])
        {
            std::fs::write(path, bytes).unwrap();
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600)).unwrap();
        }
        sync_gc_state_directory(&archive_directory, archive_identity).unwrap();

        let blocked = broker.gc_abandon_pending(&digest).unwrap_err();
        assert!(matches!(
            blocked,
            BrokerOpError::GcJournalAbandonRefused { .. }
        ));
        assert_eq!(std::fs::read(&journal_path).unwrap(), exact_active_bytes);

        let report = broker.gc_forget_abandoned(&digest).unwrap();
        assert_eq!(report.digest, digest);
        assert_eq!(
            report.bytes_forgotten,
            (partial_bytes.len() + exact_active_bytes.len()) as u64
        );
        assert!(temporary_paths.iter().all(|path| !path.exists()));
        assert_eq!(std::fs::read(&journal_path).unwrap(), exact_active_bytes);
        let abandoned = broker.gc_abandon_pending(&digest).unwrap();
        assert!(!journal_path.exists());
        assert_eq!(
            std::fs::read(broker.main_root().join(abandoned.archive_path)).unwrap(),
            exact_active_bytes
        );
        assert!(root.join("retained.txt").is_file());
    }

    #[test]
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    fn gc_forget_refuses_suspicious_staging_without_unlinking_archive() {
        use std::os::unix::fs::PermissionsExt;

        let (_fixture, mut broker, root, digest) = registered_orphan_fixture();
        let report = broker.gc_abandon_pending(&digest).unwrap();
        let archive_path = broker.main_root().join(&report.archive_path);
        let archive_bytes = std::fs::read(&archive_path).unwrap();
        let archive_name = archive_path.file_name().unwrap().to_str().unwrap();
        let temporary_path = archive_path
            .parent()
            .unwrap()
            .join(format!(".{archive_name}-not_a_temp"));
        std::fs::write(&temporary_path, b"suspicious staging bytes").unwrap();
        std::fs::set_permissions(&temporary_path, std::fs::Permissions::from_mode(0o600)).unwrap();

        let error = broker.gc_forget_abandoned(&digest).unwrap_err();
        assert!(matches!(
            error,
            BrokerOpError::GcJournalAbandonRefused { .. }
        ));
        assert_eq!(std::fs::read(&archive_path).unwrap(), archive_bytes);
        assert_eq!(
            std::fs::read(&temporary_path).unwrap(),
            b"suspicious staging bytes"
        );
        assert!(root.join("retained.txt").is_file());
    }

    #[test]
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    fn gc_abandon_refuses_unknown_future_journal_schema() {
        let (_fixture, mut broker, root, digest) = registered_orphan_fixture();
        let journal_path = broker.main_root().join(".aethyme/gc-journal.json");
        let mut value: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&journal_path).unwrap()).unwrap();
        value["schema_version"] = serde_json::json!(5);
        let mut unknown_bytes = serde_json::to_vec_pretty(&value).unwrap();
        unknown_bytes.push(b'\n');
        std::fs::write(&journal_path, &unknown_bytes).unwrap();

        let error = broker.gc_abandon_pending(&digest).unwrap_err();
        assert!(matches!(error, BrokerOpError::InvalidGcJournal { .. }));
        assert_eq!(std::fs::read(&journal_path).unwrap(), unknown_bytes);
        assert!(
            !broker
                .main_root()
                .join(".aethyme/gc-journal-archives")
                .exists()
        );
        assert!(root.join("retained.txt").is_file());
    }

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    fn registered_orphan_fixture() -> (tempfile::TempDir, Broker, PathBuf, String) {
        let fixture = tempfile::tempdir().unwrap();
        let repo = fixture.path().join("repo");
        std::fs::create_dir(&repo).unwrap();
        git(&repo, &["init", "-q", "-b", "main"]);
        std::fs::write(repo.join("README.md"), "fixture\n").unwrap();
        std::fs::write(repo.join(".gitignore"), "/.aethyme/\n").unwrap();
        git(&repo, &["add", "-A"]);
        git(&repo, &["commit", "-qm", "init"]);
        std::fs::create_dir(repo.join(".aethyme")).unwrap();
        std::fs::write(
            repo.join(".aethyme/broker.toml"),
            "[retention]\norphan_worktree_roots_days = 0\nartifact_sweep_budget_ms = 0\n",
        )
        .unwrap();
        let database = fixture.path().join("host-state/host-operations.db");
        // This constructor performs local migration/backfill, without startup
        // maintenance, so host coordination is private before any GC work.
        let mut broker = Broker::open_for_compatibility_backfill(&repo)
            .unwrap()
            .with_host_operation_database(&database)
            .with_worktree_root(fixture.path().join("current-root"));
        let origin = fixture.path().join("disappearing-origin");
        let root = fixture.path().join("historical-placement/exact-root");
        std::fs::create_dir(&origin).unwrap();
        std::fs::create_dir_all(&root).unwrap();
        let marker = crate::broker::WorktreeRootMarker {
            schema_version: crate::broker::WORKTREE_ROOT_SCHEMA_VERSION,
            repository_key: "historic-owned-root".into(),
            repository_root: origin.clone(),
        };
        std::fs::write(
            root.join(WORKTREE_ROOT_MARKER),
            serde_json::to_vec(&marker).unwrap(),
        )
        .unwrap();
        std::fs::write(
            root.join("retained.txt"),
            "retained until reviewed deletion\n",
        )
        .unwrap();
        crate::worktree_registry::register(
            &database,
            &root,
            &marker,
            crate::WorktreeRootSource::LibraryOverride,
        )
        .unwrap();
        std::fs::remove_dir(&origin).unwrap();
        let plan = broker.gc_plan().unwrap();
        assert_eq!(
            plan.orphans.len(),
            1,
            "historical placement must be discovered"
        );
        let digest = plan.digest.clone();
        write_journal(
            &repo.join(".aethyme/gc-journal.json"),
            &GcJournal::from(plan),
        )
        .unwrap();
        (fixture, broker, root.canonicalize().unwrap(), digest)
    }

    /// The orphan-roots lane judges whole roots by their marker and origin;
    /// it never classifies the entries inside one. A root holding only
    /// retired checkouts' tombstones is therefore one whole-root candidate
    /// while its origin is gone (no tombstone is listed as a checkout or as
    /// a candidate of its own), and no candidate at all while its origin
    /// exists.
    #[test]
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    fn an_orphan_root_holding_only_tombstones_is_judged_as_one_whole_root() {
        let (fixture, mut broker, root, _) = registered_orphan_fixture();
        std::fs::remove_file(broker.main_root().join(".aethyme/gc-journal.json")).unwrap();
        std::fs::remove_file(root.join("retained.txt")).unwrap();
        let tombstone = root.join("retired-checkout");
        std::fs::create_dir(&tombstone).unwrap();
        std::fs::write(
            tombstone.join("ARCHIVED-SESSION.txt"),
            "aethyme: retired session checkout\narchive: none\n",
        )
        .unwrap();
        assert!(crate::broker::is_checkout_tombstone(&tombstone));

        let plan = broker.gc_plan().unwrap();
        assert_eq!(plan.orphans.len(), 1, "{:?}", plan.blockers);
        assert_eq!(plan.orphans[0].worktree_root, root.to_string_lossy());
        assert!(
            plan.orphans
                .iter()
                .all(|orphan| !orphan.worktree_root.ends_with("retired-checkout")),
            "a tombstone is never a candidate of its own"
        );
        assert!(tombstone.join("ARCHIVED-SESSION.txt").is_file());

        // An existing origin keeps the root, tombstones and all.
        std::fs::create_dir(fixture.path().join("disappearing-origin")).unwrap();
        let plan = broker.gc_plan().unwrap();
        assert!(plan.orphans.is_empty(), "{:?}", plan.orphans);
        assert!(tombstone.join("ARCHIVED-SESSION.txt").is_file());
    }

    /// An orphaned root holding a recovery archive not proven landed (its
    /// repository is gone, so none can be) is kept, and the plan names how
    /// many and where; an archive appearing after review stops the apply.
    #[test]
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    fn an_orphan_root_holding_unproven_recovery_archives_is_kept() {
        // The fixture reviewed the root as an orphan and journaled the plan.
        let (_fixture, mut broker, root, digest) = registered_orphan_fixture();

        let archive = root
            .join(crate::cleanup_resolve::POOL_RECOVERY_ARCHIVE_DIRECTORY)
            .join("example-key")
            .join("7-0123456789ab-1");
        std::fs::create_dir_all(&archive).unwrap();
        std::fs::write(
            archive.join("manifest.json"),
            serde_json::json!({
                "session_id": 7,
                "staged_patch": {"bytes": 3},
                "unstaged_patch": {"bytes": 0},
                "untracked_files": [],
                "ignored_files": [],
            })
            .to_string(),
        )
        .unwrap();

        // Applying the plan reviewed before the archive appeared deletes
        // nothing.
        let report = broker.gc_apply(&digest).unwrap();
        assert!(
            report
                .failures
                .iter()
                .any(|line| line.contains("not proven landed")),
            "{:?}",
            report.failures
        );
        assert!(archive.join("manifest.json").is_file());
        assert!(root.join("retained.txt").is_file());

        let journal = broker.main_root().join(".aethyme/gc-journal.json");
        if journal.exists() {
            std::fs::remove_file(&journal).unwrap();
        }
        let plan = broker.gc_plan().unwrap();
        assert!(plan.orphans.is_empty(), "{:?}", plan.orphans);
        let blocker = plan
            .blockers
            .iter()
            .find(|blocker| blocker.kind == "orphan_root_holds_recovery_archives")
            .expect("the plan says why the root is kept");
        assert!(blocker.reason.contains("1 of 1"), "{}", blocker.reason);
        assert!(
            blocker
                .reason
                .contains(crate::cleanup_resolve::POOL_RECOVERY_ARCHIVE_DIRECTORY),
            "{}",
            blocker.reason
        );
        assert!(archive.join("manifest.json").is_file());
    }

    #[test]
    fn excluding_orphan_roots_keeps_them_out_of_reviewed_cleanup() {
        let (_fixture, mut broker, root, _) = registered_orphan_fixture();
        std::fs::remove_file(broker.main_root().join(".aethyme/gc-journal.json")).unwrap();
        let scoped = broker.gc_plan_for_cli(false, true, true).unwrap();
        assert!(scoped.orphans.is_empty());
        assert!(
            scoped
                .blockers
                .iter()
                .any(|blocker| blocker.kind == "orphans_excluded")
        );
        assert!(!scoped.digest.is_empty(), "{:?}", scoped.deferred_checks);
        assert!(
            broker
                .gc_apply_for_cli(&scoped.digest, false, true, false)
                .is_err()
        );
        let report = broker
            .gc_apply_for_cli(&scoped.digest, false, true, true)
            .unwrap();
        assert!(report.complete);
        assert!(root.exists(), "excluded orphan must be retained");
    }

    #[test]
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    fn a_discovery_parent_alias_matches_one_registered_root_without_unknown_bytes() {
        let (fixture, broker, root, _digest) = registered_orphan_fixture();
        let alias = fixture.path().join("aliased-container");
        std::os::unix::fs::symlink(root.parent().unwrap(), &alias).unwrap();
        let mut broker = broker.with_worktree_root(alias.join(root.file_name().unwrap()));
        let plan = broker.gc_plan().unwrap();
        assert_eq!(plan.orphans.len(), 1, "aliased roots must be counted once");
        assert_eq!(plan.orphans[0].worktree_root, root.to_string_lossy());
        assert!(
            !plan
                .deferred_checks
                .iter()
                .any(|check| check == "orphan_scan"),
            "a registered root reached through a parent alias has known ownership: {:?}",
            plan.blockers
        );
        assert!(
            !plan
                .blockers
                .iter()
                .any(|blocker| blocker.kind == "worktree_origin_uninspected")
        );
    }

    #[test]
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    fn a_busy_orphan_claim_stays_journaled_until_a_later_apply_reclaims_it() {
        let (_fixture, mut broker, root, digest) = registered_orphan_fixture();
        let journal_path = broker.main_root().join(".aethyme/gc-journal.json");
        let journal = load_journal(&journal_path).unwrap().unwrap();
        let database = broker.host_operation_database_path().unwrap();
        let held = crate::worktree_registry::claim_for_removal(
            &database,
            &root,
            journal.remaining_orphans[0]
                .ownership_fingerprint
                .as_deref()
                .unwrap(),
        )
        .unwrap();
        let blocked = broker.gc_apply(&digest).unwrap();
        assert!(
            !blocked.complete,
            "contention must not be reported as completed deletion"
        );
        assert!(blocked.recovery_action.is_some());
        assert!(root.join("retained.txt").is_file());
        assert_eq!(
            load_journal(&journal_path)
                .unwrap()
                .unwrap()
                .remaining_orphans
                .len(),
            1
        );
        drop(held);
        let completed = broker.gc_apply(&digest).unwrap();
        assert!(completed.complete, "{completed:?}");
        assert_eq!(
            completed.orphans_removed,
            vec![root.to_string_lossy().into_owned()]
        );
        assert!(!root.exists());
        assert!(!journal_path.exists());
    }

    #[test]
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    fn orphan_deletion_io_failure_stays_journaled_and_resumes_after_recovery() {
        use std::os::unix::fs::PermissionsExt;

        struct RestorePermissions(PathBuf, std::fs::Permissions);
        impl Drop for RestorePermissions {
            fn drop(&mut self) {
                std::fs::set_permissions(&self.0, self.1.clone()).unwrap();
            }
        }

        // This regression must exercise a real permission failure, not pass
        // vacuously under an identity that bypasses filesystem permissions.
        assert_ne!(
            // SAFETY: geteuid has no arguments or pointer preconditions.
            unsafe { libc::geteuid() },
            0,
            "run this test as an unprivileged user"
        );
        let (fixture, mut broker, root, _digest) = registered_orphan_fixture();
        let healthy = root.parent().unwrap().join("z-healthy-root");
        let healthy_origin = fixture.path().join("healthy-origin");
        std::fs::create_dir(&healthy).unwrap();
        std::fs::create_dir(&healthy_origin).unwrap();
        let marker = crate::broker::WorktreeRootMarker {
            schema_version: crate::broker::WORKTREE_ROOT_SCHEMA_VERSION,
            repository_key: "healthy-historic-root".into(),
            repository_root: healthy_origin.clone(),
        };
        std::fs::write(
            healthy.join(WORKTREE_ROOT_MARKER),
            serde_json::to_vec(&marker).unwrap(),
        )
        .unwrap();
        std::fs::write(healthy.join("payload.txt"), "healthy payload").unwrap();
        crate::worktree_registry::register(
            &broker.host_operation_database_path().unwrap(),
            &healthy,
            &marker,
            crate::WorktreeRootSource::LibraryOverride,
        )
        .unwrap();
        std::fs::remove_dir(&healthy_origin).unwrap();
        let journal_path = broker.main_root().join(".aethyme/gc-journal.json");
        std::fs::remove_file(&journal_path).unwrap();
        let plan = broker.gc_plan().unwrap();
        assert_eq!(plan.orphans.len(), 2);
        assert_eq!(plan.orphans[0].worktree_root, root.to_string_lossy());
        let digest = plan.digest.clone();
        write_journal(&journal_path, &GcJournal::from(plan)).unwrap();
        let child = root.join("temporarily-unreadable");
        std::fs::create_dir(&child).unwrap();
        std::fs::write(child.join("retained.txt"), "recoverable payload").unwrap();
        let restore = RestorePermissions(
            child.clone(),
            std::fs::metadata(&child).unwrap().permissions(),
        );
        std::fs::set_permissions(&child, std::fs::Permissions::from_mode(0o0)).unwrap();
        assert!(
            std::fs::read_dir(&child).is_err(),
            "permission denial must be real"
        );

        let blocked = broker.gc_apply(&digest).unwrap();
        assert!(!blocked.complete, "{blocked:?}");
        assert!(blocked.recovery_action.is_some());
        assert_eq!(
            blocked.orphans_removed,
            vec![healthy.to_string_lossy().into_owned()],
            "an unavailable root must not starve the healthy candidate behind it"
        );
        assert!(!healthy.exists());
        assert!(
            blocked
                .failures
                .iter()
                .any(|reason| reason.contains("retained in journal"))
        );
        assert_eq!(
            load_journal(&journal_path)
                .unwrap()
                .unwrap()
                .remaining_orphans
                .len(),
            1
        );
        assert!(root.join(WORKTREE_ROOT_MARKER).is_file());

        drop(restore);
        assert_eq!(
            std::fs::read_to_string(child.join("retained.txt")).unwrap(),
            "recoverable payload"
        );
        let completed = broker.gc_apply(&digest).unwrap();
        assert!(completed.complete, "{completed:?}");
        assert_eq!(
            completed.orphans_removed,
            vec![
                healthy.to_string_lossy().into_owned(),
                root.to_string_lossy().into_owned()
            ]
        );
        assert!(!root.exists());
        assert!(!journal_path.exists());
    }

    #[test]
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    fn a_legacy_orphan_authorization_is_revoked_before_fresh_review_can_remove_it() {
        let (_fixture, mut broker, root, digest) = registered_orphan_fixture();
        let path = broker.main_root().join(".aethyme/gc-journal.json");
        let mut journal = load_journal(&path).unwrap().unwrap();
        journal.remaining_orphans[0].ownership_fingerprint = None;
        write_journal(&path, &journal).unwrap();
        let revoked = broker.gc_apply(&digest).unwrap();
        assert!(revoked.complete);
        assert!(revoked.orphans_removed.is_empty());
        assert!(
            revoked
                .failures
                .iter()
                .any(|reason| reason.contains("legacy orphan authorization revoked"))
        );
        assert!(root.join("retained.txt").is_file());
        assert!(
            !path.exists(),
            "revoked authorization must not trap later reviewed plans"
        );
        let fresh = broker.gc_plan().unwrap();
        assert_eq!(fresh.orphans.len(), 1);
        let applied = broker.gc_apply(&fresh.digest).unwrap();
        assert!(applied.complete);
        assert_eq!(
            applied.orphans_removed,
            vec![root.to_string_lossy().into_owned()]
        );
        assert!(!root.exists());
    }

    #[test]
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    fn changed_orphan_evidence_revokes_only_the_old_authorization_and_allows_fresh_review() {
        let (_fixture, mut broker, root, digest) = registered_orphan_fixture();
        let marker = crate::worktree_registry::read_marker(&root).unwrap();
        std::fs::create_dir(&marker.repository_root).unwrap();
        let revoked = broker.gc_apply(&digest).unwrap();
        assert!(revoked.complete);
        assert!(revoked.orphans_removed.is_empty());
        assert!(
            revoked
                .failures
                .iter()
                .any(|reason| reason.contains("authorization revoked"))
        );
        assert!(root.join("retained.txt").is_file());
        std::fs::remove_dir(&marker.repository_root).unwrap();
        let fresh = broker.gc_plan().unwrap();
        assert_eq!(fresh.orphans.len(), 1);
        assert_eq!(
            fresh.orphans[0].worktree_root,
            root.to_string_lossy().as_ref()
        );
        // Authorization digests describe the candidate set, not the time of
        // review. Restoring the same origin absence can reproduce that set.
        // The revoked journal must be retired so a newly reviewed plan is
        // independently revalidated instead of resuming stale authority.
        assert!(!broker.main_root().join(".aethyme/gc-journal.json").exists());
        let applied = broker.gc_apply(&fresh.digest).unwrap();
        assert!(applied.complete);
        assert!(!root.exists());
    }

    fn session_history_fixture(count: i64) -> (tempfile::TempDir, crate::BrokerStore) {
        let temp = tempfile::tempdir().unwrap();
        let store = crate::BrokerStore::open(&temp.path().join("history.db")).unwrap();
        let mut conn = rusqlite::Connection::open(store.db_path()).unwrap();
        let tx = conn.transaction().unwrap();
        for id in 1..=count {
            tx.execute(
                "INSERT INTO sessions (id, worktree_path, branch, origin, status,
                 cleanup_state, created_at, updated_at, last_activity_at)
                 VALUES (?1, ?2, 'fixture', 'spawned', 'cleaned', 'closed', 1, 1, 1)",
                rusqlite::params![id, format!("/synthetic/history/{id}")],
            )
            .unwrap();
        }
        tx.commit().unwrap();
        (temp, store)
    }

    #[test]
    fn session_history_pages_resume_wrap_and_scope_without_duplicates() {
        let (_temp, store) = session_history_fixture(1799);
        for cursor in [0, 3, 32, 1759, 1799, 9999] {
            let mut pages = ClosedSessionPages::new(cursor, None);
            let mut actual = Vec::new();
            loop {
                let page = pages.next_page(&store).unwrap();
                assert!(page.len() <= 32);
                if page.is_empty() {
                    break;
                }
                actual.extend(page.into_iter().map(|session| session.id));
            }
            let expected = (1..=1799)
                .filter(|id| *id > cursor)
                .chain((1..=1799).filter(|id| *id <= cursor))
                .collect::<Vec<_>>();
            assert_eq!(actual, expected, "cursor {cursor}");
            assert!(pages.next_page(&store).unwrap().is_empty());
        }
        let mut scoped = ClosedSessionPages::new(0, Some(1759));
        assert_eq!(
            scoped
                .next_page(&store)
                .unwrap()
                .iter()
                .map(|s| s.id)
                .collect::<Vec<_>>(),
            vec![1759]
        );
        assert!(scoped.next_page(&store).unwrap().is_empty());
        assert!(
            ClosedSessionPages::new(0, Some(9999))
                .next_page(&store)
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn session_history_expired_sweep_retains_off_page_recovery_authority() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        git(root, &["init", "-q", "-b", "main"]);
        std::fs::write(root.join("README.md"), "fixture\n").unwrap();
        git(root, &["add", "README.md"]);
        git(root, &["commit", "-qm", "fixture"]);
        std::fs::create_dir_all(root.join(".aethyme")).unwrap();
        std::fs::write(
            root.join(".aethyme/broker.toml"),
            "[retention]\nartifact_sweep_budget_ms = 0\n",
        )
        .unwrap();
        let storage = crate::test_storage::TestStorage::new();
        let mut broker = storage.open(root).unwrap();
        let mut conn = rusqlite::Connection::open(broker.store().db_path()).unwrap();
        let remembered_root = root.join("remembered-closed-worktree");
        let remembered = remembered_root.join("target");
        std::fs::create_dir_all(&remembered).unwrap();
        std::fs::write(remembered.join("preserve"), b"recovery evidence").unwrap();
        let tx = conn.transaction().unwrap();
        for id in 1..=1799 {
            let path = if id == 1500 {
                remembered_root.clone()
            } else {
                root.join(format!("absent-{id}"))
            };
            tx.execute(
                "INSERT INTO sessions (id, worktree_path, branch, origin, status,
                 cleanup_state, created_at, updated_at, last_activity_at)
                 VALUES (?1, ?2, 'fixture', 'spawned', 'cleaned', 'closed', 1, 1, 1)",
                rusqlite::params![id, path.to_string_lossy()],
            )
            .unwrap();
        }
        tx.execute(
            "UPDATE sessions SET repository_schema = -1 WHERE id = 33",
            [],
        )
        .unwrap();
        tx.commit().unwrap();
        assert!(
            broker
                .artifact_sweep_budget_roots(ArtifactSweepScope::AutomaticContinuation)
                .contains(&remembered_root),
            "pressure roots must not decode unrelated session metadata"
        );
        let remembered_key = remembered.to_string_lossy().into_owned();
        broker
            .artifact_sweep_meta_set(ARTIFACT_SWEEP_INTERRUPTED_KEY, &remembered_key)
            .unwrap();
        let policy = RetentionPolicy {
            artifact_sweep_budget_ms: 5000,
            ..Default::default()
        };
        let expired = Instant::now() - Duration::from_millis(1);
        let (outcome, _) = broker
            .sweep_artifacts_autonomously_with_test_deadlines(
                &policy,
                ArtifactSweepScope::AutomaticContinuation,
                expired,
                expired,
            )
            .expect("expired sweep must not decode the second history page");
        assert!(!outcome.complete);
        assert_eq!(
            broker
                .artifact_sweep_meta_get(ARTIFACT_SWEEP_CURSOR_KEY)
                .unwrap()
                .as_deref(),
            Some("1")
        );
        assert_eq!(
            decode_interrupted_paths(
                broker
                    .artifact_sweep_meta_get(ARTIFACT_SWEEP_INTERRUPTED_KEY)
                    .unwrap()
                    .as_deref()
            )
            .unwrap(),
            vec![remembered_key]
        );
        assert_eq!(
            std::fs::read(remembered.join("preserve")).unwrap(),
            b"recovery evidence"
        );
    }

    #[test]
    fn session_history_lap_does_not_chase_newly_closed_tail_rows() {
        let (_temp, store) = session_history_fixture(64);
        let conn = rusqlite::Connection::open(store.db_path()).unwrap();
        let mut pages = ClosedSessionPages::new(3, None);
        let mut actual = pages
            .next_page(&store)
            .unwrap()
            .into_iter()
            .map(|s| s.id)
            .collect::<Vec<_>>();
        assert_eq!(actual, (4..=35).collect::<Vec<_>>());
        conn.execute(
            "INSERT INTO sessions (id, worktree_path, branch, origin, status,
             cleanup_state, created_at, updated_at, last_activity_at)
             VALUES (65, '/synthetic/history/65', 'fixture', 'spawned', 'cleaned', 'closed', 1, 1, 1)", [],
        ).unwrap();
        loop {
            let page = pages.next_page(&store).unwrap();
            if page.is_empty() {
                break;
            }
            actual.extend(page.into_iter().map(|s| s.id));
        }
        assert_eq!(actual, (4..=64).chain(1..=3).collect::<Vec<_>>());
        assert_eq!(
            ClosedSessionPages::new(64, None)
                .next_page(&store)
                .unwrap()
                .first()
                .unwrap()
                .id,
            65
        );
    }

    #[test]
    fn session_history_first_page_does_not_decode_later_rows() {
        let (_temp, store) = session_history_fixture(1799);
        let conn = rusqlite::Connection::open(store.db_path()).unwrap();
        conn.execute(
            "UPDATE sessions SET repository_schema = -1 WHERE id = 33",
            [],
        )
        .unwrap();
        let mut pages = ClosedSessionPages::new(0, None);
        let first = pages
            .next_page(&store)
            .expect("later history must not be decoded eagerly");
        assert_eq!(first.len(), 32);
        assert_eq!(first.first().unwrap().id, 1);
        assert_eq!(first.last().unwrap().id, 32);
        assert!(
            pages.next_page(&store).is_err(),
            "the malformed second page is not silently ignored"
        );
    }

    #[test]
    fn session_history_protection_includes_live_and_off_page_roots() {
        let (_temp, store) = session_history_fixture(1799);
        let conn = rusqlite::Connection::open(store.db_path()).unwrap();
        conn.execute(
            "UPDATE sessions SET status = 'active', cleanup_state = 'open' WHERE id > 1600",
            [],
        )
        .unwrap();
        assert_eq!(store.live_session_worktrees().unwrap().len(), 199);
        assert!(
            store
                .live_session_worktrees()
                .unwrap()
                .contains(&(1799, "/synthetic/history/1799".to_owned()))
        );
        let roots = store.session_worktree_paths().unwrap();
        assert_eq!(roots.len(), 1799);
        assert!(roots.contains(&"/synthetic/history/1500".to_owned()));
        let mut pages = ClosedSessionPages::new(1599, None);
        assert_eq!(
            pages
                .next_page(&store)
                .unwrap()
                .iter()
                .map(|s| s.id)
                .collect::<Vec<_>>(),
            vec![1600]
        );
        assert_eq!(pages.next_page(&store).unwrap().first().unwrap().id, 1);
    }

    #[test]
    fn session_history_contract_backfill_selects_only_pending_live_rows() {
        let (_temp, store) = session_history_fixture(100);
        let conn = rusqlite::Connection::open(store.db_path()).unwrap();
        conn.execute("UPDATE sessions SET status = 'active', cleanup_state = 'open' WHERE id IN (1, 99, 100)", []).unwrap();
        conn.execute("UPDATE sessions SET deployment_state_digest = 'recorded', aethyme_version = 'fixture' WHERE id IN (1, 100)", []).unwrap();
        assert_eq!(
            store
                .sessions_missing_repository_contract()
                .unwrap()
                .iter()
                .map(|s| s.id)
                .collect::<Vec<_>>(),
            vec![99]
        );
        conn.execute(
            "UPDATE sessions SET deployment_state_digest = NULL WHERE id = 100",
            [],
        )
        .unwrap();
        assert_eq!(
            store
                .sessions_missing_repository_contract()
                .unwrap()
                .iter()
                .map(|s| s.id)
                .collect::<Vec<_>>(),
            vec![99, 100]
        );
    }

    #[test]
    fn interrupted_path_queue_reads_legacy_values_and_stays_bounded() {
        let tmp = tempfile::tempdir().unwrap();
        let first = tmp
            .path()
            .join("first/target")
            .to_string_lossy()
            .into_owned();
        let second = tmp
            .path()
            .join("second/target")
            .to_string_lossy()
            .into_owned();

        assert_eq!(
            decode_interrupted_paths(Some(&first)).unwrap(),
            vec![first.clone()]
        );
        let encoded = encode_interrupted_paths(&[first.clone(), second.clone()]).unwrap();
        assert!(encoded.starts_with('['));
        assert_eq!(
            decode_interrupted_paths(Some(&encoded)).unwrap(),
            vec![first.clone(), second]
        );
        assert_eq!(
            encode_interrupted_paths(std::slice::from_ref(&first)).as_deref(),
            Some(first.as_str())
        );
        assert!(decode_interrupted_paths(Some("relative/target")).is_err());

        let too_many = (0..=ARTIFACT_SWEEP_INTERRUPTED_PATHS_MAX)
            .map(|index| {
                tmp.path()
                    .join(format!("{index}/target"))
                    .to_string_lossy()
                    .into_owned()
            })
            .collect::<Vec<_>>();
        assert!(encode_interrupted_paths(&too_many).is_none());
        let oversized = format!(
            "{}/{}",
            tmp.path().display(),
            "x".repeat(ARTIFACT_SWEEP_INTERRUPTED_VALUE_MAX_BYTES)
        );
        assert!(decode_interrupted_paths(Some(&oversized)).is_err());
    }

    #[test]
    fn an_interrupted_path_blocks_completion_without_starving_other_closed_caches() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        git(root, &["init", "-q", "-b", "main"]);
        std::fs::write(root.join("README.md"), "fixture\n").unwrap();
        std::fs::write(root.join(".gitignore"), "/.aethyme/\n/target/\n").unwrap();
        git(root, &["add", "README.md", ".gitignore"]);
        git(root, &["commit", "-qm", "fixture"]);
        std::fs::create_dir_all(root.join(".aethyme")).unwrap();
        std::fs::write(
            root.join(".aethyme/broker.toml"),
            "[retention]\nclosed_worktrees_days = 30\nclosed_worktree_grace_hours = 0\nartifact_reclaim_days = 0\nartifact_sweep_budget_ms = 0\nartifact_sweep_interval_hours = 1\n",
        )
        .unwrap();
        let storage = crate::test_storage::TestStorage::new();
        let mut broker = storage.open(root).unwrap();

        let mut make_closed = |label: &str| {
            let session = broker.start_worktree(label, None).unwrap();
            let worktree = PathBuf::from(&session.worktree_path);
            std::fs::write(worktree.join("landed.txt"), format!("{label}\n")).unwrap();
            git(&worktree, &["add", "landed.txt"]);
            git(&worktree, &["commit", "-qm", label]);
            aethyme_testkit::land_as_pull_request(
                broker.main_root(),
                &session.branch,
                aethyme_testkit::MergeStyle::MergeCommit,
            );
            assert!(
                broker
                    .finish_with_options(
                        session.id,
                        crate::FinishOptions {
                            keep_worktree: true,
                        },
                    )
                    .unwrap()
                    .closed
            );
            let cache = worktree.join("target");
            std::fs::create_dir_all(cache.join("debug")).unwrap();
            std::fs::write(cache.join("CACHEDIR.TAG"), "Signature: 8a477f597d28d172\n").unwrap();
            std::fs::write(cache.join("debug/build.bin"), vec![b'x'; 128]).unwrap();
            (session.id, cache)
        };

        let (first_id, first_cache) = make_closed("first closed cache");
        let (later_id, later_cache) = make_closed("later closed cache");
        assert!(first_id < later_id);
        let active = broker
            .start_worktree("active-marker-blocker", None)
            .unwrap();
        let blocker = PathBuf::from(&active.worktree_path).join("target");
        std::fs::create_dir_all(&blocker).unwrap();
        std::fs::write(blocker.join("keep"), b"active\n").unwrap();
        std::fs::write(
            root.join(".aethyme/broker.toml"),
            "[retention]\nclosed_worktrees_days = 30\nclosed_worktree_grace_hours = 0\nartifact_reclaim_days = 0\nartifact_sweep_budget_ms = 5000\nartifact_sweep_interval_hours = 1\n",
        )
        .unwrap();
        broker
            .artifact_sweep_meta_set(ARTIFACT_SWEEP_RECOVERY_REQUESTED_KEY, "7")
            .unwrap();
        broker
            .artifact_sweep_meta_set(ARTIFACT_SWEEP_RECOVERY_COMPLETED_KEY, "3")
            .unwrap();
        broker
            .artifact_sweep_meta_set(ARTIFACT_SWEEP_INTERRUPTED_KEY, blocker.to_str().unwrap())
            .unwrap();
        let policy = load_retention_policy(root).unwrap();
        let mut pass_complete = true;

        broker
            .run_artifact_sweep_recovery_worker_loop(
                &policy,
                7,
                Some(1),
                Some(Duration::from_secs(10)),
                |broker, policy, remaining| {
                    let deadline = remaining.map(|remaining| Instant::now() + remaining);
                    let result = broker.sweep_artifacts_autonomously_with_deadline(
                        policy,
                        ArtifactSweepScope::AutomaticContinuation,
                        deadline,
                    );
                    if let Ok((outcome, _)) = &result {
                        pass_complete = outcome.complete;
                    }
                    result
                },
            )
            .unwrap();

        assert!(
            !pass_complete,
            "an unresolved queue entry withholds completion"
        );
        assert!(!first_cache.exists());
        assert!(
            !later_cache.exists(),
            "unrelated closed caches still make progress"
        );
        assert!(blocker.join("keep").exists(), "a live root stays untouched");
        assert_eq!(
            broker
                .artifact_sweep_meta_get(ARTIFACT_SWEEP_INTERRUPTED_KEY)
                .unwrap()
                .as_deref(),
            Some(blocker.to_str().unwrap()),
            "the unresolved path is preserved for later revalidation"
        );
        assert_eq!(
            broker
                .artifact_sweep_meta_get(ARTIFACT_SWEEP_RECOVERY_COMPLETED_KEY)
                .unwrap()
                .as_deref(),
            Some("3"),
            "the worker must not advance generation on an incomplete cache lap"
        );
        let blocked: serde_json::Value = serde_json::from_str(
            broker
                .artifact_sweep_meta_get(ARTIFACT_SWEEP_BLOCKED_PATHS_KEY)
                .unwrap()
                .as_deref()
                .unwrap(),
        )
        .unwrap();
        assert!(blocked.as_array().unwrap().len() <= ARTIFACT_SWEEP_BLOCKED_DIAGNOSTICS_MAX);
        assert!(
            blocked
                .as_array()
                .unwrap()
                .iter()
                .any(|item| { item["reason"] == "live_session" && item["path"].is_string() })
        );
        assert!(test_worker_retry_pending(&mut broker, now_ms()).unwrap());
    }

    /// Pool directories Git cannot find a checkout in get Git's verdict
    /// without a Git probe; the live checkout and paths inside it do not
    /// change.
    #[cfg(unix)]
    #[test]
    fn pool_directories_git_cannot_read_are_judged_without_a_probe() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        git(root, &["init", "-q", "-b", "main"]);
        std::fs::write(root.join("README.md"), "fixture\n").unwrap();
        git(root, &["add", "README.md"]);
        git(root, &["commit", "-qm", "fixture"]);
        let storage = crate::test_storage::TestStorage::new();
        let mut broker = storage.open(root).unwrap();
        let session = broker.start_worktree("ownership fixture", None).unwrap();
        let worktree = PathBuf::from(&session.worktree_path)
            .canonicalize()
            .unwrap();
        let pool = worktree.parent().unwrap().to_path_buf();
        if GitRepo::discover(&pool).is_ok() {
            // The fixture pool sits inside some checkout; nothing under it
            // is outside every repository.
            return;
        }
        let common = GitRepo::discover(root).unwrap().git_common_dir().unwrap();
        let stripped = pool.join("stripped-checkout");
        std::fs::create_dir(&stripped).unwrap();
        std::fs::write(stripped.join("left-behind.txt"), "kept\n").unwrap();
        let ours = pool.join("dangling-ours");
        std::fs::create_dir(&ours).unwrap();
        std::fs::write(
            ours.join(".git"),
            format!(
                "gitdir: {}\n",
                common.join("worktrees/dangling-ours").display()
            ),
        )
        .unwrap();
        let theirs = pool.join("dangling-theirs");
        std::fs::create_dir(&theirs).unwrap();
        std::fs::write(
            theirs.join(".git"),
            format!(
                "gitdir: {}\n",
                pool.join("elsewhere/.git/worktrees/dangling-theirs")
                    .display()
            ),
        )
        .unwrap();
        // Git's own answer for each is an error, which the ownership check
        // turns into the verdicts asserted below.
        for path in [&stripped, &ours, &theirs] {
            assert!(GitRepo::worktree_common_dir(path).is_err());
        }

        let recorder = crate::phase_telemetry::Recorder::default();
        let _installed = crate::phase_telemetry::install(recorder.clone());
        let count = |name: &str| recorder.totals().1.get(name).copied().unwrap_or(0);
        assert!(matches!(
            broker.is_broker_owned_worktree_checked(&session, &stripped),
            Err(crate::GitError::NotARepository { .. })
        ));
        assert!(!broker.is_broker_owned_worktree(&session, &stripped));
        assert!(
            broker
                .is_broker_owned_worktree_checked(&session, &ours)
                .unwrap(),
            "an orphan of this repository is still recognised from its pointer"
        );
        assert!(
            broker
                .is_broker_owned_worktree_checked(&session, &theirs)
                .is_err()
        );
        assert_eq!(count("worktree_common_dir_probe"), 0, "no Git was needed");
        assert_eq!(count("worktree_common_dir_no_git_entry"), 2);
        assert_eq!(count("worktree_common_dir_dangling_pointer"), 2);

        // The live checkout is still answered by its registration or Git,
        // and a directory inside it is never taken for a pool entry.
        assert!(
            broker
                .is_broker_owned_worktree_checked(&session, &worktree)
                .unwrap()
        );
        let nested = worktree.join("nested");
        std::fs::create_dir(&nested).unwrap();
        assert!(
            !broker
                .is_broker_owned_worktree_checked(&session, &nested)
                .unwrap()
        );
        assert_eq!(count("worktree_common_dir_no_git_entry"), 2);
        assert_eq!(count("worktree_common_dir_dangling_pointer"), 2);
    }

    #[test]
    fn an_incomplete_large_worktree_does_not_starve_later_closed_sessions() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        git(root, &["init", "-q", "-b", "main"]);
        std::fs::write(root.join("README.md"), "fixture\n").unwrap();
        std::fs::write(root.join(".gitignore"), "/.aethyme/\n/target/\n").unwrap();
        git(root, &["add", "README.md", ".gitignore"]);
        git(root, &["commit", "-qm", "fixture"]);
        std::fs::create_dir_all(root.join(".aethyme")).unwrap();
        std::fs::write(
            root.join(".aethyme/broker.toml"),
            "[retention]\nclosed_worktrees_days = 30\nclosed_worktree_grace_hours = 0\nartifact_reclaim_days = 0\nartifact_sweep_budget_ms = 0\nartifact_sweep_interval_hours = 1\n",
        )
        .unwrap();
        let storage = crate::test_storage::TestStorage::new();
        let mut broker = storage.open(root).unwrap();

        let mut make_closed = |label: &str| {
            let session = broker.start_worktree(label, None).unwrap();
            let worktree = PathBuf::from(&session.worktree_path);
            std::fs::write(worktree.join("landed.txt"), format!("{label}\n")).unwrap();
            git(&worktree, &["add", "landed.txt"]);
            git(&worktree, &["commit", "-qm", label]);
            aethyme_testkit::land_as_pull_request(
                broker.main_root(),
                &session.branch,
                aethyme_testkit::MergeStyle::MergeCommit,
            );
            assert!(
                broker
                    .finish_with_options(
                        session.id,
                        crate::FinishOptions {
                            keep_worktree: true,
                        },
                    )
                    .unwrap()
                    .closed
            );
            let cache = worktree.join("target");
            std::fs::create_dir_all(cache.join("debug")).unwrap();
            std::fs::write(cache.join("CACHEDIR.TAG"), "Signature: 8a477f597d28d172\n").unwrap();
            (session.id, worktree, cache)
        };

        let (large_id, large_worktree, large_cache) = make_closed("large first session");
        for index in 0..32 {
            std::fs::create_dir(large_worktree.join(format!("unclassified-{index:02}"))).unwrap();
        }
        let (later_id, later_worktree, later_cache) = make_closed("later session");
        assert!(large_id < later_id);
        assert!(large_cache.is_dir());
        assert!(later_cache.is_dir());
        let later_session = broker.store().session(later_id).unwrap();
        assert!(broker.is_broker_owned_worktree(&later_session, &later_worktree));
        assert!(
            broker
                .is_broker_owned_worktree_checked(&later_session, &later_worktree)
                .unwrap()
        );
        assert!(
            !broker
                .is_broker_owned_worktree_checked(&later_session, root)
                .unwrap()
        );
        let expired_ownership = {
            let _deadline = crate::git::limit_git_until(Instant::now() - Duration::from_millis(1));
            broker.is_broker_owned_worktree_checked(&later_session, &later_worktree)
        };
        assert!(matches!(
            expired_ownership,
            Err(crate::GitError::TimedOut { .. })
        ));
        let later_checkout = GitRepo::discover(&later_worktree).unwrap();
        assert!(later_checkout.path_is_ignored_checked("target").unwrap());

        std::fs::write(
            root.join(".aethyme/broker.toml"),
            "[retention]\nclosed_worktrees_days = 30\nclosed_worktree_grace_hours = 0\nartifact_reclaim_days = 0\nartifact_sweep_budget_ms = 5000\nartifact_sweep_interval_hours = 1\n",
        )
        .unwrap();
        let policy = load_retention_policy(root).unwrap();
        let (outcome, _) = broker
            .sweep_artifacts_autonomously_with_test_discovery_budget(
                &policy,
                ArtifactSweepScope::AutomaticContinuation,
                16,
            )
            .unwrap();

        assert!(
            !outcome.complete,
            "the bounded first worktree remains an explicit incomplete pass"
        );
        let cursor = broker
            .artifact_sweep_meta_get(ARTIFACT_SWEEP_CURSOR_KEY)
            .unwrap();
        let expected_cursor = later_id.to_string();
        assert_eq!(
            cursor.as_deref(),
            Some(expected_cursor.as_str()),
            "the incomplete first worktree must not prevent visiting the later session"
        );
        assert!(
            !later_cache.exists(),
            "later closed sessions still get scanned after an earlier worktree exceeds the entry budget; reclaimed={}, cursor={cursor:?}",
            outcome.directories_reclaimed
        );
    }

    fn dir(root: &Path, relative: &str) -> PathBuf {
        let path = root.join(relative);
        std::fs::create_dir_all(&path).unwrap();
        path
    }

    /// (c) for a reused directory: a finished session's row can point at a
    /// checkout a new live session has since adopted. Its build output is the
    /// live session's then, however old the finished row is.
    #[test]
    fn a_worktree_a_live_session_works_in_is_never_a_build_cache_source() {
        let tmp = tempfile::tempdir().unwrap();
        let finished = dir(tmp.path(), "worktrees/finished");
        let nested_live = dir(tmp.path(), "worktrees/finished/nested");
        let sibling = dir(tmp.path(), "worktrees/other");
        assert!(overlaps_live_worktree(
            &finished,
            std::slice::from_ref(&finished)
        ));
        assert!(overlaps_live_worktree(&finished, &[nested_live]));
        assert!(!overlaps_live_worktree(&finished, &[sibling]));
        // A session adopted at an enclosing checkout does not shelter the
        // separate checkouts beneath it.
        assert!(!overlaps_live_worktree(
            &finished,
            &[tmp.path().to_path_buf()]
        ));
    }

    #[test]
    fn build_directories_need_a_witness_before_they_are_reclaimable() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();

        // A cargo target directory is only recognised once cargo has stamped it.
        let target = dir(root, "rust/target");
        assert!(artifact_witness_for(&target).is_none());
        std::fs::write(target.join("CACHEDIR.TAG"), "Signature\n").unwrap();
        assert!(artifact_witness_for(&target).is_some());

        // An empty node_modules holds nothing worth reclaiming.
        let modules = dir(root, "web/node_modules");
        assert!(artifact_witness_for(&modules).is_none());
        dir(root, "web/node_modules/left-pad");
        assert!(artifact_witness_for(&modules).is_some());

        // A source directory that merely shares the name is never a candidate.
        let source = dir(root, "src/target");
        std::fs::write(source.join("main.rs"), "fn main() {}\n").unwrap();
        assert!(artifact_witness_for(&source).is_none());
    }

    #[test]
    fn python_environments_and_pnpm_stores_are_witnessed_build_caches() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();

        let venv = dir(root, "backend/.venv");
        std::fs::write(venv.join("notes.txt"), "not a venv\n").unwrap();
        assert!(artifact_witness_for(&venv).is_none());
        std::fs::write(venv.join("pyvenv.cfg"), "home = /usr/bin\n").unwrap();
        assert!(artifact_witness_for(&venv).is_some());

        let store = dir(root, ".pnpm-store");
        assert!(artifact_witness_for(&store).is_none());
        dir(root, ".pnpm-store/v10");
        assert!(artifact_witness_for(&store).is_some());
    }

    /// `build` and `dist` are in the shared catalog, but only reviewed paths
    /// act on them: a non-empty directory is no evidence of build output.
    #[test]
    fn reviewed_only_names_never_classify_for_the_unattended_lane() {
        let tmp = tempfile::tempdir().unwrap();
        for name in ["build", "dist"] {
            let path = dir(tmp.path(), name);
            std::fs::write(path.join("index.js"), "x\n").unwrap();
            assert!(artifact_witness_for(&path).is_none(), "{name}");
            assert!(!is_known_artifact_name(name, &[]), "{name}");
        }
    }

    #[test]
    fn configured_source_and_control_names_are_never_artifacts() {
        let tmp = tempfile::tempdir().unwrap();
        let source = dir(tmp.path(), "src");
        std::fs::write(source.join("main.rs"), "fn main() {}\n").unwrap();

        assert!(
            artifact_witness_for_with_extras(&source, &["src".into()]).is_none(),
            "configured source roots must not become deletion candidates"
        );
    }

    #[test]
    fn collection_skips_git_metadata_and_never_descends_into_a_match() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();

        let target = dir(root, "rust/target");
        std::fs::write(target.join("CACHEDIR.TAG"), "Signature\n").unwrap();
        // A nested match inside an outer match must not be reported twice.
        let nested = dir(root, "rust/target/debug/node_modules");
        dir(root, "rust/target/debug/node_modules/pkg");
        assert!(artifact_witness_for(&nested).is_some());

        // Git metadata is never treated as a build cache.
        let git_target = dir(root, ".git/target");
        std::fs::write(git_target.join("CACHEDIR.TAG"), "Signature\n").unwrap();

        let mut found = Vec::new();
        collect_artifact_dirs(root, root, 0, &mut found);
        assert_eq!(found, vec![target]);
    }

    #[test]
    fn collection_is_depth_bounded() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let deep = "a/b/c/d/e/f/g/h/target";
        let target = dir(root, deep);
        std::fs::write(target.join("CACHEDIR.TAG"), "Signature\n").unwrap();

        let mut found = Vec::new();
        collect_artifact_dirs(root, root, 0, &mut found);
        assert!(
            found.is_empty(),
            "a directory below the scan depth must stay untouched: {found:?}"
        );
        let bounded = collect_artifact_dirs_bounded(
            root,
            &[],
            Instant::now() + Duration::from_secs(1),
            ARTIFACT_SWEEP_DISCOVERY_ENTRY_BUDGET,
        );
        assert!(
            !bounded.complete,
            "a depth cap must not be reported as a complete cache lap"
        );
    }

    #[test]
    fn a_too_deep_subtree_does_not_hide_a_shallow_build_directory() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        // Deep siblings at both levels above the cache: read-directory order
        // decides which is visited first, so the old abort-on-depth walk
        // found the cache only when it happened to precede every chain.
        for parent in ["", "workspace/"] {
            for index in 0..8 {
                dir(root, &format!("{parent}deep-{index}/a/b/c/d/e/f/g"));
            }
        }
        let target = dir(root, "workspace/target");
        std::fs::write(target.join("CACHEDIR.TAG"), "Signature\n").unwrap();

        let discovery = collect_artifact_dirs_bounded(
            root,
            &[],
            Instant::now() + Duration::from_secs(5),
            ARTIFACT_SWEEP_DISCOVERY_ENTRY_BUDGET,
        );

        assert_eq!(discovery.classified, vec![target]);
        assert!(
            !discovery.complete,
            "the skipped deep subtrees still keep the lap open"
        );
    }

    #[test]
    fn witnessed_ignored_roots_are_found_without_walking_to_them() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let target = dir(root, "a/b/c/d/e/f/g/target");
        std::fs::write(target.join("CACHEDIR.TAG"), "Signature\n").unwrap();
        let unmarked = dir(root, "scratch/target");
        let opaque = BTreeSet::from([target.clone(), unmarked]);

        let discovery = collect_artifact_dirs_bounded_with_opaque_ignored_roots(
            root,
            &[],
            &opaque,
            Instant::now() + Duration::from_secs(5),
            ARTIFACT_SWEEP_DISCOVERY_ENTRY_BUDGET,
        );

        assert_eq!(
            discovery.classified,
            vec![target],
            "only the witnessed ignored root is a candidate"
        );
    }

    #[test]
    fn bounded_collection_reports_wide_tree_exhaustion_as_incomplete() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        for index in 0..32 {
            dir(root, &format!("wide-{index:02}"));
        }

        let discovery =
            collect_artifact_dirs_bounded(root, &[], Instant::now() + Duration::from_secs(1), 7);

        assert!(
            !discovery.complete,
            "unvisited siblings must keep the lap open"
        );
        assert_eq!(discovery.entries_examined, 7);
    }

    #[test]
    fn bounded_collection_reports_an_expired_deadline_as_incomplete() {
        let tmp = tempfile::tempdir().unwrap();
        dir(tmp.path(), "workspace");

        let discovery = collect_artifact_dirs_bounded(
            tmp.path(),
            &[],
            Instant::now() - Duration::from_millis(1),
            ARTIFACT_SWEEP_DISCOVERY_ENTRY_BUDGET,
        );

        assert!(!discovery.complete);
        assert_eq!(discovery.entries_examined, 0);
    }

    #[test]
    fn symlinked_build_directories_are_never_followed() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let real = dir(root, "elsewhere/target");
        std::fs::write(real.join("CACHEDIR.TAG"), "Signature\n").unwrap();

        let worktree = dir(root, "worktree");
        #[cfg(unix)]
        std::os::unix::fs::symlink(root.join("elsewhere"), worktree.join("linked")).unwrap();

        // A symlinked entry inside the tree is never descended into, so the
        // build directory it points at stays untouched.
        let mut found = Vec::new();
        collect_artifact_dirs(&worktree, &worktree, 0, &mut found);
        assert!(found.is_empty(), "symlinked entries must not be scanned");

        // A symlinked worktree root is rejected one layer up, by the guard
        // every caller applies before scanning.
        #[cfg(unix)]
        {
            let linked_root = root.join("linked-root");
            std::os::unix::fs::symlink(root.join("elsewhere"), &linked_root).unwrap();
            assert!(!is_real_directory(&linked_root));
        }
    }

    /// Build a `target/` holding `files` files spread over subdirectories,
    /// large enough that no plausible deadline removes it in one pass.
    fn populated_target(root: &Path, files: usize) -> PathBuf {
        let target = dir(root, "rust/target");
        std::fs::write(target.join("CACHEDIR.TAG"), "Signature\n").unwrap();
        for index in 0..files {
            let bucket = dir(&target, &format!("debug/deps/{}", index % 16));
            std::fs::write(bucket.join(format!("{index}.rlib")), b"artifact").unwrap();
        }
        target
    }

    #[test]
    fn an_interrupted_removal_stays_the_build_cache_it_was() {
        let tmp = tempfile::tempdir().unwrap();
        let target = populated_target(tmp.path(), 3000);
        let witness = artifact_witness_for(&target).unwrap().deferrable_entry();

        // A budget that expires mid-tree is the normal case on a broker open,
        // not an error: what must hold is that every observable intermediate
        // state is still recognisable as the same candidate. Lose that and a
        // removal too large for one budget can never be resumed -- which is
        // exactly how a half-deleted tree became permanent.
        let mut passes = 0;
        loop {
            let deadline = Some(Instant::now() + Duration::from_millis(2));
            let outcome = remove_condemned_tree(&target, witness, deadline).unwrap();
            passes += 1;
            assert!(passes < 10_000, "removal made no progress");
            if outcome == TreeRemoval::Complete {
                break;
            }
            assert!(
                artifact_witness_for(&target).is_some(),
                "an interrupted removal must leave a directory GC can still classify"
            );
        }
        assert!(!target.exists());
    }

    #[test]
    fn removing_what_is_already_gone_is_the_outcome_not_a_failure() {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::create_dir(tmp.path().join("rust")).unwrap();
        let missing = tmp.path().join("rust/target");
        assert_eq!(
            remove_condemned_tree(&missing, Some("CACHEDIR.TAG"), None).unwrap(),
            TreeRemoval::Complete
        );
    }

    #[test]
    fn pinned_removal_handles_nested_trees_and_missing_leaves() {
        let tmp = tempfile::tempdir().unwrap();
        let nested = dir(tmp.path(), "target/debug");
        std::fs::write(nested.join(".DS_Store"), "finder\n").unwrap();

        assert_eq!(
            remove_condemned_tree(&nested, None, None).unwrap(),
            TreeRemoval::Complete
        );
        assert!(!nested.exists());
        assert_eq!(
            remove_condemned_tree(&tmp.path().join("target/absent"), None, None).unwrap(),
            TreeRemoval::Complete
        );
        assert_eq!(
            remove_condemned_tree(&tmp.path().join("target"), None, None).unwrap(),
            TreeRemoval::Complete
        );
    }

    #[test]
    fn a_symlinked_entry_is_unlinked_rather_than_followed() {
        let tmp = tempfile::tempdir().unwrap();
        let outside = dir(tmp.path(), "outside");
        std::fs::write(outside.join("keep.txt"), "keep\n").unwrap();
        let target = dir(tmp.path(), "target");
        std::fs::write(target.join("CACHEDIR.TAG"), "Signature\n").unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(&outside, target.join("linked")).unwrap();

        assert_eq!(
            remove_condemned_tree(&target, Some("CACHEDIR.TAG"), None).unwrap(),
            TreeRemoval::Complete
        );
        assert!(
            outside.join("keep.txt").exists(),
            "following a symlink out of the tree would delete unrelated files"
        );
    }
}
