//! Options, outcomes and reports of `adopt`.

use super::*;

/// Policy for `adopt` when the worktree already has a live session.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AdoptMode {
    /// Fail with guidance (default).
    New,
    /// Return the existing session, pointed at a follow-up task.
    Reuse,
    /// Close the existing session and register fresh; policy may reclaim ignored build artifacts.
    ReplaceStale,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AdoptOptions {
    pub mode: AdoptMode,
    pub sync_integration: bool,
    pub planned_paths: Vec<String>,
}

impl AdoptOptions {
    pub fn new(mode: AdoptMode) -> Self {
        Self {
            mode,
            sync_integration: false,
            planned_paths: Vec::new(),
        }
    }
}

/// The lifecycle transition actually performed by `adopt_with`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum AdoptOutcome {
    Created,
    Reused,
    Replaced,
}

impl AdoptOutcome {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Created => "created",
            Self::Reused => "reused",
            Self::Replaced => "replaced",
        }
    }
}

/// Relationship between the adopted checkout and the integration tip.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum AdoptIntegrationRelation {
    Current,
    Behind,
    Ahead,
    Diverged,
}

impl AdoptIntegrationRelation {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Current => "current",
            Self::Behind => "behind",
            Self::Ahead => "ahead",
            Self::Diverged => "diverged",
        }
    }
}

/// Structured integration drift observed while adopting with `--reuse`.
#[derive(Debug, serde::Serialize)]
pub struct AdoptIntegrationDrift {
    pub session_head: String,
    pub integration_branch: String,
    pub integration_head: String,
    pub relation: AdoptIntegrationRelation,
    pub ahead_commits: u64,
    pub behind_commits: u64,
    pub overlapping_changed_paths: Vec<String>,
    pub warning: Option<String>,
    pub safe_next_action: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum AdoptIntegrationSyncOutcome {
    AlreadyCurrent,
    FastForwarded,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct AdoptIntegrationSync {
    pub outcome: AdoptIntegrationSyncOutcome,
    pub integration_branch: String,
    pub integration_head: String,
    pub before_head: String,
    pub after_head: String,
}

/// Ownership a re-adoption inherited from the worktree's previous session
/// (issue #294). Closing a session and adopting its worktree again, or
/// replacing a stale one, used to record the current HEAD as the new baseline,
/// so the previous session's unsubmitted commits silently stopped being
/// replayed. The new session now starts from the previous one's ownership
/// boundary whenever that still leaves session-owned commits pending.
#[derive(Debug, Clone, serde::Serialize)]
pub struct AdoptCarriedOwnership {
    /// The closed or replaced session whose baseline was carried forward.
    pub from_session: i64,
    /// The ownership boundary the new session starts from.
    pub baseline: String,
    /// Commits after `baseline` that stay session-owned: those integration
    /// holds pending, or, when reachability from the default branch took every
    /// one of those out, the ones integration only matches by patch.
    pub pending_owned_commits: usize,
}

/// The relation rechecked at the explicit task handoff boundary.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum AdoptBaseFreshnessRelation {
    /// The selected base commit equals the session HEAD.
    Current,
    /// The selected base commit is already contained in the session HEAD.
    TargetContained,
    /// The broker fast-forwarded a clean session checkout to the selected base.
    FastForwarded,
}

impl AdoptBaseFreshnessRelation {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Current => "current",
            Self::TargetContained => "target_contained",
            Self::FastForwarded => "fast_forwarded",
        }
    }
}

/// Freshness evidence for one explicit session reuse boundary.
#[derive(Debug, Clone, serde::Serialize)]
pub struct AdoptBaseFreshness {
    /// The selected ref, or a descriptive pin when the original source is unknown.
    pub target_ref: String,
    /// The exact commit used in the checked relation.
    pub target_commit: String,
    /// Omitted for legacy or malformed source provenance. A missing source
    /// never authorizes automatic checkout movement.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source: Option<SessionStartBaseEvidence>,
    /// Emitted only for successful reuse. Unknown or unsafe relations return a
    /// refusal error and do not produce this report.
    pub relation: AdoptBaseFreshnessRelation,
    /// Missing when no valid prior observation exists or its timestamp is in
    /// the future according to this process clock.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub previous_observation_age_seconds: Option<u64>,
    /// True when the prior age is unknown or at/above the configured threshold.
    /// Zero marks every prior observation stale. This is informational;
    /// current ref and ancestry checks always run.
    pub previous_observation_stale: bool,
    /// The reporting threshold from `[worktree_freshness]`.
    pub max_age_seconds: u64,
    /// Unix epoch milliseconds when this local base relation was checked.
    /// This does not imply a remote refresh succeeded.
    pub observed_at_ms: i64,
}

/// Adoption result with the session fields kept at the JSON top level.
#[derive(Debug, serde::Serialize)]
pub struct AdoptReport {
    #[serde(flatten)]
    pub session: Session,
    pub outcome: AdoptOutcome,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub integration_drift: Option<AdoptIntegrationDrift>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub integration_sync: Option<AdoptIntegrationSync>,
    /// The selected base checked at this task handoff. Introduced in the
    /// bounded freshness surface; absent for non-reuse adoption.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub base_freshness: Option<AdoptBaseFreshness>,
    pub planned_explicit_leases: Vec<crate::Lease>,
    /// Other sessions' leases on the planned paths. They never refuse them.
    #[serde(skip_serializing_if = "Vec::is_empty", default)]
    pub lease_overlaps: Vec<LeaseBlocker>,
    pub preparation: crate::PreparationStatus,
    /// Paths this session still targets that a later promotion renamed. Empty
    /// for the ordinary case (issue #145).
    #[serde(skip_serializing_if = "Vec::is_empty", default)]
    pub renamed_targets: Vec<crate::RenamedTarget>,
    /// The session's head compared with the freshly fetched default branch:
    /// how far it drifted while the worktree sat unused, and whether catching
    /// up would conflict. Absent when there is no fetched default branch.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub default_branch: Option<crate::DefaultBranchDrift>,
    /// Why `default_branch` is missing or used the last fetched copy.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub default_branch_note: Option<String>,
    /// Present when the session kept its predecessor's ownership boundary.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub carried_ownership: Option<AdoptCarriedOwnership>,
}
