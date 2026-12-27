//! Names of stages and outcomes.

use super::*;

impl Stage {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Registered => "registered",
            Self::Submitted => "submitted",
            Self::Verified => "verified",
            Self::Landed => "landed",
            Self::PullRequestOpened => "pr_opened",
            Self::PullRequestMerged => "pr_merged",
        }
    }
}

impl Outcome {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Landed => "landed",
            Self::Rejected => "rejected",
            Self::Superseded => "superseded",
            Self::Conflicted => "conflicted",
            Self::Unsubmitted => "unsubmitted",
            Self::InFlight => "in_flight",
        }
    }
}
