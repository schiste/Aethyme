//! Refreshing evidence before a binding decision.

use super::*;

impl RecordedHolderProcessTable {
    /// A final abandonment decision must not reuse an earlier pass's process
    /// observation for a legacy shared-service binding.
    pub(crate) fn refresh_for_binding(
        &mut self,
        session_id: i64,
        event_id: i64,
        allow_snapshot: bool,
    ) -> Option<&ProcessTable> {
        if !allow_snapshot || self.process_listing_denied {
            return None;
        }
        let snapshot = self.record_observation(ProcessTable::observe());
        self.install_refreshed_snapshot(session_id, event_id, snapshot)
    }

    pub(super) fn install_refreshed_snapshot(
        &mut self,
        session_id: i64,
        event_id: i64,
        snapshot: Option<ProcessTable>,
    ) -> Option<&ProcessTable> {
        self.snapshot = Some(snapshot);
        // This is a new complete host snapshot, so all previously observed
        // bindings remain covered. Preserve the primed cohort too; later
        // callers still compare their current binding ID before reuse.
        for (&id, &binding) in &self.prefetched_event_ids {
            self.observed_event_ids.entry(id).or_insert(binding);
        }
        self.observed_event_ids.insert(session_id, event_id);
        self.snapshot.as_ref().and_then(Option::as_ref)
    }

    pub(crate) fn table_for(&self, session_id: i64, event_id: i64) -> Option<&ProcessTable> {
        (self.observed_event_ids.get(&session_id) == Some(&event_id))
            .then(|| self.snapshot.as_ref().and_then(Option::as_ref))
            .flatten()
    }
}
