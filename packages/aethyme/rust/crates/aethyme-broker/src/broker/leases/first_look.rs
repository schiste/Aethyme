//! The first look at a session and the work still running in it.

use super::*;

impl Broker {
    /// The first look with its probe: the checkout's newest activity and the
    /// newest of all evidence, or the keep when that is recent or the
    /// checkout cannot be read. Everything but the session row and the merge
    /// time is read here, the hook again after the probe (`hook_activity` is
    /// its earlier time).
    #[allow(clippy::too_many_arguments)]
    pub(super) fn judge_first_look(
        &self,
        candidate: &crate::Session,
        merged_at: i64,
        hook_activity: i64,
        decision_now_ms: i64,
        abandon_after_ms: i64,
        process_table: &crate::session_holder::RecordedHolderProcessTable,
        lane: SessionCloseLane,
    ) -> Result<(i64, i64), AbandonedSessionCloseOutcome> {
        #[cfg(test)]
        BEFORE_ACTIVITY_PROBE.with(|hook| {
            if let Some(hook) = hook.borrow_mut().as_mut() {
                hook();
            }
        });
        process_table.note_probe_put_off(false);
        let look = format!("{}_first", lane.look_name());
        let Ok(activity) = self.look_at_activity(candidate, &look) else {
            return Err(keep_with(
                process_table,
                AbandonmentKeepReason::WorktreeActivityUnavailable,
                AbandonedSessionCloseOutcome::WorktreeActivityUnavailable,
            ));
        };
        let activity = activity.unwrap_or_default();
        process_table.note_first_look_timed_out(activity.status.timed_out);
        // An agent that only reads (tool calls, no writes, no broker
        // command) still signals through its PreToolUse hook.
        let hook_activity = hook_activity.max(crate::agent_hook::hook_activity_ms(
            self.main_root(),
            candidate.id,
        ));
        let recent = |last_activity_at: i64| {
            !crate::decide_abandonment(
                &SessionActivity {
                    session_id: candidate.id,
                    last_activity_at,
                    created_at: candidate.created_at,
                    agent_alive: None,
                    closed: false,
                },
                decision_now_ms,
                abandon_after_ms,
            )
            .is_abandoned()
        };
        let other_activity = candidate.last_activity_at.max(merged_at).max(hook_activity);
        crate::worktree_status_activity::note_recent_verdict(
            &look,
            &activity,
            candidate.last_activity_at,
            other_activity,
            recent,
        );
        let newest = activity.newest_ms().max(other_activity);
        if recent(newest) {
            process_table.note_not_due_before(
                newest
                    .max(candidate.created_at)
                    .saturating_add(abandon_after_ms),
            );
            return Err(keep_with(
                process_table,
                AbandonmentKeepReason::RecentActivity,
                AbandonedSessionCloseOutcome::NotDue,
            ));
        }
        Ok((activity.newest_ms(), newest))
    }

    /// The running-gate check of every lane: a gate still running for the
    /// session keeps it, and so does evidence that cannot be read. A recorded
    /// gate whose process group and leader are proved gone does not.
    pub(super) fn running_gate_keep(
        &self,
        session_id: i64,
        deadline: Option<std::time::Instant>,
    ) -> Option<(AbandonmentKeepReason, AbandonedSessionCloseOutcome)> {
        let _span = crate::phase_telemetry::span("session_close_gates");
        match crate::gates::checked_running_session_gates_until(
            self.main_root(),
            session_id,
            || deadline.is_some_and(|deadline| std::time::Instant::now() >= deadline),
            256,
        ) {
            None => Some((
                AbandonmentKeepReason::GatesUnknown,
                AbandonedSessionCloseOutcome::OperationEvidenceUnavailable,
            )),
            Some(gates) if !gates.is_empty() => Some((
                AbandonmentKeepReason::GateRunning,
                AbandonedSessionCloseOutcome::OperationActive,
            )),
            Some(_) => None,
        }
    }

    /// The running-work checks every lane asks first once it looks at
    /// operations: a running gate, an unresolved operation and, when
    /// `check_merge_queue`, a submission still in flight. Database and run
    /// directory reads only, no Git but for the branch of a parked session
    /// held by a lost outcome ([`Self::only_lost_outcomes_hold`], asked with
    /// `landing_proved_later`: by the landed lanes, whose close still needs
    /// the landing proof). `None` when none keeps the session.
    /// One definition for the judgement under the claims and for the
    /// landed pre-check, so the two cannot disagree.
    pub(super) fn running_work_keep(
        &self,
        session_id: i64,
        deadline: Option<std::time::Instant>,
        check_merge_queue: bool,
        landing_proved_later: bool,
    ) -> Option<(AbandonmentKeepReason, AbandonedSessionCloseOutcome)> {
        if let Some(kept) = self.running_gate_keep(session_id, deadline) {
            return Some(kept);
        }
        let unresolved_operations = {
            let _span = crate::phase_telemetry::span("session_close_operations");
            match self.session_operations_unresolved_ignoring_dead_receipts(session_id) {
                Ok(true) if landing_proved_later => self
                    .store_ref()
                    .session(session_id)
                    .and_then(|session| self.only_lost_outcomes_hold(&session))
                    .map(|lost| {
                        if lost {
                            crate::phase_telemetry::add(
                                "operation_lost_outcome_keep_skipped",
                                std::time::Duration::ZERO,
                            );
                        }
                        !lost
                    }),
                other => other,
            }
        };
        match unresolved_operations {
            Ok(true) => {
                return Some((
                    AbandonmentKeepReason::OperationUnresolved,
                    AbandonedSessionCloseOutcome::OperationActive,
                ));
            }
            Ok(false) => {}
            Err(_) => {
                return Some((
                    AbandonmentKeepReason::OperationsUnknown,
                    AbandonedSessionCloseOutcome::OperationEvidenceUnavailable,
                ));
            }
        }
        // A submission still being simulated, gated or awaiting promotion
        // is work in flight for this session.
        if check_merge_queue {
            let queue_entry = {
                let _span = crate::phase_telemetry::span("session_close_merge_queue");
                self.store_ref().latest_merge_queue_for_session(session_id)
            };
            match queue_entry {
                Ok(Some(entry))
                    if matches!(
                        entry.status,
                        crate::MergeStatus::Submitted
                            | crate::MergeStatus::Simulating
                            | crate::MergeStatus::Verified
                    ) =>
                {
                    return Some((
                        AbandonmentKeepReason::MergeQueueActive,
                        AbandonedSessionCloseOutcome::OperationActive,
                    ));
                }
                Ok(_) => {}
                Err(_) => {
                    return Some((
                        AbandonmentKeepReason::MergeQueueUnknown,
                        AbandonedSessionCloseOutcome::OperationEvidenceUnavailable,
                    ));
                }
            }
        }
        None
    }
}
