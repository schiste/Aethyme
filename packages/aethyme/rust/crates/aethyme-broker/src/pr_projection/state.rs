//! The names and icons of a projected review state.

use super::*;

impl ProjectedReviewState {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Requested => "requested",
            Self::Running => "running",
            Self::Satisfied => "satisfied",
            Self::Deferred => "deferred",
            Self::Skipped => "skipped",
            Self::Failed => "failed",
            Self::Waived => "waived",
        }
    }

    /// Whether this state still owes the pull request an answer.
    pub(super) fn outstanding(self) -> bool {
        matches!(self, Self::Requested | Self::Running | Self::Deferred)
    }

    /// A glyph per state, for the comment's status list.
    ///
    /// None of these may be `\u{2022}`: the list they render into is already a
    /// Markdown bullet list, so a bullet here reads as a doubled bullet.
    pub(super) fn icon(self) -> &'static str {
        match self {
            Self::Requested => "\u{25cb}",
            Self::Running => "…",
            Self::Satisfied => "✓",
            Self::Deferred => "⏸",
            Self::Skipped => "–",
            Self::Failed => "✗",
            Self::Waived => "⊘",
        }
    }
}
