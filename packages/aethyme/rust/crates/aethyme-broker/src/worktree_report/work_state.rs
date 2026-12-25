//! What a work state means and how it is named.

use super::*;

impl WorkState {
    /// Whether removing this worktree would destroy the only copy of work.
    pub fn holds_unique_work(&self) -> bool {
        matches!(
            self,
            Self::Uncommitted { .. } | Self::Unpushed { .. } | Self::NotInspected
        )
    }

    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Uncommitted { .. } => "uncommitted",
            Self::Unpushed { .. } => "unpushed",
            Self::Recoverable => "recoverable",
            Self::NotACheckout => "not_a_checkout",
            Self::PrunableRegistration => "prunable_registration",
            Self::NotInspected => "not_inspected",
        }
    }
}
