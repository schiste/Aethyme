//! First-look and probe marks of a pass.

use super::*;

impl RecordedHolderProcessTable {
    /// Whether the session being judged passed the early-close safety rule.
    pub(crate) fn early_safe_close(&self) -> bool {
        self.early_safe_close.get()
    }

    /// Record whether the first activity look of the session being judged
    /// timed out (telemetry only).
    pub(crate) fn note_first_look_timed_out(&self, timed_out: bool) {
        self.first_look_timed_out.set(timed_out);
    }

    /// Whether that look timed out.
    pub(crate) fn first_look_timed_out(&self) -> bool {
        self.first_look_timed_out.get()
    }

    /// Record whether the first probe of the session being judged is put off
    /// and has not run (telemetry only).
    pub(crate) fn note_probe_put_off(&self, put_off: bool) {
        self.probe_put_off.set(put_off);
    }
}
