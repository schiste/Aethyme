//! Names of triggers, and which can be observed.

use super::*;

impl ReviewTrigger {
    /// The configuration spelling, as an `on = [...]` entry writes it.
    pub fn as_str(self) -> &'static str {
        match self {
            ReviewTrigger::PullRequestOpened => "pull_request_opened",
            ReviewTrigger::ReadyForReview => "ready_for_review",
            ReviewTrigger::Reopened => "reopened",
            ReviewTrigger::ReplacementCommit => "replacement_commit",
            ReviewTrigger::AdditionalCommit => "additional_commit",
            ReviewTrigger::BaseRetargeted => "base_retargeted",
            ReviewTrigger::ReviewDismissed => "review_dismissed",
            ReviewTrigger::MergeQueueEntered => "merge_queue_entered",
            ReviewTrigger::Scheduled => "scheduled",
            ReviewTrigger::Manual => "manual",
            ReviewTrigger::Unsolicited => "unsolicited",
        }
    }

    /// Parse the stable database spelling of a trigger.
    pub fn parse(value: &str) -> Option<Self> {
        Some(match value {
            "pull_request_opened" => Self::PullRequestOpened,
            "ready_for_review" => Self::ReadyForReview,
            "reopened" => Self::Reopened,
            "replacement_commit" => Self::ReplacementCommit,
            "additional_commit" => Self::AdditionalCommit,
            "base_retargeted" => Self::BaseRetargeted,
            "review_dismissed" => Self::ReviewDismissed,
            "merge_queue_entered" => Self::MergeQueueEntered,
            "scheduled" => Self::Scheduled,
            "manual" => Self::Manual,
            "unsolicited" => Self::Unsolicited,
            _ => return None,
        })
    }

    /// Whether a tick can ever report this trigger.
    ///
    /// Everything [`derive_trigger`] can conclude from two snapshots, plus
    /// `Manual`, which `review request` supplies directly. `MergeQueueEntered`
    /// is the one transition no `gh pr view` field exposes, and `Unsolicited`
    /// is completion provenance rather than a transition; rules that wait for
    /// either would wait forever, so the policy loader refuses them by name
    /// rather than letting them sit in the file looking configured.
    pub fn is_observable(self) -> bool {
        !matches!(
            self,
            ReviewTrigger::MergeQueueEntered | ReviewTrigger::Unsolicited
        )
    }
}
