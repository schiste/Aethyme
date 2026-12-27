//! Names of the stale work classes.

use super::*;

impl StaleWorkClass {
    pub(crate) const fn code(self) -> &'static str {
        match self {
            Self::Landed => "landed",
            Self::PushedUnmerged => "pushed_unmerged",
            Self::Unpushed => "unpushed",
        }
    }

    /// The `phase_counts` name one classification adds.
    pub(crate) const fn telemetry_name(self) -> &'static str {
        match self {
            Self::Landed => "stale_work_class_landed",
            Self::PushedUnmerged => "stale_work_class_pushed_unmerged",
            Self::Unpushed => "stale_work_class_unpushed",
        }
    }

    /// Whether the session holds work nowhere else on the default branch, so
    /// an agent is told before it closes.
    pub(crate) const fn holds_work(self) -> bool {
        !matches!(self, Self::Landed)
    }

    /// In words, for notes and advice.
    pub(crate) const fn describe(self) -> &'static str {
        match self {
            Self::Landed => "its work is on the default branch",
            Self::PushedUnmerged => "its commits are pushed but not merged",
            Self::Unpushed => "it holds unpushed commits or uncommitted work",
        }
    }
}
