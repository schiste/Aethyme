//! Why work looks duplicated.

use super::*;

impl DuplicateWorkReason {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::SameBranch => "same_branch",
            Self::SamePr => "same_pr",
            Self::TaskMentionsPr => "task_mentions_pr",
            Self::TaskMentionsPath => "task_mentions_path",
            Self::SameTask => "same_task",
        }
    }

    pub(super) fn describe(self, pull_request: Option<i64>) -> String {
        match (self, pull_request) {
            (Self::SameBranch, _) => "works on the same branch".into(),
            (Self::SamePr, Some(pr)) => format!("works on the same pull request #{pr}"),
            (Self::SamePr, None) => "works on the same pull request".into(),
            (Self::TaskMentionsPr, Some(pr)) => format!("has a task that also names PR #{pr}"),
            (Self::TaskMentionsPr, None) => "has a task that names the same PR".into(),
            (Self::TaskMentionsPath, _) => "has a task naming a common file path".into(),
            (Self::SameTask, _) => "has the same normalized task description".into(),
        }
    }
}

/// Whether a derived status means an agent is still working.
pub(super) fn is_live(status: SessionStatus) -> bool {
    matches!(status, SessionStatus::Active | SessionStatus::Idle)
}
