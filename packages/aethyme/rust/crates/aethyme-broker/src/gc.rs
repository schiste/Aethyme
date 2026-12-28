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

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    mod apply_refusals;
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    mod plan_blockers;
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    mod sweep_deadline_refusals;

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
        RunBeforeRemoval {
            path: PathBuf,
            action: Option<Box<dyn FnOnce()>>,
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
                ArtifactSweepTestMutation::RunBeforeRemoval {
                    path: target,
                    action,
                } if target.as_path() == path => {
                    if let Some(action) = action.take() {
                        action();
                    }
                    Ok(())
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
        assert!(overlaps_live_worktree(
            &finished,
            std::slice::from_ref(&nested_live)
        ));
        // Resolved once for many roots, a live path spelled through a link
        // still shelters the folder it names.
        let link = tmp.path().join("link");
        std::os::unix::fs::symlink(tmp.path().join("worktrees"), &link).unwrap();
        let live = canonical_worktrees(&[link.join("finished/nested")]);
        assert!(overlaps_canonical_worktrees(&finished, &live));
        assert!(!overlaps_canonical_worktrees(&sibling, &live));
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
