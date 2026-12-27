//! Gate definitions and gate result rows.

use super::*;

/// Snapshot of a gate definition (source of truth is `.aethyme/gates.toml`;
/// the row exists so gate_results stay interpretable after config changes).
#[derive(Debug, Clone, serde::Serialize)]
pub struct GateDef {
    pub name: String,
    pub command: String,
    /// Ascending = cheaper first.
    pub cost_tier: i64,
    /// JSON array of glob strings.
    pub triggers_json: String,
    /// JSON array of generic host resource requirements.
    pub resources_json: String,
    pub resource_ttl_seconds: i64,
    pub resource_wait_seconds: i64,
    pub managed_cache_json: Option<String>,
    /// Stable digest of every execution-relevant field.
    pub definition_hash: String,
    pub updated_at: i64,
}

/// Machine conditions a gate executed under, so a slow run can be told apart
/// from a loaded machine. Every field is `None` when it could not be read, and
/// all of them are `None` for a result that did not execute a command (a cache
/// hit, a cancellation, or an error raised before the command was reached):
/// the machine's state at that moment says nothing about the recorded run.
#[derive(Debug, Clone, Copy, Default, PartialEq, serde::Serialize)]
pub struct GateEnvironment {
    /// One-minute load average sampled just before the gate command started.
    pub load_avg_1m_start: Option<f64>,
    /// One-minute load average sampled once the gate command finished.
    pub load_avg_1m_end: Option<f64>,
    /// Logical CPUs, so a load average can be normalised across machines.
    pub cpu_count: Option<i64>,
    /// Free bytes on the filesystem the disk-headroom check measured.
    pub free_disk_bytes_start: Option<i64>,
    /// Free bytes on the same filesystem once a failing gate finished, read
    /// to tell a run that starved mid-way from a verdict (#288). Not stored
    /// with the result row; the gate log records the reading instead.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub free_disk_bytes_end: Option<i64>,
}

/// What a reusable gate verdict proves about the environment that produced it.
/// A missing digest means profile capture was incomplete, so the run cannot be
/// reused by the execution-profile cache.
#[derive(Debug, Clone, serde::Deserialize, serde::Serialize, PartialEq, Eq)]
pub struct GateCacheProvenance {
    pub execution_profile_digest: Option<String>,
    pub profile_scope: String,
}

/// Input for recording one gate run.
#[derive(Debug, Clone)]
pub struct NewGateResult {
    pub gate_name: String,
    pub tree_hash: String,
    pub definition_hash: String,
    pub status: GateStatus,
    pub failure_class: Option<GateFailureClass>,
    pub exit_code: Option<i64>,
    pub duration_ms: Option<i64>,
    pub wait_duration_ms: Option<i64>,
    pub first_output_ms: Option<i64>,
    pub output_bytes: Option<i64>,
    pub log_path: Option<String>,
    pub session_id: Option<i64>,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct GateResult {
    pub id: i64,
    pub gate_name: String,
    /// Git tree hash the gate ran against — the cache key.
    pub tree_hash: String,
    pub definition_hash: String,
    pub status: GateStatus,
    pub failure_class: Option<GateFailureClass>,
    pub exit_code: Option<i64>,
    pub duration_ms: Option<i64>,
    pub wait_duration_ms: Option<i64>,
    pub first_output_ms: Option<i64>,
    pub output_bytes: Option<i64>,
    pub log_path: Option<String>,
    pub session_id: Option<i64>,
    pub created_at: i64,
    pub cleared_at: Option<i64>,
    pub cleared_reason: Option<String>,
    #[serde(flatten)]
    pub environment: GateEnvironment,
}
