//! Names of request states.

use super::*;

impl ReviewRequestState {
    pub fn label(self) -> &'static str {
        match self {
            Self::Requested => "requested",
            Self::Running => "running",
            Self::Satisfied => "satisfied",
            Self::Failed => "failed",
            Self::Recorded => "recorded",
            Self::Abandoned => "abandoned",
            Self::Waived => "waived",
        }
    }

    pub fn parse(label: &str) -> Option<Self> {
        match label {
            "requested" => Some(Self::Requested),
            "running" => Some(Self::Running),
            "satisfied" => Some(Self::Satisfied),
            "failed" => Some(Self::Failed),
            "recorded" => Some(Self::Recorded),
            "abandoned" => Some(Self::Abandoned),
            "waived" => Some(Self::Waived),
            _ => None,
        }
    }

    /// Whether this state occupies one of the router's concurrency slots.
    ///
    /// Only the states where someone may still be working. A satisfied or
    /// abandoned review holds nothing, and treating it as if it did would
    /// starve a repository one review at a time until nothing dispatched.
    pub fn occupies_a_slot(self) -> bool {
        matches!(self, Self::Requested | Self::Running)
    }

    /// Whether the router may ask for this review again.
    ///
    /// Exactly one state qualifies. The unique index means a row is otherwise
    /// permanent for its head, so this is the only thing standing between a
    /// `gh` call that failed and a dimension that is never reviewed again --
    /// [`crate::spend_by_type`] therefore leaves a revivable row out of the
    /// spend it reports, and [`crate::BrokerStore::record_review_request`]
    /// reuses the row rather than colliding with it.
    pub fn is_revivable(self) -> bool {
        matches!(self, Self::Abandoned)
    }
}
