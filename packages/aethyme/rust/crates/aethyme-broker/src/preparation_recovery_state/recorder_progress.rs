//! Progress of a recovery record.

use super::*;

impl RecoveryRecorder {
    pub(crate) fn incomplete(
        &mut self,
        entries_unlinked: usize,
        remaining: Option<(u64, bool)>,
        reason: String,
        now_ms: i64,
    ) {
        self.add(entries_unlinked, now_ms);
        self.record.state = RotationRecoveryState::Stalled;
        self.record.remaining_entries = remaining.map(|(entries, _)| entries);
        self.record.remaining_entries_is_lower_bound =
            remaining.is_some_and(|(_, lower_bound)| lower_bound);
        self.record.last_stop_reason = Some(reason);
        self.persist();
    }

    pub(super) fn add(&mut self, entries_unlinked: usize, now_ms: i64) {
        self.record.entries_unlinked_total = self
            .record
            .entries_unlinked_total
            .saturating_add(entries_unlinked as u64);
        if entries_unlinked > 0 {
            self.record.last_progress_at_ms = Some(now_ms);
        }
        self.record.updated_at_ms = now_ms;
    }

    pub(super) fn persist(&mut self) {
        if !self.worth_recording() {
            return;
        }
        let Some(path) = self.path.as_deref() else {
            return;
        };
        // Diagnostics must never fail recovery or prepare.
        crate::warn_unrecorded(
            "record preparation-cache rotation recovery progress",
            write_record(path, &self.record),
        );
        self.had_record = true;
    }
}
