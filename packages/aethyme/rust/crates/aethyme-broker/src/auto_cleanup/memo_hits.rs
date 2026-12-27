//! Counts of verdicts answered from a memo.

use super::*;

/// Kept checkouts the keep memo decided without judging them again, per
/// keep code.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct AutoCleanupMemoHits {
    #[serde(default, skip_serializing_if = "is_zero_count")]
    pub ignored_content: usize,
    #[serde(default, skip_serializing_if = "is_zero_count")]
    pub uncommitted_changes: usize,
    #[serde(default, skip_serializing_if = "is_zero_count")]
    pub unmarked_tracked_deletions: usize,
    #[serde(default, skip_serializing_if = "is_zero_count")]
    pub not_contained: usize,
}

impl AutoCleanupMemoHits {
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }

    pub(super) fn count(&mut self, code: &str) {
        let (field, phase) = match code {
            fast_judging::MEMO_UNCOMMITTED => (
                &mut self.uncommitted_changes,
                "auto_cleanup_memo_hit_uncommitted_changes",
            ),
            fast_judging::MEMO_UNMARKED_DELETIONS => (
                &mut self.unmarked_tracked_deletions,
                "auto_cleanup_memo_hit_unmarked_tracked_deletions",
            ),
            fast_judging::MEMO_NOT_CONTAINED => (
                &mut self.not_contained,
                "auto_cleanup_memo_hit_not_contained",
            ),
            _ => (
                &mut self.ignored_content,
                "auto_cleanup_memo_hit_ignored_content",
            ),
        };
        *field = field.saturating_add(1);
        crate::phase_telemetry::add(phase, Duration::ZERO);
    }

    pub(crate) fn absorb(&mut self, other: &Self) {
        self.ignored_content = self.ignored_content.saturating_add(other.ignored_content);
        self.uncommitted_changes = self
            .uncommitted_changes
            .saturating_add(other.uncommitted_changes);
        self.unmarked_tracked_deletions = self
            .unmarked_tracked_deletions
            .saturating_add(other.unmarked_tracked_deletions);
        self.not_contained = self.not_contained.saturating_add(other.not_contained);
    }
}
