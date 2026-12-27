//! The advice and context shown for one session.

use super::*;

impl Broker {
    /// Advice derived from this session alone, without constructing global agent views.
    pub(crate) fn session_status_advice(
        &self,
        session_id: i64,
        now_ms: i64,
    ) -> Result<Vec<StatusAdvice>, BrokerOpError> {
        let session = self.store.session(session_id)?;
        let agents = self.agent_views(vec![session], now_ms)?;
        let agent = &agents[0];
        let mut advice = Vec::new();
        if let Some(entry) = self.store.latest_merge_queue_for_session(session_id)? {
            match entry.status {
                MergeStatus::Rejected => advice.push(rejected_submit_advice(agent, &entry)),
                MergeStatus::Submitted if submission_was_deferred(&entry) => {
                    advice.push(deferred_submit_advice(agent, &entry));
                }
                MergeStatus::Conflict => advice.push(conflict_submit_advice(agent, &entry)),
                _ => {}
            }
        }
        if let Ok(Some(graph)) = self.finish_last_graph_integrity(session_id)
            && let Some(row) = graph_integrity_advice(agent, &graph)
        {
            advice.push(row);
        }
        if crate::preparation::stripped_since_prepared(&self.main_root, session_id) {
            crate::phase_telemetry::add(
                "status_idle_strip_prepare_advice",
                std::time::Duration::ZERO,
            );
            advice.push(StatusAdvice {
                id: "idle_strip_prepare",
                severity: StatusAdviceSeverity::Warning,
                reason: "dependencies_stripped_while_idle",
                summary: format!(
                    "session {session_id}'s regenerable dependency directories were removed while \
                     it was idle; its work is untouched; prepare it again before building or testing"
                ),
                session_id: Some(session_id),
                queue_entry_id: None,
                evidence: Vec::new(),
                commands: vec![crate::preparation::prepare_command(session_id)],
            });
        }
        if let Some(parked) = self.parked_checkout(session_id) {
            crate::phase_telemetry::add("status_checkout_parked_advice", std::time::Duration::ZERO);
            advice.push(StatusAdvice {
                id: "checkout_parked",
                severity: StatusAdviceSeverity::Notice,
                reason: "checkout_parked",
                summary: if parked.snapshot.is_some()
                    && self
                        .store_ref()
                        .session(session_id)
                        .is_ok_and(|session| self.parked_holds_unsaved_work(&session))
                {
                    format!(
                        "session {session_id}'s checkout was parked with unsaved work: it is in the \
                         snapshot {}; a command that writes in it recreates the checkout and puts \
                         the work back, and `finish`, `close` and `cleanup` refuse until it is \
                         committed or discarded with --abandon --reason",
                        super::super::snapshot::snapshot_ref(session_id)
                    )
                } else {
                    format!(
                        "session {session_id}'s checkout was parked: its work is on branch {} \
                         at {}; a command that writes in it recreates it, and `finish` closes the \
                         session without it",
                        parked.branch, parked.head
                    )
                },
                session_id: Some(session_id),
                queue_entry_id: None,
                evidence: Vec::new(),
                commands: vec![self.parked_restore_command(session_id)],
            });
        }
        advice.extend(stalled_submit_advice(
            &crate::submit_progress::in_flight_for_sessions(
                &self.main_root,
                now_ms,
                std::iter::once(session_id),
            ),
        ));
        Ok(advice)
    }

    /// Read coordination records for compact presentation without inspecting
    /// retained checkouts, Git history, or submission recovery remedies.
    pub(crate) fn routine_status_context(
        &self,
        now_ms: i64,
    ) -> Result<RoutineStatusContext, BrokerOpError> {
        let session_contexts = self
            .store
            .live_sessions()?
            .into_iter()
            .filter_map(|session| session.context_label().map(|context| (session.id, context)))
            .collect();
        let lease_release_requests = self.pending_lease_release_requests()?;
        let pending = self.store.pending_coordinated_operations()?;
        Ok(RoutineStatusContext {
            session_contexts,
            collaboration_fence: self.collaboration_fence_state(FenceTrigger::Open),
            lease_release_requests,
            coordinated_operations: pending_operation_views(&pending, now_ms),
        })
    }
}
