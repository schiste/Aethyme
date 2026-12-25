//! The gate cache inventory and declined artifacts.

use super::*;

/// Why one gate cache entry is or is not proposed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum GcGateCacheDisposition {
    /// Proposed: least recently used beyond the budget, or an interrupted
    /// rotation whose process is gone.
    Reclaimable,
    /// A running gate, a live gate process, or an unreadable lease registry
    /// may be using it. Never proposed.
    Held,
    /// The most recently used entry of its kind, which the next gate of that
    /// kind reuses. Kept whatever the budget unless the plan was made with
    /// `--include-active-gate-cache`.
    Active,
    /// An older entry recently used enough to fit the budget; kept warm.
    WithinBudget,
    /// Not sized on this pass, so it cannot be ranked against the budget.
    Unmeasured,
}

/// One directory under this repository's gate cache root, proposed or not.
#[derive(Debug, Clone, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
pub struct GcGateCacheEntry {
    pub entry: String,
    pub cache_key: String,
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub estimated_bytes: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub estimated_inodes: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_used_at_ms: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub age_days: Option<u32>,
    pub disposition: GcGateCacheDisposition,
    pub reason: String,
}

/// This repository's managed gate cache, as `gc plan` found it (#295).
///
/// The cache lives under the per-user cache directory, not beside any
/// worktree, which is why no earlier `gc plan` total ever counted it. Only
/// this repository's subdirectory is inventoried: another repository's gate
/// cache belongs to that repository's broker. Reporting only -- the digest
/// covers [`GcPlan::gate_caches`], never this.
#[derive(Debug, Clone, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
pub struct GcGateCacheInventory {
    /// `<host cache dir>/gates/<repository key>`.
    pub root: String,
    pub repository_key: String,
    pub budget_bytes: u64,
    /// Every sized entry, reclaimable or not.
    pub total_bytes: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub total_inodes: Option<u64>,
    pub reclaimable_bytes: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reclaimable_inodes: Option<u64>,
    pub held_bytes: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub held_inodes: Option<u64>,
    /// Bytes in the most recently used entry of each kind, kept because the
    /// next gate reuses them. Outside the budget, like held bytes.
    #[serde(default)]
    pub active_bytes: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_inodes: Option<u64>,
    /// Whether this plan was made with `--include-active-gate-cache`, which
    /// proposes those entries too at the cost of a cold next gate.
    #[serde(default)]
    pub include_active: bool,
    /// Repository-wide reasons every entry is held: live gate pidfiles and
    /// gate owner locks some process holds right now. Empty when none.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub holders: Vec<String>,
    pub entries: Vec<GcGateCacheEntry>,
}

/// A large git-ignored directory that was deliberately not classified as
/// regenerable artifact output. This is evidence for an operator, never a GC
/// candidate: the broker does not infer that an arbitrary ignored directory is
/// safe to delete.
#[derive(Debug, Clone, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
pub struct GcDeclinedArtifact {
    pub session_id: i64,
    pub worktree_path: String,
    /// Path of the ignored directory relative to the worktree root.
    pub relative_dir: String,
    pub estimated_bytes: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub estimated_inodes: Option<u64>,
    pub reason: String,
}
