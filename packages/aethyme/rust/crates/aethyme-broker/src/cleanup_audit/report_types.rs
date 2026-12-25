//! What an audit reports.

use super::*;

/// Where a checkout's committed work is represented.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum CommittedWork {
    InTarget {
        evidence: LandingEvidence,
        #[serde(skip_serializing_if = "Option::is_none")]
        landed_by: Option<String>,
    },
    /// Not on the proof ref, but on the integration branch or the local
    /// target branch.
    IntegrationOnly {
        refs: Vec<String>,
    },
    /// Not in the target or integration, but reachable from a remote branch
    /// (typically an open pull request's head), so not lost with the checkout.
    RemoteBranchOnly {
        refs: Vec<String>,
    },
    /// Commits whose content exists only on this checkout's head or branch.
    WorktreeOnly {
        unique_commits: u64,
    },
    Unknown {
        reason: String,
    },
}

impl CommittedWork {
    /// Higher is more to lose; the worst of a head and a diverging branch
    /// speaks for the item.
    pub(super) fn severity(&self) -> u8 {
        match self {
            Self::InTarget { .. } => 0,
            Self::IntegrationOnly { .. } => 1,
            Self::RemoteBranchOnly { .. } => 2,
            Self::Unknown { .. } => 3,
            Self::WorktreeOnly { .. } => 4,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum AuditDisposition {
    /// A session is using the checkout.
    Live,
    /// Uncommitted tracked or untracked changes.
    Dirty,
    /// Commits exist only here.
    WorktreeOnly,
    /// Nothing records what the item held, or it could not be inspected.
    UnknownProvenance,
    /// Durable on a remote branch, not in the target or integration.
    RemoteBranchOnly,
    /// Represented on integration or the local branch, not the proof ref.
    IntegrationOnly,
    /// Only Git administrative metadata or an empty session record remains.
    MissingCheckoutMetadata,
    /// Represented on the proof ref.
    InTarget,
}

impl AuditDisposition {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Live => "live",
            Self::Dirty => "dirty",
            Self::WorktreeOnly => "worktree_only",
            Self::UnknownProvenance => "unknown_provenance",
            Self::RemoteBranchOnly => "remote_branch_only",
            Self::IntegrationOnly => "integration_only",
            Self::MissingCheckoutMetadata => "missing_checkout_metadata",
            Self::InTarget => "in_target",
        }
    }
}

/// Recorded association and last observation; neither is a live GitHub query.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct AuditPullRequest {
    pub repository: String,
    pub number: i64,
    pub observed_state: Option<String>,
    pub observed_at: Option<i64>,
    pub merged_at: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct AuditItem {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    pub owner: AuditOwner,
    pub checkout: CheckoutState,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub branch_tip: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub head: Option<String>,
    /// Tracked paths with staged or unstaged changes.
    pub tracked_changes: usize,
    /// Untracked, unignored paths.
    pub untracked_files: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub committed: Option<CommittedWork>,
    /// Measured bytes on disk; absent when not measured.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bytes: Option<u64>,
    pub disposition: AuditDisposition,
    /// Independent work classification, even when the session is still open.
    pub work_state: &'static str,
    /// Recorded links only. An empty list does not establish that no PR exists.
    pub pull_requests: Vec<AuditPullRequest>,
    /// Whether the reviewed cleanup apply would remove this item.
    pub removable: bool,
    pub evidence: Vec<String>,
    /// Why the item is retained. Absent only when `removable`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub blocker: Option<String>,
    pub next_action: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize)]
pub struct AuditSummary {
    pub item_count: usize,
    /// Count per disposition, keyed by its snake_case name. Every disposition
    /// is present, so an absent zero is never mistaken for an unchecked one.
    pub by_disposition: BTreeMap<String, usize>,
    /// Counts of work states, independent of session lifecycle.
    pub by_work_state: BTreeMap<String, usize>,
    pub removable_count: usize,
    pub measured_bytes: u64,
    pub removable_bytes: u64,
    pub unmeasured_count: usize,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct CleanupAudit {
    pub schema_version: u32,
    pub repository: String,
    pub target: AuditTarget,
    pub summary: AuditSummary,
    /// The cleanup plan digest this audit was assembled with. It covers the
    /// target snapshot, so it stops matching once any target ref moves.
    pub cleanup_plan_digest: String,
    /// The one command that removes the removable items, after revalidating
    /// the reviewed snapshot. Absent when nothing is removable, or when the
    /// plan would remove something this audit retains.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub apply_command: Option<String>,
    pub warnings: Vec<String>,
    pub items: Vec<AuditItem>,
}
