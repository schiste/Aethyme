//! Reason names and the retry delay.

use super::*;

impl KeepReason {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::NotASessionBranch => "not_a_session_branch",
            Self::SessionNotCleaned => "session_not_cleaned",
            Self::StackedSessionOpen => "stacked_session_open",
            Self::OpenPullRequestUsesBranchAsHead => "open_pull_request_uses_branch_as_head",
            Self::OpenPullRequestUsesBranchAsBase => "open_pull_request_uses_branch_as_base",
            Self::ForkPullRequestUsesBranchAsBase => "fork_pull_request_uses_branch_as_base",
            Self::NoMergedPullRequest => "no_merged_pull_request",
            Self::RemoteTipNotMergedHead => "remote_tip_not_merged_head",
            Self::LookupFailed => "lookup_failed",
        }
    }
}

/// How long to wait after `consecutive` failed runs.
pub(crate) fn backoff_ms(consecutive: u32) -> i64 {
    let exponent = consecutive.saturating_sub(1).min(16);
    BACKOFF_BASE_MS
        .saturating_mul(1_i64 << exponent)
        .min(BACKOFF_MAX_MS)
}
