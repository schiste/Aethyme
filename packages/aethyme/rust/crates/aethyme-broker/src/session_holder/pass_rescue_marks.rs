//! Rescue and early-close marks of a pass.

use super::*;

impl RecordedHolderProcessTable {
    /// Count one more rescue push started in this pass.
    pub(crate) fn note_rescue_started(&self) {
        self.rescues_started
            .set(self.rescues_started.get().saturating_add(1));
    }

    /// Record that the session being judged was rescued before its close.
    pub(crate) fn note_rescued_close(&self) {
        self.rescued_close.set(true);
    }

    /// Whether the session being judged was rescued before its close.
    pub(crate) fn rescued_close(&self) -> bool {
        self.rescued_close.get()
    }

    /// Record whether the session being judged passed the early-close safety
    /// rule in its latest look.
    pub(crate) fn note_early_safe_close(&self, safe: bool) {
        self.early_safe_close.set(safe);
    }
}
