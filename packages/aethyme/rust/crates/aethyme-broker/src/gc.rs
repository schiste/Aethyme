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

mod apply;
pub(crate) mod background_priority;
mod checkout_cleanup;
pub(crate) mod coordination;
mod discovery;
pub(crate) mod due_check;
mod journal;
#[cfg(test)]
mod journal_drift_tests;
mod lock;
mod metrics_log;
pub(crate) mod metrics_trim;
pub(crate) mod pass_pacing;
mod planning;
mod removal_slice;
mod resume_backoff;
mod session_retirement;
mod sweep;
mod sweep_state;
mod tree_removal;
pub(crate) mod unattended_pacing;
mod worker_lanes;
mod worker_process;

use discovery::{
    AdmissionDue, ArtifactCandidates, ArtifactExclusions, ArtifactScan, BoundedArtifactDiscovery,
    artifact_witness_for_with_extras, canonical_worktrees, collect_artifact_dirs_bounded,
    collect_artifact_dirs_bounded_with_opaque_ignored_roots, collect_artifact_dirs_with_extras,
    collect_artifact_scan, collect_artifact_scan_until, days_between, declined_artifacts,
    discover_ignored_directory_roots_bounded, is_real_directory, now_ms,
    overlaps_canonical_worktrees, overlaps_live_worktree, recovery_archive_disposition,
    sum_inode_estimates,
};
#[cfg(test)]
use discovery::{
    artifact_witness_for, collect_artifact_dirs, is_known_artifact_name,
    recovery_archive_minimum_age_elapsed,
};
pub(crate) use discovery::{cutoff, orphan_root_archive_refusal, utc_day_floor_ms};
pub use journal::GC_PLAN_SCHEMA_VERSION;
#[cfg(test)]
use journal::{GC_JOURNAL_ARCHIVE_PREFIX, GC_JOURNAL_ARCHIVE_SUFFIX};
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
use planning::scoped_artifact_sweep_key;
use removal_slice::{
    ARTIFACT_WORKER_CACHE_LANE_MIN, ARTIFACT_WORKER_CACHE_PASS_SLICE,
    ARTIFACT_WORKER_CAPACITY_REMOVAL_LOCK_BUSY_RETRY_MS, ARTIFACT_WORKER_CAPACITY_REMOVAL_SLICE,
    ARTIFACT_WORKER_GC_LOCK_YIELD, ARTIFACT_WORKER_STEADY_IDLE_RETRY_MS, SANDBOXED_WORKER_WAIT_KEY,
    SANDBOXED_WORKER_WAIT_MS, capacity_allowance_per_run,
};
#[cfg(test)]
use removal_slice::{
    ARTIFACT_WORKER_CAPACITY_REMOVAL_LAP_PROGRESS_RETRY_MS,
    ARTIFACT_WORKER_CAPACITY_REMOVAL_LAP_RETRY_MS, ARTIFACT_WORKER_CAPACITY_REMOVAL_MIN_SLICE,
    ARTIFACT_WORKER_CAPACITY_REMOVAL_PRESSURE_RETRY_MS, ARTIFACT_WORKER_CAPACITY_REMOVAL_RETRY_MS,
    ARTIFACT_WORKER_LOAD_THROTTLE_GAP_MS, ARTIFACT_WORKER_MEMORY_WARNING_THROTTLE_GAP_MS,
    capacity_lock_gap, capacity_removal_retry_ms, capacity_slice_blocked_by_pressure,
    capacity_slice_selection_ran, capacity_slice_stop_before_pass, capacity_stop_retry_ms,
    out_of_time_retry_ms, percent_of, pressure_blocked_retry_ms, slice_made_no_progress,
    steady_pass_continues, steady_removal_retry_ms, steady_slice_lap_idle,
    steady_slice_may_continue, tally_worker_run_slice,
};
pub(crate) use removal_slice::{CapacitySliceLimits, CheckoutRemovalTrigger};
#[cfg(test)]
pub(crate) use removal_slice::{CapacitySliceStop, CapacitySliceSummary, SlicePressure};
use sweep_state::SESSION_RETIREMENT_STATE_CAS_ATTEMPTS;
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
pub use worker_lanes::INLINE_ARTIFACT_SWEEP_BUDGET_MS;
#[cfg(test)]
use worker_lanes::{
    AFTER_COHORT_INDEX_READ_FOR_TEST, ARTIFACT_WORKER_POST_BOOT_HOLD,
    AUTO_CHECKOUT_CLEANUP_WORKER_RESERVE, AUTO_COMPACT_CHECKOUT_WORKER_ADMISSION_MINIMUM,
    AUTO_COMPACT_CHECKOUT_WORKER_RESERVE, POST_BOOT_UPTIME_FOR_TEST,
    SESSION_RETIREMENT_WORKER_MAX_PASSES, SESSION_RETIREMENT_WORKER_RUN_BUDGET,
    WORKER_LANE_GATES_OPEN_FOR_TEST, artifact_worker_cache_lane_duration,
    artifact_worker_cache_pass_budget, artifact_worker_post_boot_hold,
    artifact_worker_post_boot_hold_now, compact_checkout_worker_pass_budget,
    post_boot_hold_remaining, worker_retirement_run_budget,
};
use worker_lanes::{
    AUTO_CHECKOUT_CLEANUP_FOREGROUND_RESERVE, AUTO_CHECKOUT_CLEANUP_WORKER_PASS_BUDGET,
    AUTO_COMPACT_BACKFILL_PAGE_SIZE, AUTO_COMPACT_BACKFILL_RETRY_MS,
    AUTO_COMPACT_CHECKOUT_BATCH_SIZE, CLEANUP_COHORT_LAP_VERIFIED_KEY,
    CLEANUP_COHORT_UNRESOLVED_CURSOR_KEY, CLEANUP_COHORT_UNRESOLVED_RETRIED_KEY,
    CLEANUP_COHORT_UNRESOLVED_RETRY_INTERVAL, CLEANUP_COHORT_UNRESOLVED_RETRY_ROWS,
    CLEANUP_COHORT_UNRESOLVED_SCAN_ROWS, COMPACT_INDEX_CATCH_UP_BUDGET,
    INLINE_PARTIAL_PASS_SPACING_MS, PREPARATION_ROTATION_DEBT_PROBE_BUDGET,
    PREPARATION_ROTATION_DEBT_PROBE_MAX_ENTRIES, SESSION_RETIREMENT_GC_LOCK_POLL,
    SESSION_RETIREMENT_GC_LOCK_WAIT, SESSION_RETIREMENT_LOCK_BUSY_RETRY_MS,
    SESSION_RETIREMENT_WORKER_PASS_BUDGET, SESSION_RETIREMENT_WORKER_RESERVE,
    SESSION_RETIREMENT_WORKER_RETRY_MS, cleanup_cohort_full_lap_interval_ms,
    compact_checkout_pending_is_due, interval_elapsed, last_artifact_sweep_lane,
    note_artifact_sweep_lane, run_compact_checkout_candidates,
};
#[cfg(test)]
use worker_process::host_deleter_lock_directory;
#[cfg(test)]
pub(crate) use worker_process::{HARD_RETRY_BETWEEN_SLICES, acquire_artifact_sweep_worker_lock};
pub(crate) use worker_process::{
    HostDeleterSlot, HostWorkerSlot, artifact_worker_runtime_is_aligned,
    background_process_is_suppressed, current_io_policy, git_child_wants_ordinary_io,
    host_artifact_worker_is_running_in, install_unattended_deletion_pacing,
    lower_artifact_worker_priority, measurement_host_lock_directory, raise_git_child_before_exec,
    raise_retirement_lane_priority, raise_scheduled_sweep_priority, raise_trash_deleter_priority,
    set_storage_migration_io, set_trash_deleter_io_yield,
    take_artifact_sweep_worker_lock_after_handoff, trash_deleter_io_switch,
    try_artifact_sweep_worker_lock, try_host_artifact_worker_slot, wait_for_host_deleter_slot,
};
#[cfg(test)]
use worker_process::{artifact_sweep_worker_lock_file, newer_installed_pair};
use worker_process::{
    artifact_worker_binaries, artifact_worker_process_is_suppressed,
    configure_artifact_worker_process_group, note_continuation_upgrade, real_broker_run_dir,
    running_worker_binaries, worker_retry_pending,
};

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

#[cfg(test)]
mod tests;
