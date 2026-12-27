//! The target of an audit and who owns it.

use super::*;

pub const CLEANUP_AUDIT_SCHEMA_VERSION: u32 = 1;

/// The refs a cleanup plan records in its digest and the subset used to prove
/// whether each spawned worktree is represented. Both are captured together
/// so one plan cannot judge a worktree against refs newer than its digest.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct CleanupTargetSnapshot {
    pub(crate) refs: Vec<String>,
    /// `None` means the primary HEAD could not be resolved. Plan items whose
    /// eligibility depends on delivery targets must then remain uninspected;
    /// they cannot fall back to later targets that are absent from this digest.
    /// Direct cleanup inspections still resolve their own fresh target set.
    pub(crate) delivery_targets: Option<Vec<String>>,
}

/// The refs the audit judged against, resolved once so every item is compared
/// to the same commits.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct AuditTarget {
    /// The authoritative branch name, e.g. `main`.
    pub branch: String,
    /// How the branch was chosen: `origin_head` when `refs/remotes/origin/HEAD`
    /// names it, `primary_checkout` when the primary checkout's branch had to
    /// stand in.
    pub branch_source: &'static str,
    pub local_ref: String,
    pub local_commit: Option<String>,
    pub upstream_ref: Option<String>,
    pub upstream_commit: Option<String>,
    pub integration_ref: String,
    pub integration_commit: Option<String>,
    /// The ref every "in target" verdict was proven against.
    pub proof_ref: String,
    pub proof_commit: String,
    /// Commits the upstream holds that the local branch does not.
    pub local_behind_upstream: u64,
    /// Commits the local branch holds that the upstream does not.
    pub local_ahead_upstream: u64,
    pub warnings: Vec<String>,
}

/// The immutable audit target and command-local landing cache shared while
/// classifying each row in one audit.
pub(super) struct AuditLandingContext<'a> {
    pub(super) target: &'a AuditTarget,
    pub(super) cache: &'a mut LandingVerdictCache,
    /// One `for-each-ref` listing of local branch tips, read once per audit
    /// instead of one `rev-parse` per session ever recorded. `None` when the
    /// listing failed; each session then resolves its own branch.
    pub(super) branch_tips: Option<&'a BTreeMap<String, String>>,
}

/// Who, if anyone, accounts for an item.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum AuditOwner {
    Session {
        session_id: i64,
        status: String,
        origin: SessionOrigin,
    },
    /// No broker session row names this path.
    None,
}

/// What exists on disk and in Git's worktree registry.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CheckoutState {
    /// A directory Git lists as a worktree.
    Present,
    /// A session's directory is gone. The branch may still carry its work.
    MissingDirectory,
    /// A directory on disk that Git no longer lists: its administrative
    /// metadata is gone, typically after an interrupted removal.
    MissingGitMetadata,
    /// Git still lists a worktree whose directory is gone and no session owns
    /// it. Only administrative metadata remains.
    PrunableRegistration,
    /// A directory under a broker worktree root that no session row claims.
    UnownedRoot,
}

impl CheckoutState {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Present => "present",
            Self::MissingDirectory => "missing_directory",
            Self::MissingGitMetadata => "missing_git_metadata",
            Self::PrunableRegistration => "prunable_registration",
            Self::UnownedRoot => "unowned_root",
        }
    }
}
