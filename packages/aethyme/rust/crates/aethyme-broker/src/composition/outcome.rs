//! Reading a composition outcome.

use super::*;

impl Unsupported {
    pub fn code(self) -> &'static str {
        match self {
            Self::MergeCommit => "merge_commit",
            Self::SnapshotEntry => "snapshot_entry",
            Self::CommitShape => "commit_shape",
            Self::TransformingAttribute => "transforming_attribute",
            Self::PartialClone => "partial_clone",
        }
    }
}

impl CompositionOutcome {
    /// `candidate`, `no_change`, `conflict`, or the unsupported or refusal
    /// reason's own code.
    pub fn code(&self) -> &'static str {
        match self {
            Self::Candidate(_) => "candidate",
            Self::NoChange { .. } => "no_change",
            Self::Conflict { .. } => "conflict",
            Self::Unsupported { reason, .. } => reason.code(),
            Self::Refused { reason, .. } => reason.code(),
        }
    }

    pub fn candidate(&self) -> Option<&Candidate> {
        match self {
            Self::Candidate(candidate) => Some(candidate),
            _ => None,
        }
    }
}
