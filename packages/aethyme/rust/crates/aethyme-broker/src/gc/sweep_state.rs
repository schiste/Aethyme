//! What the artifact sweep remembers: its limits, keys, reports and interrupted paths.

use super::*;

mod budget;
mod deadlines;
mod diagnostics;
mod discovery_budget;
mod ignored_policy_checks;
mod ignored_queue;
mod interrupted_paths;
mod interrupted_prune_delete;
mod interrupted_revocation_removal;
mod interrupted_state;
mod interrupted_types;
mod lane_types;
mod meta_keys;
mod report;
mod report_types;
mod request_keys;
mod session_pages;
mod worker_limits;

pub(super) use budget::{
    artifact_sweep_budget_ms, artifact_sweep_budget_roots_for_scope,
    artifact_sweep_headroom_threshold, artifact_sweep_worktree_roots_from_plan,
};
pub(super) use deadlines::{
    artifact_sweep_deadlines, foreground_checkout_cleanup_reserve, scope_runs_checkout_cleanup,
};
pub(super) use diagnostics::{bounded_artifact_diagnostic_path, summarize_artifact_sweep_blockers};
pub(crate) use discovery_budget::MANUAL_GC_PLAN_BUDGET;
#[cfg(test)]
pub(super) use discovery_budget::artifact_sweep_discovery_entry_budget_from;
pub(super) use discovery_budget::{
    ARTIFACT_SCAN_DEPTH, ARTIFACT_SWEEP_DISCOVERY_ENTRY_BUDGET,
    artifact_sweep_discovery_entry_budget,
};
pub use discovery_budget::{
    HEALTH_CHECK_ARTIFACT_SCAN_BUDGET, TEST_ARTIFACT_SWEEP_DISCOVERY_ENTRIES_ENV,
    UNCLASSIFIED_ARTIFACT_REPORT_THRESHOLD_BYTES,
};
pub(super) use ignored_policy_checks::{
    has_parent_dir_component, ignored_directory_sweep_policy_allows_checkout,
    ignored_listing_has_directory_root,
};
pub(super) use ignored_queue::{
    decode_interrupted_ignored_directories, encode_interrupted_ignored_directories,
    persist_interrupted_ignored_directories,
};
pub(super) use interrupted_paths::{encode_interrupted_paths, persist_interrupted_paths};
pub(super) use interrupted_prune_delete::prune_absent_interrupted_paths;
pub(super) use interrupted_revocation_removal::{
    ScopedArtifactSweepWriter, revoke_interrupted_paths_under_root,
};
pub(super) use interrupted_state::{decode_interrupted_paths, interrupted_tree_state};
pub(super) use interrupted_types::{
    ArtifactSweepRemovalProgress, BlockedInterruptedPath, InterruptedTreeState,
    RevokedInterruptedPath,
};
use interrupted_types::{
    InterruptedIgnoredDirectory, InterruptedIgnoredDirectoryKind, InterruptedIgnoredDirectoryQueue,
};
pub use lane_types::{ArtifactSweepLane, CheckoutTrashBacklog};
pub(super) use meta_keys::{
    ARTIFACT_SWEEP_BLOCKED_DIAGNOSTICS_MAX, ARTIFACT_SWEEP_BLOCKED_PATHS_KEY,
    ARTIFACT_SWEEP_BLOCKED_PATHS_VALUE_MAX_BYTES, ARTIFACT_SWEEP_CURSOR_KEY,
    ARTIFACT_SWEEP_EMPTY_LAP_KEY, ARTIFACT_SWEEP_IGNORED_DIR_INTERRUPTED_KEY,
    ARTIFACT_SWEEP_INTERRUPTED_KEY, ARTIFACT_SWEEP_INTERRUPTED_PATHS_MAX,
    ARTIFACT_SWEEP_INTERRUPTED_VALUE_MAX_BYTES, ARTIFACT_SWEEP_LAST_REPORT_KEY,
    ARTIFACT_SWEEP_LAST_REPORT_MAX_BYTES, ARTIFACT_SWEEP_PROGRESS_KEY,
    ARTIFACT_SWEEP_RECOVERY_COMPLETED_KEY, ARTIFACT_SWEEP_RECOVERY_REQUESTED_KEY,
    ARTIFACT_SWEEP_REST_UNTIL_KEY, ARTIFACT_SWEEP_RETRY_AFTER_KEY, ARTIFACT_SWEEP_STAMP_KEY,
};
use meta_keys::{ARTIFACT_SWEEP_DIAGNOSTIC_PATH_MAX_CHARS, IGNORED_DIRECTORY_QUEUE_SCHEMA_VERSION};
pub use report::{ArtifactSweepLegacyUnscopedState, ArtifactSweepReport};
pub(crate) use report_types::ArtifactSweepScope;
pub use report_types::{
    ArtifactSweepBlockerExample, ArtifactSweepBlockerSummary, ArtifactSweepLastReport,
    ArtifactSweepOutcome,
};
pub(super) use request_keys::SESSION_RETIREMENT_STATE_CAS_ATTEMPTS;
pub(super) use request_keys::{
    ARTIFACT_SWEEP_COALESCED_REQUESTS_KEY, ARTIFACT_SWEEP_LEGACY_SCALAR_MAX_BYTES,
    ARTIFACT_SWEEP_META_PREFIX, ARTIFACT_SWEEP_PACING_SUMMARY_KEY,
    ARTIFACT_SWEEP_WORKER_STATUS_KEY, AUTO_COMPACT_BACKFILL_COMPLETED_KEY,
    AUTO_COMPACT_BACKFILL_CURSOR_KEY, AUTO_COMPACT_BACKFILL_HIGH_WATER_KEY,
    AUTO_COMPACT_BACKFILL_REQUESTED_KEY, AUTO_COMPACT_BACKFILL_RETRY_AFTER_KEY,
    AUTO_COMPACT_POLICY_ENABLED_KEY, HOST_DELETER_LOCK_FILE, HOST_WORKER_LOCK_FILE,
    SESSION_RETIREMENT_STATE_KEY, SESSION_RETIREMENT_STATE_VERSION, SessionRetirementRequestState,
};
pub(crate) use request_keys::{
    ARTIFACT_WORKER_COALESCE_WINDOW, AUTO_CHECKOUT_CLEANUP_COMPLETED_KEY,
    AUTO_CHECKOUT_CLEANUP_REQUESTED_KEY, AUTO_CHECKOUT_CLEANUP_RETRY_AFTER_KEY,
};
pub(super) use session_pages::ClosedSessionPages;
pub(super) use worker_limits::{
    ARTIFACT_SWEEP_EMPTY_LAP_REST_MS, ARTIFACT_SWEEP_POSTPONED_REASONS,
    ARTIFACT_SWEEP_WORKER_MAX_DURATION, ARTIFACT_SWEEP_WORKER_MAX_PASSES,
    ARTIFACT_SWEEP_WORKER_NO_PROGRESS_PASSES, ARTIFACT_SWEEP_WORKER_RETRY_MS,
    AUTO_CHECKOUT_CLEANUP_WORKER_MAX_PASSES, CHECKOUT_RETIREMENT_WORKER_BUDGET, empty_lap_step,
};
pub(crate) use worker_limits::{
    ARTIFACT_SWEEP_WORKER_ENV, RETIRE_LANE_ACTION, TRASH_CATCHUP_ACTION,
    TRASH_CATCHUP_WORKER_STARTED_ENV,
};
