//! The cheap look that refuses a close before probing processes.

use super::*;

impl Broker {
    /// One look at the activity of `session`'s checkout, timed as `look`.
    pub(super) fn look_at_activity(
        &self,
        session: &crate::Session,
        look: &str,
    ) -> std::io::Result<Option<crate::worktree_status_activity::WorktreeActivity>> {
        let started = std::time::Instant::now();
        let activity = checked_worktree_activity(self.main_root(), session);
        let timed_out = matches!(&activity, Ok(Some(read)) if read.status.timed_out);
        crate::worktree_status_activity::note_look(look, started.elapsed(), timed_out);
        activity
    }

    /// Why `lane` keeps `candidate` whatever the changed-file probe would
    /// show, from checks that only read the database, the process table this
    /// pass already holds, small configuration and ref files, and no Git
    /// call; `None` when none of them decides, or one cannot be read. Each
    /// is still asked later, where it was before, and each keeps a session
    /// the later checks would keep as well. `metadata_ms` is the
    /// index and `HEAD` time: it can only understate the activity, so a
    /// holder that has not moved on by it has not by the probe either.
    pub(super) fn refusal_before_probe(
        &self,
        candidate: &crate::Session,
        metadata_ms: i64,
        decision_now_ms: i64,
        process_table: &mut crate::session_holder::RecordedHolderProcessTable,
        lane: SessionCloseLane,
        deadline: Option<std::time::Instant>,
    ) -> Option<(AbandonmentKeepReason, AbandonedSessionCloseOutcome)> {
        use crate::session_holder::RecordedHolderLiveness as Liveness;
        match lane {
            // Only running work that keeps the session past every later
            // check; otherwise the work class, which runs Git, comes next.
            SessionCloseLane::Abandonment => {
                return self.abandonment_keep_before_probe(
                    candidate,
                    metadata_ms,
                    decision_now_ms,
                    process_table,
                    deadline,
                );
            }
            // Its probe is put off until after the holder and the proof.
            SessionCloseLane::MergedPullRequest => return None,
            // Only declines that, like recent activity, still let the
            // abandonment and no-work windows judge the session.
            SessionCloseLane::Landed => {
                let declined = match self.landed_session_preconditions(candidate) {
                    Err(reason) => reason,
                    Ok(()) if self.has_no_session_commits_by_files(candidate) => {
                        LandedSessionDecline::NoSessionCommits
                    }
                    Ok(()) => return None,
                };
                return Some((
                    AbandonmentKeepReason::LandedDeclined,
                    AbandonedSessionCloseOutcome::LandedDeclined(declined),
                ));
            }
            SessionCloseLane::NoWork => {}
        }
        // No process listing is taken here: only one this pass already took
        // for this binding answers. Nothing later in this lane depends on
        // which of these kept the session, and all of them come before the
        // holder's gone event is recorded.
        let event = self
            .store_ref()
            .latest_session_holder_event(candidate.id)
            .ok()?;
        let holder = crate::session_holder::recorded_holder_liveness(
            self.store_ref(),
            candidate.id,
            process_table,
            false,
        );
        if event.as_ref().map(|event| event.id) != holder.binding_event_id {
            return None;
        }
        match holder.liveness {
            Liveness::Unbound => {
                return Some((
                    AbandonmentKeepReason::NoWorkHolderUnbound,
                    AbandonedSessionCloseOutcome::NotDue,
                ));
            }
            Liveness::Alive
                if event.as_ref().is_some_and(|event| {
                    let activity_at = metadata_ms.max(candidate.last_activity_at);
                    matches!(
                        self.holder_moved_on(candidate.id, event, activity_at),
                        Ok(None)
                    )
                }) =>
            {
                return Some((
                    AbandonmentKeepReason::NoWorkHolderAlive,
                    AbandonedSessionCloseOutcome::ActiveProcess,
                ));
            }
            _ => {}
        }
        if matches!(
            self.session_operations_unresolved_ignoring_dead_receipts(candidate.id),
            Ok(true)
        ) {
            return Some((
                AbandonmentKeepReason::OperationUnresolved,
                AbandonedSessionCloseOutcome::OperationActive,
            ));
        }
        self.store_ref()
            .unreleased_unexpired_leases_for_sessions_at(&[candidate.id], decision_now_ms)
            .is_ok_and(|leases| leases.iter().any(|lease| lease.kind == LeaseKind::Explicit))
            .then_some((
                AbandonmentKeepReason::NoWorkExplicitClaim,
                AbandonedSessionCloseOutcome::LeaseHeld,
            ))
    }

