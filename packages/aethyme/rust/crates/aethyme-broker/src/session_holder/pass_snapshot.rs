//! The one process snapshot of a pass.

use super::*;

impl RecordedHolderProcessTable {
    /// Prime the bounded session IDs before the single process-table
    /// snapshot. A fresh holder event discovered later is checked with a new
    /// snapshot, never borrowed from a different binding.
    pub(crate) fn prime(
        &mut self,
        store: &crate::BrokerStore,
        session_ids: &[i64],
        deadline: Option<Instant>,
    ) {
        for session_id in session_ids {
            if deadline.is_some_and(|deadline| Instant::now() >= deadline) {
                break;
            }
            if let Ok(Some(event)) = store.latest_session_holder_event(*session_id) {
                self.prefetched_event_ids.insert(*session_id, event.id);
            }
        }
    }

    pub(super) fn get_or_snapshot(
        &mut self,
        session_id: i64,
        event_id: i64,
        allow_snapshot: bool,
    ) -> Option<&ProcessTable> {
        if matches!(self.snapshot, Some(None)) && allow_snapshot && self.process_table_retry_due() {
            crate::phase_telemetry::add("holder_process_table_retried", Duration::ZERO);
            self.snapshot_retries += 1;
            self.snapshot = None;
        }
        if self.snapshot.is_none() {
            if !allow_snapshot {
                return None;
            }
            self.snapshot = Some(self.take_process_table());
            #[cfg(test)]
            {
                self.snapshots_taken += 1;
            }
            self.observed_event_ids.extend(
                self.prefetched_event_ids
                    .iter()
                    .map(|(id, event)| (*id, *event)),
            );
            // The requested binding was read before this first snapshot. Use
            // the snapshot just taken for it instead of immediately taking a
            // second one when `prime` saw an older binding.
            self.observed_event_ids.insert(session_id, event_id);
        } else if self.observed_event_ids.get(&session_id) != Some(&event_id) {
            if !allow_snapshot {
                return None;
            }
            self.snapshot = Some(self.take_process_table());
            #[cfg(test)]
            {
                self.snapshots_taken += 1;
            }
            self.observed_event_ids.insert(session_id, event_id);
        }
        self.snapshot.as_ref().and_then(Option::as_ref)
    }

    /// Take one process-table snapshot, remembering when one fails.
    pub(super) fn take_process_table(&mut self) -> Option<ProcessTable> {
        #[cfg(test)]
        if DENY_PROCESS_TABLES_FOR_TEST.with(std::cell::Cell::get) {
            return self.record_observation(ProcessTableObservation::Denied);
        }
        #[cfg(test)]
        if std::mem::take(&mut self.next_process_table_denied_for_test) {
            return self.record_observation(ProcessTableObservation::Denied);
        }
        #[cfg(test)]
        if let Some(snapshot) = self.next_process_table_for_test.take() {
            if snapshot.is_none() {
                self.snapshot_failed_at = Some(Instant::now());
            }
            return snapshot;
        }
        self.record_observation(ProcessTable::observe())
    }

    /// Keep a complete observation; remember a failure for the retry
    /// schedule, and a refusal for the rest of the pass.
    pub(super) fn record_observation(
        &mut self,
        observation: ProcessTableObservation,
    ) -> Option<ProcessTable> {
        match observation {
            ProcessTableObservation::Complete(table) => {
                note_process_table_observation(true);
                Some(table)
            }
            ProcessTableObservation::Denied => {
                note_process_table_observation(false);
                // A refusal is a property of this command, not of the host's
                // load: retrying cannot help, and the holders it hides are
                // not judged "unknown" one by one.
                crate::phase_telemetry::add("holder_process_table_denied", Duration::ZERO);
                self.process_listing_denied = true;
                self.snapshot_retries = PROCESS_TABLE_MAX_RETRIES_PER_PASS;
                self.snapshot_failed_at = Some(Instant::now());
                None
            }
            ProcessTableObservation::Failed => {
                crate::phase_telemetry::add("holder_process_table_failed", Duration::ZERO);
                self.snapshot_failed_at = Some(Instant::now());
                None
            }
        }
    }
}
