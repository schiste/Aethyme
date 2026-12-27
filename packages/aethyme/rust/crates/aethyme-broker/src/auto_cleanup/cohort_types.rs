//! A checkout, the closed sessions that name it, and why a cohort is unavailable.

use super::*;

/// A closed checkout and every session that names it.
#[derive(Debug, Clone)]
pub(crate) struct AutoCleanupCandidate {
    pub worktree: PathBuf,
    /// The retained spawned session whose creation record proves this path
    /// belongs to the broker. Adopted sessions can refer to the same checkout
    /// without being ownership evidence.
    pub spawned_owner: Session,
    /// The instance identity captured from the GitRepo returned by spawn and
    /// committed with `spawned_owner`. `None` is diagnostic-only and is
    /// refused before containment or removal.
    pub spawned_instance_witness: Option<crate::events::SpawnedWorktreeInstanceWitness>,
    pub sessions: Vec<Session>,
}

/// A complete canonical checkout cohort, before any deletion proof is made.
/// Grouping all retained rows is required so aliases and colocated sessions
/// cannot be split into independent cleanup candidates.
#[derive(Debug, Clone)]
pub(super) struct AutoCleanupCheckoutGroup {
    pub(super) worktree: PathBuf,
    pub(super) sessions: Vec<Session>,
    pub(super) complete: bool,
    pub(super) cursor_session_id: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub(super) struct ClosedArtifactSessionSnapshot {
    pub(super) id: i64,
    pub(super) worktree_path: String,
    pub(super) branch: String,
    pub(super) origin: SessionOrigin,
    pub(super) spawned_instance_witness: Option<crate::events::SpawnedWorktreeInstanceWitness>,
}

/// Complete retained-session identity for one artifact-reclamation checkout.
/// Equality pins the closed canonical cohort and spawn-time owner across the
/// discovery-to-removal window.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub(crate) struct ClosedArtifactCheckoutCohort {
    pub(super) worktree: PathBuf,
    pub(super) sessions: Vec<ClosedArtifactSessionSnapshot>,
    pub(super) owner_session_id: i64,
    pub(super) alias_refresh_generation: i64,
    /// Cleaned spawns that earlier occupied this path, each proven removed
    /// before the owner's checkout was created. Marker review only; reclaim
    /// leaves this empty.
    pub(super) retired_predecessors: Vec<ClosedArtifactSessionSnapshot>,
    /// Cleaned sessions that `--replace-stale` retired while their successor
    /// kept working in this same checkout, each with a replacement chain that
    /// ends at a cohort member. They never owned a separate checkout, so
    /// their aliases do not block the cohort and their markers name this
    /// live checkout. They grant no cleanup authority of their own.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub(super) handed_over_predecessors: Vec<i64>,
    /// Set when a spawned row's saved witness matched only through
    /// [`OWNERSHIP_REPROOF_DEVICE_RENUMBER`] or
    /// [`OWNERSHIP_REPROOF_VOLUME_UUID`]. Reclaiming purposes only.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) ownership_reproof: Option<&'static str>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ClosedArtifactCheckoutCohortUnavailableReason {
    IndexMissing,
    IndexIncomplete,
    DeadlineExceeded,
    SessionChanged,
    PathResolutionFailed,
    PathNotUtf8,
    CohortTruncated,
    CohortMembershipChanged,
    NonClosedAlias,
    AliasResolutionFailed,
    AliasOverlapOutsideCohort,
    LiveAliasUnknown,
    CheckoutMissing,
    GitCheckoutUnavailable,
    SpawnedWitnessMismatch,
    /// The saved spawn witness names the same objects under other device
    /// numbers, but the Git half of the ownership re-proof refused.
    OwnershipReproofRefused,
    SpawnedOwnerMissing,
    IndexChanged,
    WitnessChanged,
}

impl ClosedArtifactCheckoutCohortUnavailableReason {
    pub(crate) const fn code(self) -> &'static str {
        match self {
            Self::IndexMissing => "index_missing",
            Self::IndexIncomplete => "index_incomplete",
            Self::DeadlineExceeded => "deadline_exceeded",
            Self::SessionChanged => "session_changed",
            Self::PathResolutionFailed => "path_resolution_failed",
            Self::PathNotUtf8 => "path_not_utf8",
            Self::CohortTruncated => "cohort_truncated",
            Self::CohortMembershipChanged => "cohort_membership_changed",
            Self::NonClosedAlias => "non_closed_alias",
            Self::AliasResolutionFailed => "alias_resolution_failed",
            Self::AliasOverlapOutsideCohort => "alias_overlap_outside_cohort",
            Self::LiveAliasUnknown => "live_alias_unknown",
            Self::CheckoutMissing => "checkout_missing",
            Self::GitCheckoutUnavailable => "git_checkout_unavailable",
            Self::SpawnedWitnessMismatch => "spawned_witness_mismatch",
            Self::OwnershipReproofRefused => "ownership_reproof_refused",
            Self::SpawnedOwnerMissing => "spawned_owner_missing",
            Self::IndexChanged => "index_changed",
            Self::WitnessChanged => "witness_changed",
        }
    }
}
