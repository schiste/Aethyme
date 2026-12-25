//! Deciding cheaply whether a landed close would decline.

use super::*;

impl Broker {
    /// The landed lanes' cheap pre-check: a decline the judgement under the
    /// claims would reach anyway, decided from the broker database and the
    /// process table this pass already holds, before the first look, the
    /// landing proof and the cleanliness listings run Git. It only ever keeps
    /// a session: it returns a decline (`lease_held`, `operation_active` or
    /// `operation_unknown`) or `None`, and a session it passes is judged in
    /// full, unchanged. Each answer is the later check's own:
    ///
    /// - Operations: the same [`Self::running_work_keep`] the judgement asks,
    ///   where the judgement asks it (the merged lane, or a holder binding
    ///   that carries a task lease), and for any session with an
    ///   `outcome_unknown` receipt, which the judgement of an older binding
    ///   would not ask about. A holder that moved on adds the
    ///   check there too; it is not known here, so it is left to the full
    ///   judgement.
    /// - Explicit claims: the same unreleased, unexpired explicit leases and
    ///   the same `assess_for_abandonment` liveness. Only the two holder
    ///   states whose answer needs nothing written are decided: a holder gone
    ///   with its absence already recorded (without the record the later
    ///   check writes it, and a pre-check that never wrote it would keep the
    ///   grace from ever starting), and a live holder that moved on whose
    ///   task lease has not expired (an expired one is assessed on a
    ///   different basis); its claim holds only through the stale grace
    ///   counted from the binding elsewhere. No holder, an unreadable table and a shared
    ///   service keep their full path, as does everything else.
    fn landed_precheck_decline(
        &self,
        candidate: &crate::Session,
        lane: SessionCloseLane,
        decision_now_ms: i64,
        process_table: &mut crate::session_holder::RecordedHolderProcessTable,
        allow_process_snapshot: bool,
        deadline: Option<std::time::Instant>,
    ) -> Option<(AbandonmentKeepReason, AbandonedSessionCloseOutcome)> {
        let merged_lane = match lane {
            SessionCloseLane::Landed => false,
            SessionCloseLane::MergedPullRequest => true,
            SessionCloseLane::Abandonment | SessionCloseLane::NoWork => return None,
        };
        if deadline.is_some_and(|deadline| std::time::Instant::now() >= deadline) {
            return None;
        }
        let _span = crate::phase_telemetry::span("landed_precheck");
        let session_id = candidate.id;
        let holder_event = self
            .store_ref()
            .latest_session_holder_event(session_id)
            .ok()?;
        let task_lease_binding_present = holder_event
            .as_ref()
            .is_some_and(crate::session_holder::task_lease_binding_present);
        if (merged_lane
            || task_lease_binding_present
            || self
                .store_ref()
                .open_sessions_with_unknown_command_outcome()
                .map_or(true, |sessions| sessions.contains(&session_id)))
            && let Some(kept) = self.running_work_keep(session_id, deadline, merged_lane, true)
        {
            return Some(kept);
        }
        let explicit_leases = self
            .store_ref()
            .unreleased_unexpired_leases_for_sessions_at(&[session_id], decision_now_ms)
            .ok()?
            .into_iter()
            .filter(|lease| lease.kind == LeaseKind::Explicit)
            .collect::<Vec<_>>();
        if explicit_leases.is_empty() {
            return None;
        }
        let event = holder_event?;
        let holder = crate::session_holder::recorded_holder_liveness(
            self.store_ref(),
            session_id,
            process_table,
            allow_process_snapshot,
        );
        if holder.binding_event_id != Some(event.id) {
            return None;
        }
        let mut moved_on_since = None;
        match holder.liveness {
            crate::session_holder::RecordedHolderLiveness::Gone => {
                if !matches!(
                    crate::lease_liveness::gone_holder_recorded(self.store_ref(), session_id),
                    Ok(true)
                ) {
                    return None;
                }
            }
            crate::session_holder::RecordedHolderLiveness::Alive => {
                // Landed lanes treat an expired task lease as no live holder
                // (assessed on its own basis below the claims).
                if crate::session_holder::task_lease_expired(
                    &event,
                    candidate.last_activity_at,
                    decision_now_ms,
                ) == Some(true)
                {
                    return None;
                }
                if !matches!(
                    self.holder_moved_on(session_id, &event, candidate.last_activity_at),
                    Ok(Some(_))
                ) {
                    return None;
                }
                moved_on_since = self
                    .holder_moved_on_since(session_id, &event, candidate.last_activity_at)
                    .ok()
                    .flatten();
            }
            _ => return None,
        }
        let policy = crate::lease_liveness::LeaseLivenessPolicy::load(self.main_root());
        let table = process_table.table_for(session_id, event.id);
        let liveness = match moved_on_since {
            Some(since) => crate::lease_liveness::assess_for_abandonment_moved_on(
                self.store_ref(),
                &explicit_leases,
                table,
                decision_now_ms,
                policy,
                session_id,
                since,
            ),
            None => crate::lease_liveness::assess_for_abandonment(
                self.store_ref(),
                &explicit_leases,
                table,
                decision_now_ms,
                policy,
            ),
        }
        .ok()?;
        liveness
            .iter()
            .any(|lease| lease.liveness_evidence.holds)
            .then_some((
                AbandonmentKeepReason::LeaseHeld,
                AbandonedSessionCloseOutcome::LeaseHeld,
            ))
    }

    /// [`Self::landed_precheck_decline`] with its telemetry, for the
    /// judgement itself.
    pub(super) fn landed_precheck_keep(
        &self,
        candidate: &crate::Session,
        lane: SessionCloseLane,
        decision_now_ms: i64,
        process_table: &mut crate::session_holder::RecordedHolderProcessTable,
        allow_process_snapshot: bool,
        deadline: Option<std::time::Instant>,
    ) -> Option<AbandonedSessionCloseOutcome> {
        let (reason, outcome) = self.landed_precheck_decline(
            candidate,
            lane,
            decision_now_ms,
            process_table,
            allow_process_snapshot,
            deadline,
        )?;
        let declined = LandedSessionDecline::from_outcome(outcome)?;
        crate::phase_telemetry::add(
            match declined {
                LandedSessionDecline::LeaseHeld => "landed_precheck_declined_lease_held",
                LandedSessionDecline::OperationActive => {
                    "landed_precheck_declined_operation_active"
                }
                _ => "landed_precheck_declined_operation_unknown",
            },
            std::time::Duration::ZERO,
        );
        Some(keep_with(process_table, reason, outcome))
    }

    /// Whether the landed pre-check would decline `session` now, without
    /// counting or noting anything: the likely-landed queue asks it before
    /// computing a decline-memo key it would not use.
    pub(crate) fn landed_precheck_would_decline(
        &self,
        session: &crate::Session,
        merged_lane: bool,
        decision_now_ms: i64,
        process_table: &mut crate::session_holder::RecordedHolderProcessTable,
        allow_process_snapshot: bool,
        deadline: Option<std::time::Instant>,
    ) -> bool {
        self.landed_precheck_decline(
            session,
            if merged_lane {
                SessionCloseLane::MergedPullRequest
            } else {
                SessionCloseLane::Landed
            },
            decision_now_ms,
            process_table,
            allow_process_snapshot,
            deadline,
        )
        .is_some()
    }
}
