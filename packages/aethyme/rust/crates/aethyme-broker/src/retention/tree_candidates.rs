//! Worktrees, artifacts and gate caches a plan lists.

use super::*;

#[derive(Debug, Clone, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
pub struct GcWorktreeCandidate {
    pub session_id: i64,
    pub worktree_path: String,
    pub worktree_present: bool,
    pub branch_ref: String,
    pub branch_tip: Option<String>,
    pub estimated_bytes: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub estimated_inodes: Option<u64>,
    pub closed_at: i64,
}

/// A git-ignored build directory inside a retained worktree.
///
/// Reclaiming these is provenance-neutral: they hold no committed work, so
/// they are recoverable by rebuilding and are considered independently of the
/// worktree's own cleanup disposition.
#[derive(Debug, Clone, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
pub struct GcArtifactCandidate {
    pub session_id: i64,
    pub worktree_path: String,
    /// Path of the build directory relative to the worktree root.
    pub relative_dir: String,
    pub estimated_bytes: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub estimated_inodes: Option<u64>,
    pub idle_days: u32,
}

/// One entry of this repository's managed gate cache that a reviewed
/// `gc apply` may remove (#295).
///
/// Every field is part of the authorization digest, sizes and last use
/// included: a gate that ran between plan and apply changes them, and an
/// operator who approved removing an idle cache has not approved removing one
/// that just became warm again.
#[derive(Debug, Clone, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
pub struct GcGateCacheCandidate {
    /// Directory name under the repository's gate cache root.
    pub entry: String,
    /// The gate's `managed_cache.key` this directory belongs to; the host
    /// resource lease a running gate holds is named after it.
    pub cache_key: String,
    pub path: String,
    pub estimated_bytes: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub estimated_inodes: Option<u64>,
    pub last_used_at_ms: i64,
    pub age_days: u32,
    pub reason: String,
}
