//! Meta keys of checkout cleanup, retirement and compaction requests.

use super::*;

/// Separate durable request for whole-checkout cleanup deferred by an ordinary
/// automatic pass. Cache-only recovery requests never set this marker.
pub(crate) const AUTO_CHECKOUT_CLEANUP_REQUESTED_KEY: &str =
    "gc.artifact_sweep.checkout_cleanup_requested_ms";

/// Highest whole-checkout cleanup request generation completed by its lane.
pub(crate) const AUTO_CHECKOUT_CLEANUP_COMPLETED_KEY: &str =
    "gc.artifact_sweep.checkout_cleanup_completed_ms";

/// Backoff for a whole-checkout cleanup continuation that made no progress.
pub(crate) const AUTO_CHECKOUT_CLEANUP_RETRY_AFTER_KEY: &str =
    "gc.artifact_sweep.checkout_cleanup_retry_after_ms";

/// Separate bounded request for open-session retirement. Its retry is
/// independent of closed-checkout grace and physical-removal cooldowns.
pub(in super::super) const SESSION_RETIREMENT_STATE_KEY: &str =
    "gc.artifact_sweep.session_retirement_state";

pub(in super::super) const SESSION_RETIREMENT_STATE_VERSION: u8 = 1;

pub(in super::super) const SESSION_RETIREMENT_STATE_CAS_ATTEMPTS: usize = 4;

#[derive(Debug, Clone, Copy, serde::Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
pub(in super::super) struct SessionRetirementRequestState {
    pub(in super::super) version: u8,
    pub(in super::super) requested_generation: i64,
    pub(in super::super) completed_generation: i64,
    pub(in super::super) retry_after_ms: i64,
}

impl Default for SessionRetirementRequestState {
    fn default() -> Self {
        Self {
            version: SESSION_RETIREMENT_STATE_VERSION,
            requested_generation: 0,
            completed_generation: 0,
            retry_after_ms: 0,
        }
    }
}

/// One-time bounded backfill of retained closed Spawned rows when the opt-in
/// compact policy is enabled. This schedules witnessed candidates; the
/// per-session outbox and fresh removal proof remain authoritative.
pub(in super::super) const AUTO_COMPACT_BACKFILL_REQUESTED_KEY: &str =
    "gc.artifact_sweep.compact_backfill_requested_ms";

pub(in super::super) const AUTO_COMPACT_BACKFILL_COMPLETED_KEY: &str =
    "gc.artifact_sweep.compact_backfill_completed_ms";

pub(in super::super) const AUTO_COMPACT_BACKFILL_RETRY_AFTER_KEY: &str =
    "gc.artifact_sweep.compact_backfill_retry_after_ms";

pub(in super::super) const AUTO_COMPACT_BACKFILL_CURSOR_KEY: &str =
    "gc.artifact_sweep.compact_backfill_cursor";

pub(in super::super) const AUTO_COMPACT_BACKFILL_HIGH_WATER_KEY: &str =
    "gc.artifact_sweep.compact_backfill_high_water";

pub(in super::super) const AUTO_COMPACT_POLICY_ENABLED_KEY: &str =
    "gc.artifact_sweep.compact_policy_enabled";

/// Bounded last-worker result; overwritten each run rather than appended.
pub(in super::super) const ARTIFACT_SWEEP_WORKER_STATUS_KEY: &str =
    "gc.artifact_sweep.worker_status";

/// JSON [`UnattendedPacingSummary`] of the last detached worker run.
pub(in super::super) const ARTIFACT_SWEEP_PACING_SUMMARY_KEY: &str =
    "gc.artifact_sweep.last_unattended_pacing";

/// Deferred requests that found this repository's worker alive since the last
/// run began.
pub(in super::super) const ARTIFACT_SWEEP_COALESCED_REQUESTS_KEY: &str =
    "gc.artifact_sweep.coalesced_requests";

/// The detached worker holds its repository singleton for this long before it
/// reads the backlog, so a burst of `finish` calls is served by one run.
pub(crate) const ARTIFACT_WORKER_COALESCE_WINDOW: Duration = Duration::from_secs(2);

/// Host-wide single deleter: one unattended worker deletes at a time across
/// every repository on the machine. The unattended pacer takes this lock
/// right before each deletion and gives it back after it (see
/// `unattended_pacing`); judging, counting and waits never hold it. It is an
/// OS advisory lock, so a holder that dies releases it.
pub(in super::super) const HOST_DELETER_LOCK_FILE: &str = "gc-unattended-deleter.lock";

/// The lock one detached artifact worker holds for its whole life, whichever
/// repository it serves. The deleter lock above serialises only the unlinks:
/// five repositories' workers, each walking its own tree or listing archives,
/// kept a USB volume at thousands of small operations a second.
pub(in super::super) const HOST_WORKER_LOCK_FILE: &str = "gc-artifact-worker-host.lock";

pub(in super::super) const ARTIFACT_SWEEP_META_PREFIX: &str = "gc.artifact_sweep.";

pub(in super::super) const ARTIFACT_SWEEP_LEGACY_SCALAR_MAX_BYTES: usize = 4 * 1024;
