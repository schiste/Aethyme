//! The lanes that try to close a session automatically.

use super::*;

impl Broker {
    pub(crate) fn try_close_abandoned_session(
        &mut self,
        session_id: i64,
        decision_now_ms: i64,
        abandon_after_ms: i64,
        process_table: &mut crate::session_holder::RecordedHolderProcessTable,
        allow_process_snapshot: bool,
        deadline: Option<std::time::Instant>,
    ) -> Result<AbandonedSessionCloseOutcome, BrokerOpError> {
        process_table.clear_keep_reason();
        let outcome = self.try_close_session_inner(
            session_id,
            decision_now_ms,
            abandon_after_ms,
            process_table,
            allow_process_snapshot,
            deadline,
            SessionCloseLane::Abandonment,
        )?;
        if outcome == AbandonedSessionCloseOutcome::Closed {
            if process_table.rescued_close() {
                crate::phase_telemetry::add(
                    "session_closed_after_rescue",
                    std::time::Duration::ZERO,
                );
            }
            if process_table.early_safe_close() {
                crate::phase_telemetry::add(
                    "session_abandonment_safe_closed",
                    std::time::Duration::ZERO,
                );
                if let Ok(closed) = self.store_ref().session(session_id) {
                    crate::stale_session_policy::record_early_close(
                        self.store(),
                        &closed.worktree_path,
                        crate::clock::epoch_ms(),
                    );
                }
            }
            process_table.clear_keep_reason();
            self.retire_inline_after_close(session_id, deadline);
        } else {
            // Every keep is counted per reason, so the metrics log says why
            // sessions far past the window stay open.
            let reason = process_table
                .keep_reason()
                .unwrap_or(AbandonmentKeepReason::Unrecorded);
            process_table.note_keep_reason(reason);
            crate::phase_telemetry::add(reason.telemetry_name(), std::time::Duration::ZERO);
        }
        Ok(outcome)
    }

    pub(crate) fn try_close_landed_session(
        &mut self,
        session_id: i64,
        decision_now_ms: i64,
        landed_after_ms: i64,
        process_table: &mut crate::session_holder::RecordedHolderProcessTable,
        allow_process_snapshot: bool,
        deadline: Option<std::time::Instant>,
    ) -> Result<AbandonedSessionCloseOutcome, BrokerOpError> {
        let outcome = self.try_close_session_inner(
            session_id,
            decision_now_ms,
            landed_after_ms,
            process_table,
            allow_process_snapshot,
            deadline,
            SessionCloseLane::Landed,
        )?;
        self.record_landed_proof_outcome(session_id, LandedSessionDecline::from_outcome(outcome));
        if outcome == AbandonedSessionCloseOutcome::Closed {
            self.retire_inline_after_close(session_id, deadline);
        }
        Ok(outcome)
    }

    /// The landed close for a spawned session whose every recorded pull
    /// request merged, after `merged_after_ms` of inactivity counted from the
    /// later of its last activity and its last merge. Every proof of
    /// [`Self::try_close_landed_session`] applies, plus the running-work
    /// checks listed on `SessionCloseLane::MergedPullRequest`.
    pub(crate) fn try_close_merged_pull_request_session(
        &mut self,
        session_id: i64,
        decision_now_ms: i64,
        merged_after_ms: i64,
        process_table: &mut crate::session_holder::RecordedHolderProcessTable,
        allow_process_snapshot: bool,
        deadline: Option<std::time::Instant>,
    ) -> Result<AbandonedSessionCloseOutcome, BrokerOpError> {
        let outcome = self.try_close_session_inner(
            session_id,
            decision_now_ms,
            merged_after_ms,
            process_table,
            allow_process_snapshot,
            deadline,
            SessionCloseLane::MergedPullRequest,
        )?;
        self.record_landed_proof_outcome(session_id, LandedSessionDecline::from_outcome(outcome));
        if outcome == AbandonedSessionCloseOutcome::Closed {
            self.retire_inline_after_close(session_id, deadline);
        }
        Ok(outcome)
    }

    /// The early close for a session that never did any work, after
    /// `no_work_after_ms` of inactivity (`session_no_work_abandoned_after_hours`,
    /// never longer than the abandonment window). Every check of the
    /// abandonment window applies; the lane's own conditions are listed on
    /// `SessionCloseLane::NoWork`. Each keep is counted under
    /// `session_no_work_kept_*`, each close as `session_closed_no_work`.
    pub(crate) fn try_close_no_work_session(
        &mut self,
        session_id: i64,
        decision_now_ms: i64,
        no_work_after_ms: i64,
        process_table: &mut crate::session_holder::RecordedHolderProcessTable,
        allow_process_snapshot: bool,
        deadline: Option<std::time::Instant>,
    ) -> Result<AbandonedSessionCloseOutcome, BrokerOpError> {
        process_table.clear_keep_reason();
        let outcome = self.try_close_session_inner(
            session_id,
            decision_now_ms,
            no_work_after_ms,
            process_table,
            allow_process_snapshot,
            deadline,
            SessionCloseLane::NoWork,
        )?;
        if outcome == AbandonedSessionCloseOutcome::Closed {
            process_table.clear_keep_reason();
            crate::phase_telemetry::add("session_closed_no_work", std::time::Duration::ZERO);
            // The checkout of a session that did nothing holds nothing: it
            // goes now, not at the next lane pass.
            self.retire_no_work_inline_after_close(session_id, deadline);
        } else {
            let reason = process_table
                .keep_reason()
                .unwrap_or(AbandonmentKeepReason::Unrecorded);
            let name = reason.no_work_telemetry_name();
            crate::phase_telemetry::add(name, std::time::Duration::ZERO);
            if name == "session_no_work_kept_other" {
                crate::phase_telemetry::add_keyed(
                    "session_no_work_kept_other_by_reason",
                    reason.code(),
                    std::time::Duration::ZERO,
                );
            }
        }
        Ok(outcome)
    }
}
