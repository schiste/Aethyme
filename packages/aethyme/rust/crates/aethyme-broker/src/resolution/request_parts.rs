//! What a resolution request is made of.

use super::*;

/// A contribution, exactly as the archive retains it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GroupMember {
    pub id: String,
    pub lineage: RecordId,
    pub base: SourceSnapshotId,
    pub result: SourceSnapshotId,
    pub base_commit: CommitOid,
    pub result_commit: CommitOid,
}

impl GroupMember {
    pub(super) fn pair(&self) -> String {
        format!("{}>{}", self.base.as_str(), self.result.as_str())
    }
}

/// A check that failed on a complete candidate, by an opaque identifier.
/// Deliberately nothing else: a check's own messages can carry its
/// expectations, and a resolver must not be handed the answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FailedCheck {
    pub check: String,
}

/// One conflicting path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConflictPath {
    pub path: String,
    /// The result commit whose application conflicted.
    pub input: CommitOid,
    pub reason: String,
}

/// What raised the request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Trigger {
    Conflict(Vec<ConflictPath>),
    /// The candidate composed, but these independent checks failed on it.
    FailedChecks {
        candidate: SourceSnapshotId,
        checks: Vec<FailedCheck>,
    },
}

impl Trigger {
    pub(super) fn kind(&self) -> &'static str {
        match self {
            Self::Conflict(_) => "conflict",
            Self::FailedChecks { .. } => "failed_checks",
        }
    }
}

/// An independent requirement the result must meet. A requirement with a
/// `path` is harness: no resolver may write it or anything under it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RequirementRef {
    pub id: String,
    pub path: Option<String>,
}

/// An authorized choice between conflicting contributions: who decided,
/// and which contribution's version wins.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Preference {
    pub authorized_by: String,
    pub prefer: String,
}

/// Synthesis attempts charged to a decision, of [`MAX_SYNTHESIS_ATTEMPTS`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Allowance {
    pub limit: u32,
    pub used: u32,
}

impl Allowance {
    pub fn remaining(&self) -> u32 {
        self.limit.saturating_sub(self.used)
    }
}