    /// The abandonment window's early look (span `session_close_early_look`):
    /// running work that keeps the session whatever the changed-file probe,
    /// the work class, the early-close safety rule and the open-file
    /// observation would show. It reads only the database, the lease policy
    /// (`[leases]` in `broker.toml`), the gate run directory (probing each recorded gate's
    /// process group with signal 0, within the pass deadline) and a process
    /// table this pass already took for this binding (none is taken here).
    /// It only keeps: every check is asked again where
    /// it was, under the operation claim, before any close, and anything
    /// unreadable here falls through to that path. Each check is asked only
    /// for a holder whose state lets the later path reach it, and each keep
    /// is one the landed lane would make on the same evidence, so a session
    /// kept here and not offered to that lane loses no close. A session kept
    /// here is not classified in this pass: its remembered work class and
    /// due time stay as last recorded. An early keep (a held claim or running
    /// work) counts as deferred in the retirement summary, as the same keep
    /// did later, also where the full judgement could have ended not due
    /// first (recent activity, work class not due), which was not deferred.
    /// Artifact producers are not asked: the only check takes their reclaim
    /// lock.
    fn abandonment_keep_before_probe(
        &self,
        candidate: &crate::Session,
        metadata_ms: i64,
        decision_now_ms: i64,
        process_table: &mut crate::session_holder::RecordedHolderProcessTable,
        deadline: Option<std::time::Instant>,
    ) -> Option<(AbandonmentKeepReason, AbandonedSessionCloseOutcome)> {
        let _span = crate::phase_telemetry::span("session_close_early_look");
        let mut unreadable = false;
        let kept = self.abandonment_keep_before_probe_checks(
            candidate,
            metadata_ms,
            decision_now_ms,
            process_table,
            deadline,
            &mut unreadable,
        );
        if unreadable {
            crate::phase_telemetry::add(
                "session_close_early_look_unreadable",
                std::time::Duration::ZERO,
            );
        }
        if let Some((reason, _)) = kept {
            crate::phase_telemetry::add("session_close_early_kept", std::time::Duration::ZERO);
            crate::phase_telemetry::add_keyed(
                "session_close_early_kept_by_reason",
                reason.code(),
                std::time::Duration::ZERO,
            );
        }
        kept
    }

