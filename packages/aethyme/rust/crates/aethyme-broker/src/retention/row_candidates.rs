//! Rows and files a plan lists.

use super::*;

#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, serde::Deserialize, serde::Serialize,
)]
#[serde(rename_all = "snake_case")]
pub enum GcRowKind {
    Event,
    GateResult,
    Advisory,
    EntryExposure,
    IntegrationReconciliationEntry,
    MergeQueue,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
pub struct GcRowCandidate {
    pub kind: GcRowKind,
    pub id: i64,
    pub recorded_at: i64,
    pub estimated_bytes: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub gate_log_path: Option<String>,
    /// SHA-256 of the complete reviewed SQLite row, including column names
    /// and typed values. Older journals omit this field; a present row then
    /// fails closed during replay, while an absent row remains idempotent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub content_fingerprint: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum GcFileAction {
    Delete,
    Rewrite,
}

/// The only file a GC plan ever rewrites rather than deletes.
pub(crate) const COMMAND_METRICS_LOG: &str = ".aethyme/logs/command-metrics.jsonl";

#[derive(Debug, Clone, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
pub struct GcFileCandidate {
    pub path: String,
    pub action: GcFileAction,
    pub before_sha256: String,
    pub after_sha256: Option<String>,
    pub bytes_before: u64,
    pub bytes_after: u64,
    pub source_row_ids: Vec<i64>,
}
