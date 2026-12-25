//! When a session can next be due.

use super::*;

impl RecordedHolderProcessTable {
    /// Whether that probe has not run.
    pub(crate) fn probe_put_off(&self) -> bool {
        self.probe_put_off.get()
    }

    /// Record that the session being judged cannot be due before `at_ms`
    /// (kept for recent activity).
    pub(crate) fn note_not_due_before(&self, at_ms: i64) {
        self.not_due_before_ms.set(Some(at_ms));
    }

    /// When the last session kept for recent activity can first be due.
    pub(crate) fn not_due_before(&self) -> Option<i64> {
        self.not_due_before_ms.get()
    }
}