    fn abandonment_keep_before_probe_checks(
        &self,
        candidate: &crate::Session,
        metadata_ms: i64,
        decision_now_ms: i64,
        process_table: &mut crate::session_holder::RecordedHolderProcessTable,
        deadline: Option<std::time::Instant>,
        unreadable: &mut bool,
    ) -> Option<(AbandonmentKeepReason, AbandonedSessionCloseOutcome)> {
        use crate::session_holder::RecordedHolderLiveness as Liveness;
        #[cfg(test)]
        if EARLY_LOOK_UNREADABLE.with(std::cell::Cell::get) {
            *unreadable = true;
            return None;
        }
        let session_id = candidate.id;
        let Ok(event) = self.store_ref().latest_session_holder_event(session_id) else {
            *unreadable = true;
            return None;
        };
        let holder = crate::session_holder::recorded_holder_liveness(
            self.store_ref(),
            session_id,
            process_table,
            false,
        );
        if event.as_ref().map(|event| event.id) != holder.binding_event_id {
            return None;
        }
        // A live holder whose task lease is current and that was bound
        // elsewhere after the index and `HEAD` times: the probe's time can
        // only be later, so a holder not moved on by these has not moved on
        // at all and is kept by the holder check, never reaching the checks
        // below. An expired task lease can excuse the holder (the opt-in, or
        // the landed lane), so it is not judged here.
        let moved_on_alive = holder.liveness == Liveness::Alive
            && event.as_ref().is_some_and(|event| {
                crate::session_holder::task_lease_expired(
                    event,
                    candidate.last_activity_at,
                    decision_now_ms,
                ) != Some(true)
                    && match self.holder_moved_on(
                        session_id,
                        event,
                        metadata_ms.max(candidate.last_activity_at),
                    ) {
                        Ok(moved_on) => moved_on.is_some(),
                        Err(_) => {
                            *unreadable = true;
                            false
                        }
                    }
            });
        let settled = holder.liveness == Liveness::Gone || moved_on_alive;
        // Gates and operations are asked for a holder in the task-lease
        // protocol, merge-queue entries for a moved-on holder only, as below.
        let task_lease_binding = event
            .as_ref()
            .is_some_and(crate::session_holder::task_lease_binding_present);
        if settled && task_lease_binding {
            match crate::gates::checked_running_session_gates_until(
                self.main_root(),
                session_id,
                || deadline.is_some_and(|deadline| std::time::Instant::now() >= deadline),
                256,
            ) {
                Some(gates) if !gates.is_empty() => {
                    return Some((
                        AbandonmentKeepReason::GateRunning,
                        AbandonedSessionCloseOutcome::OperationActive,
                    ));
                }
                Some(_) => {}
                None => *unreadable = true,
            }
            match self.session_operations_unresolved_ignoring_dead_receipts(session_id) {
                Ok(true) => {
                    return Some((
                        AbandonmentKeepReason::OperationUnresolved,
                        AbandonedSessionCloseOutcome::OperationActive,
                    ));
                }
                Ok(false) => {}
                Err(_) => *unreadable = true,
            }
        }
        if moved_on_alive {
            match self.store_ref().latest_merge_queue_for_session(session_id) {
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
                Err(_) => *unreadable = true,
            }
        }
        // No holder recorded, on a session created since holders are recorded
        // (a legacy session's claims can stop holding by age). A shared agent
        // service reads as unbound with a binding, and is left to the path
        // that refreshes its process table.
        let unbound = holder.liveness == Liveness::Unbound
            && event.is_none()
            && candidate.created_at >= HOLDER_RECORDING_SHIPPED_MS;
        if !(settled || unbound) {
            return None;
        }
        let leases = match self
            .store_ref()
            .unreleased_unexpired_leases_for_sessions_at(&[session_id], decision_now_ms)
        {
            Ok(leases) => leases,
            Err(_) => {
                *unreadable = true;
                return None;
            }
        };
        let explicit_leases = leases
            .into_iter()
            .filter(|lease| lease.kind == LeaseKind::Explicit)
            .collect::<Vec<_>>();
        if explicit_leases.is_empty() {
            return None;
        }
        let table = holder
            .binding_event_id
            .and_then(|event_id| process_table.table_for(session_id, event_id));
        let lease_policy = crate::lease_liveness::LeaseLivenessPolicy::load(self.main_root());
        // A live holder that moved on holds the claims only until the stale
        // grace has run from the binding elsewhere (the same rule as the
        // pre-check and the abandonment judgement).
        let moved_on_since = if moved_on_alive {
            event.as_ref().and_then(|event| {
                self.holder_moved_on_since(
                    session_id,
                    event,
                    metadata_ms.max(candidate.last_activity_at),
                )
                .ok()
                .flatten()
            })
        } else {
            None
        };
        let views = match match moved_on_since {
            Some(since) => crate::lease_liveness::assess_for_abandonment_moved_on(
                self.store_ref(),
                &explicit_leases,
                table,
                decision_now_ms,
                lease_policy,
                session_id,
                since,
            ),
            None => crate::lease_liveness::assess_for_abandonment(
                self.store_ref(),
                &explicit_leases,
                table,
                decision_now_ms,
                lease_policy,
            ),
        } {
            Ok(views) => views,
            Err(_) => {
                *unreadable = true;
                return None;
            }
        };
        // A gone holder never recorded gone reads as gone since now: the
        // later check records that first sighting, which starts its grace, so
        // only a grace already running (or anchored to the boot) keeps here.
        let holds = views.iter().any(|view| {
            let evidence = &view.liveness_evidence;
            evidence.holds
                && match evidence.basis {
                    "holder_running" | "holder_moved_on" => moved_on_alive,
                    "holder_gone" => {
                        holder.liveness == Liveness::Gone
                            && evidence
                                .stale_since
                                .is_some_and(|since| since < decision_now_ms)
                    }
                    "no_recorded_holder" => unbound,
                    _ => false,
                }
        });
        holds.then_some((
            AbandonmentKeepReason::LeaseHeld,
            AbandonedSessionCloseOutcome::LeaseHeld,
        ))
    }
}
