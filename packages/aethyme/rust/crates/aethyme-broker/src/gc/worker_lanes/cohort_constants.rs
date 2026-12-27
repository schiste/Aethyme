//! Cursors and intervals of the cleanup cohort.

use super::*;

/// `<alias_refresh_generation>:<ms>`: the complete lap the compaction lane
/// last saw and when it first saw it.
pub(in super::super) const CLEANUP_COHORT_LAP_VERIFIED_KEY: &str =
    "gc.artifact_sweep.cleanup_cohort_lap_verified";

/// Unresolved index rows one compaction pass marks dirty to re-resolve.
pub(in super::super) const CLEANUP_COHORT_UNRESOLVED_RETRY_ROWS: usize = 32;

/// The compaction lane's cohort-index catch-up walks for at most this long,
/// before (not out of) the compaction pass's own budget. It holds no lock
/// and deletes nothing, and every page is paced.
pub(in super::super) const COMPACT_INDEX_CATCH_UP_BUDGET: Duration = Duration::from_secs(30);

/// Where the next window of unresolved index rows to consider starts.
pub(in super::super) const CLEANUP_COHORT_UNRESOLVED_CURSOR_KEY: &str =
    "gc.artifact_sweep.cleanup_cohort_unresolved_cursor";

/// One unresolved index row is re-resolved at most this often.
pub(in super::super) const CLEANUP_COHORT_UNRESOLVED_RETRY_INTERVAL: Duration =
    Duration::from_secs(30 * 60);

/// Unresolved index rows one pass reads to choose retries from.
pub(in super::super) const CLEANUP_COHORT_UNRESOLVED_SCAN_ROWS: usize = 1_024;

/// JSON map of session id to when the compaction lane last queued that
/// unresolved index row for re-resolution.
pub(in super::super) const CLEANUP_COHORT_UNRESOLVED_RETRIED_KEY: &str =
    "gc.artifact_sweep.cleanup_cohort_unresolved_retried";
