//! Meta keys of the sweep, its cursor and its diagnostics.

use super::*;

/// `meta` key holding the last autonomous artifact sweep time.
pub(in super::super) const ARTIFACT_SWEEP_STAMP_KEY: &str = "gc.artifact_sweep.last_run_ms";

/// Session id the last unfinished sweep stopped after.
///
/// Without it an interrupted pass restarts at the lowest session id, so a
/// budget smaller than one full scan services the head of the list forever and
/// never reaches the backlog behind it. An incompletely discovered worktree
/// is recorded as an incomplete pass, but the cursor still advances past it;
/// every later closed session gets a turn and no pass can claim completion
/// while any worktree was unclassified. The cadence stamp records *when* a
/// pass ran; this records *how far* it got (#222).
pub(in super::super) const ARTIFACT_SWEEP_CURSOR_KEY: &str = "gc.artifact_sweep.cursor_session_id";

/// When an unfinished pass last made progress on a broker open.
///
/// An unfinished pass withholds the cadence stamp so the backlog is not hidden
/// for a whole interval. Without this second stamp that made *every* broker
/// open resume the backlog: a repository whose backlog outlasts one budget
/// paid a full budget -- a minute under disk pressure -- on every `gh`, `note`
/// and hook call. Inline continuation is spaced by this instead.
pub(in super::super) const ARTIFACT_SWEEP_PROGRESS_KEY: &str = "gc.artifact_sweep.last_partial_ms";

/// Build caches that an unfinished pass was part-way through removing.
///
/// Unlinking a tree's contents updates its modification time, so without
/// this queue the next pass mistook its own partial removal for a writer and
/// protected an idle open session's half-removed cache for another idle
/// window. Legacy single-path values remain readable; multiple in-progress
/// trees are stored as a bounded JSON array.
pub(in super::super) const ARTIFACT_SWEEP_INTERRUPTED_KEY: &str =
    "gc.artifact_sweep.interrupted_path";

pub(in super::super) const ARTIFACT_SWEEP_INTERRUPTED_PATHS_MAX: usize = 32;

pub(in super::super) const ARTIFACT_SWEEP_INTERRUPTED_VALUE_MAX_BYTES: usize = 64 * 1024;

/// Typed recovery queue for arbitrary ignored directory roots. The legacy
/// interrupted-path queue remains catalog-only for older brokers.
pub(in super::super) const ARTIFACT_SWEEP_IGNORED_DIR_INTERRUPTED_KEY: &str =
    "gc.artifact_sweep.interrupted_ignored_directory";

pub(in super::super) const IGNORED_DIRECTORY_QUEUE_SCHEMA_VERSION: u32 = 1;

pub(in super::super) const ARTIFACT_SWEEP_DIAGNOSTIC_PATH_MAX_CHARS: usize = 128;

pub(in super::super) const ARTIFACT_SWEEP_BLOCKED_DIAGNOSTICS_MAX: usize = 32;

/// Last diagnosed unavailable marker set; replaced or cleared to avoid an
/// append-only event for every retry of the same blocked paths.
pub(in super::super) const ARTIFACT_SWEEP_BLOCKED_PATHS_KEY: &str =
    "gc.artifact_sweep.blocked_paths";

/// One namespaced JSON snapshot of the most recent completed sweep attempt.
/// It replaces the previous report, so routine maintenance does not grow the
/// event table on every pass.
pub(in super::super) const ARTIFACT_SWEEP_LAST_REPORT_KEY: &str = "gc.artifact_sweep.last_report";

pub(in super::super) const ARTIFACT_SWEEP_LAST_REPORT_MAX_BYTES: usize = 16 * 1024;

/// Bounded JSON for the capped diagnostic list: each entry has one path capped
/// to 128 characters plus a fixed reason and JSON framing.
pub(in super::super) const ARTIFACT_SWEEP_BLOCKED_PATHS_VALUE_MAX_BYTES: usize =
    ARTIFACT_SWEEP_BLOCKED_DIAGNOSTICS_MAX * (6 * ARTIFACT_SWEEP_DIAGNOSTIC_PATH_MAX_CHARS + 256);

/// Durable request for the detached, cache-only continuation worker.
pub(in super::super) const ARTIFACT_SWEEP_RECOVERY_REQUESTED_KEY: &str =
    "gc.artifact_sweep.recovery_requested_ms";

/// Highest recovery request generation completed by the cache-only worker.
pub(in super::super) const ARTIFACT_SWEEP_RECOVERY_COMPLETED_KEY: &str =
    "gc.artifact_sweep.recovery_completed_ms";

/// Retry time for an automatic continuation that made no filesystem progress.
pub(in super::super) const ARTIFACT_SWEEP_RETRY_AFTER_KEY: &str =
    "gc.artifact_sweep.retry_after_ms";

/// Where the worker's current lap without a single reclaimed entry began, as
/// `<start>:<0|1>:<last>`: the cursor it started at, 1 once the cursor wrapped
/// past the newest session, and the cursor its latest pass left.
pub(in super::super) const ARTIFACT_SWEEP_EMPTY_LAP_KEY: &str = "gc.artifact_sweep.empty_lap";

/// End of the rest the worker's cache lane takes after a whole empty lap.
pub(in super::super) const ARTIFACT_SWEEP_REST_UNTIL_KEY: &str = "gc.artifact_sweep.rest_until_ms";
