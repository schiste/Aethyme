//! What pacing did in this process.

use super::*;

/// Telemetry for one detached worker run, surfaced as
/// `last_artifact_sweep.unattended_pacing` in `broker status --json`.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct UnattendedPacingSummary {
    /// Wall-clock milliseconds when this summary was recorded.
    pub at_ms: i64,
    /// Configured limit; `None` when the limiter is off.
    pub unlinks_per_second_limit: Option<u32>,
    /// The configuration could not be read; the default limit applied.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub config_error: Option<String>,
    /// Which priority reductions the platform accepted.
    pub priority: BackgroundPriority,
    /// Entries (files, symlinks and directories) removed under pacing.
    pub entries_removed: u64,
    /// Logical regular-file bytes observed for those entries.
    pub logical_bytes_removed: u64,
    /// Milliseconds from installing the pacer to this summary.
    pub elapsed_ms: u64,
    /// `entries_removed` per second of `elapsed_ms`.
    pub removal_rate_per_second: u64,
    /// Milliseconds the token bucket slept.
    pub limiter_sleep_ms: u64,
    /// Milliseconds the scan rate limit of the shared preparation cache
    /// measurement slept; omitted when zero.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub scan_limiter_sleep_ms: u64,
    /// Milliseconds paused because memory pressure was above normal.
    pub memory_pause_ms: u64,
    /// Milliseconds waited because load (or Linux I/O pressure) was far
    /// above the core count, each wait bounded before removal proceeded.
    pub load_pause_ms: u64,
    /// Times removal stopped resumably because the memory pressure pause
    /// budget or the deadline ran out while memory pressure persisted. Load
    /// never stops removal.
    pub pressure_yields: u64,
    /// Times a pressure check proceeded at the throttled rate because load
    /// (or Linux I/O pressure) stayed elevated through its bounded wait.
    #[serde(default)]
    pub load_throttled: u64,
    /// Milliseconds waited because memory pressure was at the warning level,
    /// each wait bounded like a load wait; none of it spends the critical
    /// pause budget. Omitted when zero.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub memory_warning_pause_ms: u64,
    /// Times a pressure check proceeded throttled because memory pressure
    /// stayed at the warning level through its bounded wait. Omitted when
    /// zero.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub memory_warning_throttled: u64,
    /// Milliseconds spent waiting for the host-wide single-deleter lock,
    /// summed over every deletion of the run (each waits at most
    /// [`HOST_DELETER_ACQUIRE_WAIT`]).
    pub host_lock_wait_ms: u64,
    /// Milliseconds this run held the host-wide single-deleter slot.
    #[serde(default)]
    pub host_slot_held_ms: u64,
    /// Milliseconds of `host_slot_held_ms` not spent sleeping: deleting and
    /// the bookkeeping around it. The rest is the rate limiter paying for
    /// what was deleted.
    #[serde(default)]
    pub host_slot_deleting_ms: u64,
    /// Times this run took the slot.
    #[serde(default)]
    pub host_slot_acquisitions: u64,
    /// Times a deletion was put off because another repository's worker
    /// kept the slot through the bounded wait.
    #[serde(default)]
    pub host_slot_busy: u64,
    /// Milliseconds spent waiting for a host-wide judging permit.
    #[serde(default)]
    pub judge_permit_wait_ms: u64,
    /// Times every judging permit stayed taken through the wait and the
    /// slice ended with a short retry.
    #[serde(default)]
    pub judge_permit_busy: u64,
    /// Times the host directory stopped holding the slot (deletion went on
    /// unserialised) and times it held it again afterwards.
    #[serde(default)]
    pub host_slot_unavailable: u64,
    #[serde(default)]
    pub host_slot_recovered: u64,
    /// Deferred requests that found this repository's worker already alive
    /// and were served by this run instead of starting another.
    pub requests_coalesced: u64,
    /// Disk-pressure mode lifted the rate limit for at least one pass.
    pub rate_lifted_for_disk_pressure: bool,
}

pub(super) fn is_zero(value: &u64) -> bool {
    *value == 0
}

/// The installed pacer's telemetry so far, or `None` in foreground commands.
pub(crate) fn current_summary(at_ms: i64) -> Option<UnattendedPacingSummary> {
    with_active(None, |pacer| Some(pacer.summary(at_ms)))
}
