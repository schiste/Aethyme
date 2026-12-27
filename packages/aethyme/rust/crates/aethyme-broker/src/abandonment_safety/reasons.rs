//! Why abandonment is unsafe, and what was found.

use super::*;

/// Why a session may not close before its class window.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum UnsafeReason {
    /// A merge, rebase, cherry-pick, revert or bisect is in progress.
    InProgress,
    /// A stash was made on the session branch.
    Stash,
    /// HEAD holds a commit the default branch, the remote session branch
    /// and every merged pull request lack.
    HeadNotContained,
    /// The session branch holds such a commit.
    BranchNotContained,
    /// The index differs from HEAD.
    Staged,
    /// The working tree differs from the index.
    Unstaged,
    /// An untracked file Git does not ignore.
    Untracked,
    /// HEAD of an existing checkout could not be read.
    Unreadable,
    /// A check could not be completed (Git failed, the remote could not be
    /// asked).
    NotExamined,
}

impl UnsafeReason {
    #[cfg(test)]
    pub(crate) const fn code(self) -> &'static str {
        match self {
            Self::InProgress => "in_progress",
            Self::Stash => "stash",
            Self::HeadNotContained => "head_not_contained",
            Self::BranchNotContained => "branch_not_contained",
            Self::Staged => "staged",
            Self::Unstaged => "unstaged",
            Self::Untracked => "untracked",
            Self::Unreadable => "unreadable",
            Self::NotExamined => "not_examined",
        }
    }

    /// The counter one keep for this reason adds.
    pub(crate) const fn telemetry_name(self) -> &'static str {
        match self {
            Self::InProgress => "session_abandonment_kept_unsafe_in_progress",
            Self::Stash => "session_abandonment_kept_unsafe_stash",
            Self::HeadNotContained => "session_abandonment_kept_unsafe_head_not_contained",
            Self::BranchNotContained => "session_abandonment_kept_unsafe_branch_not_contained",
            Self::Staged => "session_abandonment_kept_unsafe_staged",
            Self::Unstaged => "session_abandonment_kept_unsafe_unstaged",
            Self::Untracked => "session_abandonment_kept_unsafe_untracked",
            Self::Unreadable => "session_abandonment_kept_unsafe_unreadable",
            Self::NotExamined => "session_abandonment_kept_unsafe_not_examined",
        }
    }
}

/// The tips of a session no safe place holds (see
/// [`crate::Broker::rescue_assessment`]).
#[derive(Debug, Default)]
pub(super) struct TipFindings {
    pub(super) head: Option<String>,
    pub(super) branch: Option<String>,
}

/// What the rescue finds on a session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum RescueAssessment {
    /// Committed work only, held by this one commit.
    Commit(String),
    /// Every tip is contained: there is nothing to rescue.
    NothingToRescue,
    /// A stash, an operation in progress, or a staged, unstaged or untracked
    /// change: never committed on the agent's behalf.
    Uncommitted,
    /// HEAD and the branch each hold a commit the other does not.
    MultipleTips,
    /// A check could not be completed.
    NotExamined,
}

/// Count why a check could not be completed, then report it as not examined.
/// The reason counter alone (`session_abandonment_kept_unsafe_not_examined`)
/// cannot tell a failed remote ask from a failed `git status`.
pub(super) fn not_examined(cause: &'static str) -> UnsafeReason {
    let counter = match cause {
        "git_dir" => "abandonment_safety_not_examined_git_dir",
        "in_progress_marker" => "abandonment_safety_not_examined_in_progress_marker",
        "stash_listing" => "abandonment_safety_not_examined_stash_listing",
        "remote_ask" => "abandonment_safety_not_examined_remote_ask",
        "tracked_changes" => "abandonment_safety_not_examined_tracked_changes",
        "index_flags_read" => "abandonment_safety_not_examined_index_flags_read",
        "index_flags_hidden" => "abandonment_safety_not_examined_index_flags_hidden",
        "untracked_scan" => "abandonment_safety_not_examined_untracked_scan",
        _ => "abandonment_safety_not_examined_other",
    };
    crate::phase_telemetry::add(counter, Duration::ZERO);
    UnsafeReason::NotExamined
}
