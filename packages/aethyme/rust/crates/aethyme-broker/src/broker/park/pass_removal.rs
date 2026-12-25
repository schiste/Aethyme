//! One park pass over stale checkouts.

use super::*;

impl Broker {
    /// Park the checkouts of stale or idle open sessions, oldest activity
    /// first, at most `cap` parks and [`EXAMINED_PER_PASS`] examinations,
    /// until `deadline`, with the evidence of `run` (one open-file
    /// observation for the whole pass). See the module documentation for the
    /// rules.
    pub(crate) fn park_stale_checkouts(
        &mut self,
        run: &mut super::super::retire::RetireRun,
        deadline: Instant,
        cap: usize,
    ) -> ParkReport {
        let _span = crate::phase_telemetry::span("checkout_park_pass");
        let mut report = ParkReport::default();
        // Parking snapshots and then removes a checkout; a sandboxed process
        // cannot write the snapshot, so it parks nothing.
        if crate::sandbox_context::current_process_sandboxed() {
            self.note_sandboxed_stand_down();
            return report;
        }
        // Per failed step: how many checkouts, and the first bounded cause.
        let mut not_examined_causes: BTreeMap<&'static str, (u64, String)> = BTreeMap::new();
        let deadline = deadline.min(run.deadline());
        let now_ms = crate::clock::epoch_ms();
        let live = match self.store_ref().live_sessions() {
            Ok(sessions) => sessions,
            Err(error) => {
                crate::warn_unrecorded::<(), _>("list sessions to park", Err(error));
                return report;
            }
        };
        // A record of a session that is no longer open is dropped: a parked
        // session judged landed or abandoned closes without a checkout.
        let mut parked = self.parked_checkouts();
        if !parked.is_empty() {
            let open: std::collections::BTreeSet<i64> = live
                .iter()
                .filter(|session| session.cleanup_state == crate::SessionCleanupState::Open)
                .map(|session| session.id)
                .collect();
            let gone: Vec<i64> = parked
                .keys()
                .filter(|id| !open.contains(id))
                .copied()
                .collect();
            if !gone.is_empty() {
                crate::warn_unrecorded(
                    "drop parked records of sessions no longer open",
                    self.update_meta_json(
                        CHECKOUT_PARKED_KEY,
                        |stored: &mut BTreeMap<i64, ParkedCheckout>| {
                            for id in &gone {
                                stored.remove(id);
                            }
                        },
                    ),
                );
                for id in gone {
                    parked.remove(&id);
                    crate::phase_telemetry::add("checkout_park_record_dropped", Duration::ZERO);
                }
            }
        }
        let mut candidates: Vec<Session> = live
            .into_iter()
            .filter(|session| {
                session.cleanup_state == crate::SessionCleanupState::Open
                    && session.origin == crate::SessionOrigin::Spawned
                    && matches!(
                        session.status,
                        crate::SessionStatus::Stale | crate::SessionStatus::Idle
                    )
                    && !parked.contains_key(&session.id)
            })
            .collect();
        if candidates.is_empty() {
            crate::phase_telemetry::add("checkout_park_nothing_to_examine", Duration::ZERO);
            return report;
        }
        candidates.sort_by_key(|session| (session.last_activity_at, session.id));
        let mut refused_before: BTreeMap<i64, (i64, i64)> =
            self.meta_json(CHECKOUT_PARK_REFUSED_KEY);
        self.discard_report_only_refusals(&mut refused_before);
        let mut newly_refused: BTreeMap<i64, (i64, i64)> = BTreeMap::new();
        let mut newly_report_only: Vec<i64> = Vec::new();
        let mut cleared: Vec<i64> = Vec::new();
        let mut table: Option<Option<crate::session_holder::ProcessTable>> = None;
        for session in &candidates {
            if refused_before
                .get(&session.id)
                .is_some_and(|(activity, at)| {
                    *activity == session.last_activity_at
                        && now_ms.saturating_sub(*at) < PARK_REFUSAL_BACKOFF_MS
                })
            {
                report.skipped_backoff += 1;
                crate::phase_telemetry::add("checkout_park_skipped_backoff", Duration::ZERO);
                continue;
            }
            if report.parked >= cap
                || report.examined >= EXAMINED_PER_PASS
                || Instant::now() >= deadline
            {
                report.more_remaining = true;
                break;
            }
            report.examined += 1;
            crate::phase_telemetry::add("checkout_park_examined", Duration::ZERO);
            let checkout_deadline = deadline.min(Instant::now() + PARK_CHECKOUT_BUDGET);
            NOT_EXAMINED_CAUSE.with(|cause| cause.borrow_mut().take());
            let mut overran_share = false;
            let outcome = self.park_checkout(
                session,
                run,
                &mut table,
                checkout_deadline,
                now_ms,
                &mut overran_share,
            );
            // A snapshot that ran out of its whole budget backs the session
            // off; it must not end the pass, or the same slow checkout (first
            // by age, every run) would stall the lane.
            let deadline_failure = outcome == Err(ParkRefusal::SnapshotDeadline);
            if deadline_failure {
                crate::phase_telemetry::add(
                    "checkout_park_snapshot_deadline_backed_off",
                    Duration::ZERO,
                );
            }
            match outcome {
                Ok(dirty) => {
                    report.parked += 1;
                    if dirty {
                        report.parked_dirty += 1;
                        crate::phase_telemetry::add("checkout_park_parked_dirty", Duration::ZERO);
                    }
                    cleared.push(session.id);
                    crate::phase_telemetry::add("checkout_park_parked", Duration::ZERO);
                }
                Err(refusal) => {
                    *report.refused.entry(refusal.code()).or_default() += 1;
                    crate::phase_telemetry::add(refusal.counter(), Duration::ZERO);
                    if let Some(counter) = refusal.hard_stop_counter() {
                        crate::phase_telemetry::add(counter, Duration::ZERO);
                    }
                    if refusal == ParkRefusal::WouldParkDirty {
                        report.would_park_dirty += 1;
                        newly_report_only.push(session.id);
                    }
                    if refusal == ParkRefusal::NotExamined {
                        let (step, detail) = NOT_EXAMINED_CAUSE
                            .with(|cause| cause.borrow_mut().take())
                            .unwrap_or(("unrecorded", String::new()));
                        let entry = not_examined_causes.entry(step).or_default();
                        entry.0 += 1;
                        if entry.1.is_empty() {
                            entry.1 = detail;
                        }
                    }
                    if refusal.lasting() {
                        newly_refused.insert(session.id, (session.last_activity_at, now_ms));
                    } else {
                        cleared.push(session.id);
                    }
                    if refusal == ParkRefusal::ProcessUseUnknown {
                        report.more_remaining = true;
                        break;
                    }
                }
            }
            // At most one snapshot per pass spends the fresh budget; the
            // lane continues with the rest on its next lap.
            if overran_share && !deadline_failure {
                report.more_remaining = true;
                crate::phase_telemetry::add(
                    "checkout_park_pass_stopped_after_snapshot",
                    Duration::ZERO,
                );
                break;
            }
        }
        if !newly_refused.is_empty() || !cleared.is_empty() {
            crate::warn_unrecorded(
                "remember sessions the park pass refused",
                self.update_meta_json(
                    CHECKOUT_PARK_REFUSED_KEY,
                    |stored: &mut BTreeMap<i64, (i64, i64)>| {
                        for id in &cleared {
                            stored.remove(id);
                        }
                        stored.extend(newly_refused.iter().map(|(id, seen)| (*id, *seen)));
                        stored.retain(|_, (_, at)| {
                            now_ms.saturating_sub(*at) < 8 * PARK_REFUSAL_BACKOFF_MS
                        });
                        while stored.len() > PARK_MEMO_MAX {
                            stored.pop_first();
                        }
                    },
                ),
            );
        }
        if !newly_refused.is_empty() || !cleared.is_empty() {
            crate::warn_unrecorded(
                "remember which park refusals are report-only",
                self.update_meta_json(
                    CHECKOUT_PARK_REPORT_ONLY_KEY,
                    |stored: &mut std::collections::BTreeSet<i64>| {
                        for id in cleared.iter().chain(newly_refused.keys()) {
                            stored.remove(id);
                        }
                        stored.extend(newly_report_only.iter().copied());
                        while stored.len() > PARK_MEMO_MAX {
                            stored.pop_first();
                        }
                    },
                ),
            );
        }
        if !not_examined_causes.is_empty() {
            crate::phase_telemetry::attach(
                "checkout_park_not_examined_cause",
                serde_json::json!(
                    not_examined_causes
                        .iter()
                        .map(|(step, (count, sample))| (
                            (*step).to_string(),
                            serde_json::json!({"count": count, "sample": sample}),
                        ))
                        .collect::<serde_json::Map<_, _>>()
                ),
            );
        }
        crate::phase_telemetry::attach(
            "checkout_park",
            serde_json::json!({
                "candidates": candidates.len(),
                "examined": report.examined,
                "parked": report.parked,
                "parked_dirty": report.parked_dirty,
                "would_park_dirty": report.would_park_dirty,
                "skipped_backoff": report.skipped_backoff,
                "refused": report.refused,
                "more_remaining": report.more_remaining,
            }),
        );
        report
    }

    /// Judge, snapshot, then park, one session's checkout; whether it held
    /// unsaved work.
    fn park_checkout(
        &mut self,
        session: &Session,
        run: &mut super::super::retire::RetireRun,
        table: &mut Option<Option<crate::session_holder::ProcessTable>>,
        deadline: Instant,
        now_ms: i64,
        overran_share: &mut bool,
    ) -> Result<bool, ParkRefusal> {
        let _git_deadline = crate::git::limit_git_until(deadline);
        let plan = self.park_verdict(session, run, table, deadline, now_ms)?;
        let plan = self.park_snapshot_plan(session, plan, deadline, overran_share)?;
        let dirty = plan.dirty;
        self.park_move(session, &plan, run, deadline)?;
        Ok(dirty)
    }
}
