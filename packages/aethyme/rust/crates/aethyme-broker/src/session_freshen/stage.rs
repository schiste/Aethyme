//! The stage of a freshening and its span names.

use super::*;

impl FreshenStage {
    pub(super) fn as_str(self) -> &'static str {
        match self {
            Self::Push => "push",
            Self::Submit => "submit",
        }
    }

    pub(super) fn check_span(self) -> &'static str {
        match self {
            Self::Push => "push_freshen_check",
            Self::Submit => "submit_freshen_check",
        }
    }

    pub(super) fn rebase_span(self) -> &'static str {
        match self {
            Self::Push => "push_freshen_rebase",
            Self::Submit => "submit_freshen_rebase",
        }
    }
}
