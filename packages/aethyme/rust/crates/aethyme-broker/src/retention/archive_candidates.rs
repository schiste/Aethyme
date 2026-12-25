//! Orphans and recovery archives a plan lists.

use super::*;

/// A host worktree root whose owning repository no longer exists.
///
/// Worktree storage is host-scoped but ownership records are repository-local,
/// so a deleted repository leaves its worktree tree with no database that can
/// ever account for it. The `.aethyme-worktree-root.json` breadcrumb is the
/// reverse pointer that makes these recoverable.
#[derive(Debug, Clone, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
pub struct GcOrphanCandidate {
    pub repository_key: String,
    pub worktree_root: String,
    pub repository_root: String,
    pub estimated_bytes: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub estimated_inodes: Option<u64>,
    /// Binds the reviewed plan to a registered root object, owner marker and
    /// saved filesystem identity. Older plans must be regenerated.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ownership_fingerprint: Option<String>,
    pub reason: String,
}

/// A recovery archive `finish cleanup resolve --archive` wrote for this
/// repository, past `recovery_archive_days` or no longer holding anything
/// unique. Only a reviewed `gc apply` removes one.
///
/// Every field is fixed when the archive is written, so a plan's digest does
/// not drift with the calendar: the age an operator sees is derived from
/// `created_at_ms` and the plan's evaluation time.
#[derive(Debug, Clone, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
pub struct GcRecoveryArchiveCandidate {
    pub path: String,
    pub session_id: i64,
    pub head: String,
    pub created_at_ms: i64,
    /// Every commit reached a delivery target and the archive holds no
    /// staged, unstaged or untracked changes: nothing in it exists only here.
    pub landed: bool,
    pub estimated_bytes: u64,
    pub reason: String,
}

/// Every archive under this repository's recovery archive directory, whether
/// or not a plan proposes it, so archives are never invisible. Reporting
/// only; not part of the digest.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
pub struct RecoveryArchiveInventory {
    pub root: String,
    pub count: usize,
    pub estimated_bytes: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub oldest_created_at_ms: Option<i64>,
    /// Archives the broker cannot vouch for -- no readable broker manifest,
    /// another repository's, or a session this repository never recorded --
    /// each with the reason. Reported, never proposed.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unowned: Vec<String>,
}
