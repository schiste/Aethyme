//! Reports of `start` and the base a session starts from.

use super::*;

/// Internal timing transport keeps the public library report structs stable.
pub(crate) struct TimedStartReport<T> {
    pub report: T,
    pub phase_timings_ms: std::collections::BTreeMap<String, u64>,
}

#[derive(Debug, serde::Serialize)]
pub struct StartReport {
    #[serde(flatten)]
    pub session: Session,
    pub start_base: SessionStartBase,
    pub worktree_placement: WorktreePlacement,
    pub planned_explicit_leases: Vec<crate::Lease>,
    /// Other sessions' leases on the planned paths. They never refuse them.
    #[serde(skip_serializing_if = "Vec::is_empty", default)]
    pub lease_overlaps: Vec<LeaseBlocker>,
    pub preparation: crate::PreparationStatus,
}

/// Result of starting a detached agent process, including where its checkout
/// was placed. Kept separate from [`StartReport`] because detached starts do
/// not accept planned path leases.
#[derive(Debug, serde::Serialize)]
pub struct StartAgentReport {
    #[serde(flatten)]
    pub session: Session,
    pub start_base: SessionStartBase,
    pub worktree_placement: WorktreePlacement,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SessionStartBaseEvidence {
    /// The operator named the base with `--base <ref>`, so no inference ran.
    ExplicitBase,
    IntegrationTip,
    /// The fetched upstream default branch (`refs/remotes/<remote>/<branch>`):
    /// used when promotion is off, or when integration has fallen behind it.
    FetchedDefaultBranch,
    RemoteDefaultBranch,
    ConventionalMain,
    ConventionalMaster,
}

impl SessionStartBaseEvidence {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::ExplicitBase => "explicit --base",
            Self::IntegrationTip => "integration tip",
            Self::FetchedDefaultBranch => "fetched default branch, as of the last fetch",
            Self::RemoteDefaultBranch => "remote default branch",
            Self::ConventionalMain => "conventional main branch",
            Self::ConventionalMaster => "conventional master branch",
        }
    }
}

/// The last selected start base, retained per session for safe reuse.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct SessionBaseObservation {
    pub(crate) schema_version: u32,
    pub(crate) target_ref: String,
    pub(crate) target_commit: String,
    pub(crate) evidence: Option<SessionStartBaseEvidence>,
    /// Last time this selected base was confirmed against local repository
    /// state. Any remote refresh result is reported separately.
    pub(crate) observed_at_ms: Option<i64>,
    pub(crate) promote_branch: String,
    pub(crate) default_ref: Option<String>,
}

impl SessionBaseObservation {
    pub(crate) fn meta_key(session_id: i64) -> String {
        format!("session_base_observation.{session_id}")
    }

    pub(crate) fn from_start_base(base: &SessionStartBase, promote_branch: String) -> Self {
        Self {
            schema_version: 1,
            target_ref: base.ref_name.clone(),
            target_commit: base.commit.clone(),
            evidence: Some(base.evidence),
            observed_at_ms: Some(crate::clock::epoch_ms()),
            promote_branch,
            default_ref: base.default_ref.clone(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct SessionStartBase {
    pub ref_name: String,
    pub commit: String,
    pub evidence: SessionStartBaseEvidence,
    /// Commits the chosen base is behind the fetched default branch.
    ///
    /// Integration is normally *ahead* of the default branch, carrying work not
    /// yet published. Being behind it means the default branch moved and
    /// integration did not follow, so every session started here inherits that
    /// drift — #137 reports a base 160 commits behind, which a branch cut from
    /// it would have carried into its pull request. `None` when there is no
    /// fetched default branch to compare against.
    pub behind_default_commits: Option<u64>,
    /// Commits the chosen base carries that the fetched default branch does
    /// not.
    ///
    /// Unlike `behind_default_commits` this is the *expected* state -- it is
    /// what promoted-but-unpublished work looks like. It still needs naming,
    /// because a branch cut here inherits every one of these commits and a
    /// pull request opened from it presents them as its own. #283 reports a
    /// 2-commit change whose pull request carried 5 commits from four
    /// sessions, and a 4-file change whose pull request carried 29 files.
    /// The `Start base:` line reads identically whether this is 0 or 20.
    pub ahead_default_commits: Option<u64>,
    /// The ref the comparison used, so the number can be checked.
    pub default_ref: Option<String>,
    /// The integration branch this start deliberately did not use, and why.
    /// Absent when integration was used or does not exist.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bypassed_integration: Option<BypassedIntegration>,
    /// Whether `start` refreshed the default branch from its remote before
    /// settling on this base. `None` when no refresh was attempted, e.g. no
    /// fetched default branch is configured.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fetched: Option<bool>,
    /// Why the refresh did not happen, when `fetched` is `false`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fetch_error: Option<String>,
    /// How long ago the default branch's remote-tracking ref last moved,
    /// when the refresh failed and the base came from that cached copy.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cached_ref_age_seconds: Option<u64>,
}

/// Why a start cut from the fetched default branch instead of integration.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum IntegrationBypassReason {
    /// `[promote] mode = "verify-only"`: integration never moves, so it is
    /// never a current base.
    VerifyOnly,
    /// Integration does not contain the fetched default branch's tip. A branch
    /// cut from it would start behind everything merged upstream since
    /// integration last moved.
    BehindUpstream,
}

/// The integration branch a start bypassed. See
/// [`SessionStartBase::bypassed_integration`].
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct BypassedIntegration {
    pub ref_name: String,
    pub commit: String,
    pub reason: IntegrationBypassReason,
    /// Commits the fetched default branch has that integration lacks.
    pub behind_default_commits: Option<u64>,
    /// Commits integration carries that the fetched default branch lacks.
    pub ahead_default_commits: Option<u64>,
    /// How to bring integration back in line, when it has fallen behind.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub recovery_command: Option<String>,
}

/// A session enriched with liveness derived at read time — what
/// `broker agents` renders. Serializes as the session's fields plus the
/// derived ones.
#[derive(Debug, serde::Serialize)]
pub struct AgentView {
    #[serde(flatten)]
    pub session: Session,
    /// Best-known activity timestamp: max of the store's value and
    /// filesystem signals from the worktree's git metadata.
    pub activity_at: i64,
    /// Status after applying activity thresholds and (for spawned
    /// sessions) PID liveness. This is the field to display.
    pub derived_status: SessionStatus,
    /// Only meaningful for spawned sessions with a recorded PID.
    pub pid_alive: Option<bool>,
}
