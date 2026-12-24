//! A settled row against its journal.

use super::*;

impl Broker {
    /// A journal of this exact run whose row already left `running`: the
    /// same outcome is a no-op, a different one a conflict (invariant 4).
    pub(super) fn settled_row_meets_journal(
        &mut self,
        path: &Path,
        journal: &OutcomeJournal,
        observed: OperationStatus,
        row: &CoordinatedOperation,
        source: &'static str,
    ) -> ReplayResult {
        if !outcomes_conflict(observed, row.status) {
            remove_journal(path);
            return ReplayResult::Discarded;
        }
        let reason = "the row was already settled with another outcome";
        set_aside(
            path,
            journal.operation_id,
            "conflict",
            reason,
            Some(observed.as_str()),
            Some(row.status.as_str()),
            None,
        );
        record_conflict_event(
            self,
            row,
            observed.as_str(),
            row.status.as_str(),
            reason,
            source,
        );
        ReplayResult::Conflict
    }
}

/// Best effort: the conflict is already on disk as `*.conflict` and in the
/// command's output; the event makes it visible to event consumers too.
pub(super) fn record_conflict_event(
    broker: &mut Broker,
    operation: &CoordinatedOperation,
    observed: &str,
    recorded: &str,
    reason: &str,
    source: &str,
) {
    let payload = json!({
        "operation_id": operation.id,
        "provider": operation.provider.as_str(),
        "repository": operation.repository,
        "observed_status": observed,
        "recorded_status": recorded,
        "reason": reason,
        "source": source,
    })
    .to_string();
    crate::warn_unrecorded(
        "record a coordinated operation outcome conflict event",
        broker.store().append_event(
            "operation.outcome_conflict",
            Some(operation.session_id),
            Some(&payload),
        ),
    );
}
