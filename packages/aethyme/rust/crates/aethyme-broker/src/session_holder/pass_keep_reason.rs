//! Why the pass kept a session, and its rescues.

use super::*;

impl RecordedHolderProcessTable {
    /// Record why the close path keeps the session it is judging.
    pub(crate) fn note_keep_reason(&self, reason: crate::broker::AbandonmentKeepReason) {
        self.keep_reason.set(Some(reason));
    }

    /// Rescue pushes this pass has started.
    pub(crate) fn rescues_started(&self) -> u32 {
        self.rescues_started.get()
    }

    /// Forget the last keep reason, before judging another session.
    pub(crate) fn clear_keep_reason(&self) {
        self.keep_reason.set(None);
        self.not_due_before_ms.set(None);
        self.early_safe_close.set(false);
        self.rescued_close.set(false);
    }

    /// Why the last session judged with this table was kept, if it was.
    pub(crate) fn keep_reason(&self) -> Option<crate::broker::AbandonmentKeepReason> {
        self.keep_reason.get()
    }
}
