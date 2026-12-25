//! What one check run says.

use super::*;

impl RunState {
    pub(super) fn completed(&self) -> bool {
        self.status == "completed"
    }

    pub(super) fn passed(&self) -> bool {
        matches!(
            self.conclusion.as_deref(),
            Some("success" | "skipped" | "neutral")
        )
    }

    pub(super) fn cancelled(&self) -> bool {
        self.completed() && self.conclusion.as_deref() == Some("cancelled")
    }

    pub(super) fn newer_than(&self, other: &RunState) -> bool {
        (self.started_at.as_str(), self.id) > (other.started_at.as_str(), other.id)
    }
}
