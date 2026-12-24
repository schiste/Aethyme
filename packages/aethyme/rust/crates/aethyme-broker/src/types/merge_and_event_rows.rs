//! Merge queue, event, representation and pull request watch rows.

use super::*;

/// Exact verified commit candidate, kept separately from the stable queue
/// details JSON that older readers still consume.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct VerificationCandidate {
    /// Exact integration base the candidate was verified against.
    pub base: String,
    /// Session-owned pending commits incorporated in provenance order.
    pub inputs: Vec<String>,
    /// Exact resulting tree, from replay or a fully owned source DAG.
    pub tree: String,
    /// Commit object whose tree was gated.
    pub commit: String,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct MergeQueueEntry {
    pub id: i64,
    pub session_id: i64,
    pub head_commit: String,
    pub base_commit: String,
    pub status: MergeStatus,
    /// Tree written by `git merge-tree` when simulation succeeded.
    pub merged_tree: Option<String>,
    /// JSON details (conflict file list, gate summary, ...).
    pub details_json: Option<String>,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct MergeQueueStatusCount {
    pub status: MergeStatus,
    pub count: usize,
}

pub const MERGE_QUEUE_HISTORY_SCHEMA_VERSION: u32 = 1;

#[derive(Debug, Clone, serde::Serialize)]
pub struct MergeQueueHistoryPage {
    pub schema_version: u32,
    pub entries: Vec<MergeQueueEntry>,
    pub terminal_counts: Vec<MergeQueueStatusCount>,
    pub next_before_id: Option<i64>,
}

/// One append-only event. `schema_version` is per-row so readers can
/// interpret old rows after the event contract evolves.
#[derive(Debug, Clone, serde::Serialize)]
pub struct Event {
    pub id: i64,
    pub schema_version: i64,
    /// Unix epoch milliseconds.
    pub ts: i64,
    /// Dotted kind, e.g. `session.started`, `lease.overlap`, `gate.failed`.
    pub kind: String,
    pub session_id: Option<i64>,
    /// JSON payload.
    pub payload_json: Option<String>,
}

/// Why a session's work is considered present on the default branch.
///
/// Both values are computed, never asserted. The distinction is recorded
/// because it says how much the answer cost and how direct the evidence was:
/// `merge_time` was observed at the moment a provider merge or broker
/// promotion landed, while `history_walk` was reconstructed afterwards by
/// finding the commit that carried the content.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum RepresentationDiscovery {
    MergeTime,
    HistoryWalk,
}

impl RepresentationDiscovery {
    pub fn as_str(self) -> &'static str {
        match self {
            RepresentationDiscovery::MergeTime => "merge_time",
            RepresentationDiscovery::HistoryWalk => "history_walk",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "merge_time" => Some(RepresentationDiscovery::MergeTime),
            "history_walk" => Some(RepresentationDiscovery::HistoryWalk),
            _ => None,
        }
    }
}

/// A durable record that one session head's work reached the default branch.
///
/// `representing_commit` is `None` only where the branch already held the
/// session's net content, so no commit carried the work.
#[derive(Debug, Clone, serde::Serialize)]
pub struct SessionRepresentation {
    pub id: i64,
    pub session_id: i64,
    pub session_head: String,
    pub representing_commit: Option<String>,
    pub representing_ref: String,
    pub discovery: RepresentationDiscovery,
    pub pr_number: Option<i64>,
    pub paths_json: String,
    pub evidence: String,
    pub created_at: i64,
}

#[derive(Debug, Clone)]
pub struct NewSessionRepresentation {
    pub session_id: i64,
    pub session_head: String,
    pub representing_commit: Option<String>,
    pub representing_ref: String,
    pub discovery: RepresentationDiscovery,
    pub pr_number: Option<i64>,
    pub paths_json: String,
    pub evidence: String,
}

/// Durable cursor for PR follow-up routing. The broker stores a compact
/// fingerprint rather than every comment/review id, so the watch state
/// stays small and remains independent from GitHub's full API shape.
#[derive(Debug, Clone, serde::Serialize)]
pub struct PrWatchState {
    pub id: i64,
    pub target_branch: String,
    pub pr_number: i64,
    pub activity_fingerprint: String,
    pub marker: String,
    pub last_dispatch_at: Option<i64>,
    pub last_agent_session_id: Option<i64>,
    pub updated_at: i64,
}

#[derive(Debug, Clone)]
pub struct NewPrWatchState {
    pub target_branch: String,
    pub pr_number: i64,
    pub activity_fingerprint: String,
    pub marker: String,
    pub last_dispatch_at: Option<i64>,
    pub last_agent_session_id: Option<i64>,
}
