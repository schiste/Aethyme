//! The unattended removal of disposable checkouts.

use super::*;

impl Broker {
    /// Run one auto-cleanup pass within `deadline`: select, then revalidate
    /// and remove. The caller holds the GC lock for the whole pass.
    pub(crate) fn auto_remove_disposable_checkouts(
        &mut self,
        deadline: Option<Instant>,
    ) -> Result<AutoCleanupReport, BrokerOpError> {
        self.auto_remove_checkouts(deadline, false)
    }

    /// [`Self::auto_remove_disposable_checkouts`] for the worker's loop,
    /// which runs it again every few seconds while a removal is pending. The
    /// session lane rests for [`SESSION_LANE_REST_MS`] once it has gone over
    /// every open session: on the busiest repository it asked the same
    /// sessions up to 25 times in one five-minute run, and its moving cursor
    /// counted as progress, so the loop never stopped for want of any.
    pub(crate) fn auto_remove_disposable_checkouts_in_worker(
        &mut self,
        deadline: Option<Instant>,
    ) -> Result<AutoCleanupReport, BrokerOpError> {
        self.auto_remove_checkouts(deadline, true)
    }

    fn auto_remove_checkouts(
        &mut self,
        deadline: Option<Instant>,
        rest_sessions: bool,
    ) -> Result<AutoCleanupReport, BrokerOpError> {
        let pass_started = Instant::now();
        let capacity_pressure = self.checkout_capacity_pressure(deadline);
        // Retirement only prepares capacity (a closed checkout still waits
        // out its grace); removal frees it. Retirement gets a bounded share
        // and removal the rest of the pass, including whatever retirement
        // leaves unused, so a heavy retirement lap can no longer starve the
        // removal lane of every pass.
        let retirement_deadline =
            lane_deadline(pass_started, deadline, retirement_share(capacity_pressure));
        let mut lanes = AutoCleanupLanes {
            capacity_pressure,
            retirement_budget_ms: duration_ms(
                retirement_deadline.map(|end| end.saturating_duration_since(pass_started)),
            ),
            ..AutoCleanupLanes::default()
        };
        let rest = if rest_sessions {
            self.session_lane_rest(now_ms())
        } else {
            None
        };
        let retirement = if let Some(rest) = rest {
            crate::phase_telemetry::add("auto_cleanup_session_lane_resting", Duration::ZERO);
            SessionRetirementSummary {
                deferred: rest.deferred,
                reasons: rest.reasons,
                ..SessionRetirementSummary::default()
            }
        } else {
            let _span = crate::phase_telemetry::span("auto_cleanup_retirement_lane");
            let summary = self.retire_abandoned_sessions(retirement_deadline)?;
            if rest_sessions && summary.ended_whole_round() {
                let rest = SessionLaneRest {
                    until_ms: now_ms().saturating_add(SESSION_LANE_REST_MS),
                    deferred: summary.deferred,
                    reasons: summary.reasons.clone(),
                };
                crate::warn_unrecorded(
                    "rest the worker's session lane",
                    self.store_ref().meta_set(
                        SESSION_LANE_REST_KEY,
                        &serde_json::to_string(&rest).unwrap_or_default(),
                    ),
                );
            }
            summary
        };
        let removal_started = Instant::now();
        lanes.retirement_elapsed_ms = duration_ms(Some(removal_started - pass_started));
        lanes.removal_budget_ms =
            duration_ms(deadline.map(|end| end.saturating_duration_since(removal_started)));
        if retirement.reasons.iter().any(|reason| {
            matches!(
                reason,
                SessionRetirementDeferredReason::DatabaseBusy { .. }
                    | SessionRetirementDeferredReason::CursorBusy
            )
        }) {
            // Database contention is a reason to defer this pass as a whole.
            // Skip checkout planning and its cursor writes while the other
            // database writer may still be active.
            let (enabled, config_error) = match AutoCleanupPolicy::load(self.main_root()) {
                Ok(policy) => (policy.auto_remove, None),
                Err(error) => (false, Some(error.to_string())),
            };
            let mut report = AutoCleanupReport {
                enabled,
                config_error,
                evaluated_at_ms: now_ms(),
                ..AutoCleanupReport::default()
            };
            report.absorb_landed_retirement(&retirement);
            report.deferred = retirement.deferred;
            report.sessions_retired = retirement.retired;
            report.retirement_deferred_reasons = retirement.reasons;
            report.lanes = Some(lanes);
            return Ok(report);
        }
        let selection_deadline = lane_deadline(removal_started, deadline, REMOVAL_SELECTION_SHARE);
        lanes.removal_apply_reserve_ms = duration_ms(
            deadline
                .zip(selection_deadline)
                .map(|(end, selection_end)| end.saturating_duration_since(selection_end)),
        );
        let mut plan = {
            let _span = crate::phase_telemetry::span("auto_cleanup_removal_lane");
            self.auto_cleanup_plan(selection_deadline)?
        };
        // Revalidation and removal may use the whole lane.
        plan.deadline = deadline;
        lanes.removal_selected = plan.selected.len();
        plan.report.absorb_landed_retirement(&retirement);
        plan.report.sessions_retired = retirement.retired;
        plan.report.deferred += retirement.deferred;
        plan.report.retirement_deferred_reasons = retirement.reasons;
        let planned = plan.report.lanes.unwrap_or_default();
        lanes.removal_examined = planned.removal_examined;
        lanes.removal_memo_skips = planned.removal_memo_skips;
        lanes.removal_priority_examined = planned.removal_priority_examined;
        lanes.removal_priority_selected = planned.removal_priority_selected;
        lanes.removal_scan_ms = planned.removal_scan_ms;
        lanes.removal_inventory_unavailable = planned.removal_inventory_unavailable;
        lanes.removal_probe_ms = planned.removal_probe_ms;
        lanes.removal_inventory_wait = planned.removal_inventory_wait;
        lanes.removal_gate_checks = planned.removal_gate_checks;
        lanes.removal_priority_memo_skips = planned.removal_priority_memo_skips;
        lanes.removal_db_in_grace = planned.removal_db_in_grace;
        lanes.removal_db_session_open = planned.removal_db_session_open;
        lanes.removal_priority_db_skips = planned.removal_priority_db_skips;
        lanes.removal_memo_hits = planned.removal_memo_hits;
        lanes.removal_check_timings = planned.removal_check_timings;
        lanes.removal_elapsed_ms = duration_ms(Some(removal_started.elapsed()));
        plan.report.lanes = Some(lanes);
        let report = self.auto_cleanup_apply(plan)?;
        record_lane_telemetry(&report);
        Ok(report)
    }
}
