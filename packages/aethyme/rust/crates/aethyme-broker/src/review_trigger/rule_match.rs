//! Whether a rule matches when some facts about the change were not read.

use super::*;

/// One rule's answer for one change.
///
/// Ordered so that AND-ing conditions is taking the least: a condition that
/// certainly fails settles the rule whatever was not read, and an unread one
/// leaves it open only when every other condition holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum RuleMatch {
    No,
    /// The facts that were read allow it, and one that was not read decides.
    /// Requires a review; never waives, labels or comments.
    Unknown,
    Yes,
}

impl RuleMatch {
    /// A condition whose fact was read.
    pub(super) fn known(holds: bool) -> Self {
        if holds { Self::Yes } else { Self::No }
    }

    /// `from_fork = ...` or `first_time_contributor = ...` against a status
    /// that may not have been read.
    pub(super) fn status(required: Option<bool>, read: Option<bool>) -> Self {
        match (required, read) {
            (None, _) => Self::Yes,
            (Some(_), None) => Self::Unknown,
            (Some(required), Some(read)) => Self::known(required == read),
        }
    }
}

impl ChangeFacts {
    /// What was not read about the change, for an operator.
    pub(crate) fn unread(&self) -> String {
        let mut unread = Vec::new();
        if self.from_fork.is_none() {
            unread.push("whether it comes from a fork");
        }
        if self.first_time_contributor.is_none() {
            unread.push("the author's history here");
        }
        if !self.paths_complete {
            unread.push("its complete file list");
        }
        let signals = self.change.as_ref().map(|change| &change.signals.unknown);
        match signals {
            Some(signals) if unread.is_empty() => signals.join(", "),
            _ => unread.join(", "),
        }
    }
}
