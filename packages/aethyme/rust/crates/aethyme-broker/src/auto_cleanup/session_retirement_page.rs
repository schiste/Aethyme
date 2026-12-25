//! Retiring one page of abandoned sessions.

use super::*;

impl Broker {
    pub(super) fn retire_abandoned_session_page(
        &mut self,
        deadline: Option<Instant>,
    ) -> Result<SessionRetirementSummary, BrokerOpError> {
        let mut summary = SessionRetirementSummary::default();
        #[cfg(test)]
        if RETIREMENT_EXHAUSTS_ITS_SHARE.with(std::cell::Cell::get)
            && let Some(deadline) = deadline
        {
            // Stand-in for a landed lap whose proofs use every millisecond
            // the lane is given.
            std::thread::sleep(deadline.saturating_duration_since(Instant::now()));
            summary.deferred = 1;
            summary
                .reasons
                .push(SessionRetirementDeferredReason::DeadlineExceeded {
                    after_session_id: 0,
                });
            return Ok(summary);
        }
        if deadline_expired(deadline) {
            summary.deferred = 1;
            summary
                .reasons
                .push(SessionRetirementDeferredReason::DeadlineExceeded {
                    after_session_id: 0,
                });
            return Ok(summary);
        }

        let policy = match crate::load_retention_policy(self.main_root()) {
            Ok(policy) => policy,
            Err(error) => {
                summary.deferred = 1;
                summary.reasons.push(
                    SessionRetirementDeferredReason::RetentionPolicyUnavailable {
                        message: error.to_string(),
                    },
                );
                return Ok(summary);
            }
        };
        let window_ms = i64::from(policy.session_abandoned_after_hours).saturating_mul(3_600_000);
        if window_ms <= 0 {
            return Ok(summary);
        }
        if deadline_expired(deadline) {
            summary.deferred = 1;
            summary
                .reasons
                .push(SessionRetirementDeferredReason::DeadlineExceeded {
                    after_session_id: 0,
                });
            return Ok(summary);
        }

        let (mut cursor, mut expected_raw) = self.session_retirement_cursor()?;
        summary.cursor_start = Some(SessionRetirementCursorPosition {
            after_session_id: cursor.after_session_id,
            high_water_session_id: cursor.high_water_session_id,
        });
        let current_high_water = self.store().open_session_max_id()?;
        if deadline_expired(deadline) {
            summary.deferred = 1;
            summary
                .reasons
                .push(SessionRetirementDeferredReason::DeadlineExceeded {
                    after_session_id: cursor.after_session_id,
                });
            return Ok(summary);
        }
        if cursor.after_session_id >= cursor.high_water_session_id
            || current_high_water <= cursor.after_session_id
        {
            cursor.after_session_id = 0;
            cursor.high_water_session_id = current_high_water;
            if !self.persist_session_retirement_cursor(&cursor, &mut expected_raw)? {
                summary.deferred = 1;
                summary
                    .reasons
                    .push(SessionRetirementDeferredReason::CursorBusy);
                return Ok(summary);
            }
        }
        summary.record_cursor(&cursor);
        if cursor.high_water_session_id == 0 {
            return Ok(summary);
        }

        let landed_window_ms =
            i64::from(policy.session_landed_after_hours).saturating_mul(3_600_000);
        let Some((mut decline_memo, upstream_tip)) =
            retirement_refs_with_deadline(deadline, || {
                let memo = LandedDeclineMemo::load(self);
                let upstream = self.repo_handle().upstream_default().map(|(_, tip)| tip);
                (memo, upstream)
            })
        else {
            summary.deferred += 1;
            summary
                .reasons
                .push(SessionRetirementDeferredReason::DeadlineExceeded {
                    after_session_id: cursor.after_session_id,
                });
            return Ok(summary);
        };
        // Sessions that already show landing evidence go first, ahead of
        // the oldest-first cursor whose head is full of sessions that will
        // never close. Same proof, same re-checks: only the order changes.
        let merged_window_ms =
            i64::from(policy.session_merged_after_hours).saturating_mul(3_600_000);
        let prioritized = if landed_window_ms > 0 || merged_window_ms > 0 {
            self.retire_likely_landed_sessions(
                landed_window_ms,
                merged_window_ms,
                lane_deadline(Instant::now(), deadline, (1, 2)),
                upstream_tip.as_deref(),
                &mut decline_memo,
                &mut summary,
            )?
        } else {
            std::collections::BTreeSet::new()
        };

        let sessions = self.store().open_session_page(
            cursor.after_session_id,
            cursor.high_water_session_id,
            SESSION_RETIREMENT_PAGE_SIZE,
        )?;
        if deadline_expired(deadline) {
            summary.deferred = 1;
            summary
                .reasons
                .push(SessionRetirementDeferredReason::DeadlineExceeded {
                    after_session_id: cursor.after_session_id,
                });
            return Ok(summary);
        }
        if sessions.is_empty() {
            cursor.after_session_id = cursor.high_water_session_id;
            if !self.persist_session_retirement_cursor(&cursor, &mut expected_raw)? {
                summary.deferred = 1;
                summary
                    .reasons
                    .push(SessionRetirementDeferredReason::CursorBusy);
            }
            return Ok(summary);
        }

        let retirement_now = now_ms();
        let candidate_window_ms = if landed_window_ms > 0 {
            window_ms.min(landed_window_ms)
        } else {
            window_ms
        };
        // The no-work lane judges sessions from its shorter window on.
        let no_work_window_ms = policy.no_work_abandonment_window_ms();
        let candidate_window_ms = if no_work_window_ms > 0 {
            candidate_window_ms.min(no_work_window_ms)
        } else {
            candidate_window_ms
        };
        let retirement_candidates = sessions
            .iter()
            .filter(|session| {
                crate::decide_abandonment(
                    &crate::SessionActivity {
                        session_id: session.id,
                        last_activity_at: session.last_activity_at,
                        created_at: session.created_at,
                        agent_alive: None,
                        closed: false,
                    },
                    retirement_now,
                    candidate_window_ms,
                )
                .is_abandoned()
            })
            .map(|session| session.id)
            .collect::<Vec<_>>();
        let mut holder_process_table = crate::session_holder::RecordedHolderProcessTable::default();
        holder_process_table.prime(self.store_ref(), &retirement_candidates, deadline);
        let mut not_due_memo = NotDueMemo::load(self, window_ms, retirement_now);
        let pass_started = Instant::now();
        let mut landed_judged_in_pass = 0_usize;
        let mut budget_hold = self.retirement_budget_hold();
        let landed_backoff = self.landed_budget_backoff();
        // Set once a landed proof spent the pass's landed budget: no more
        // landed proofs this pass, the cursor stays put, and the cheap
        // abandonment judgements go on.
        let mut cursor_pinned = false;
        // The share of this page's time no landed proof may use: the
        // abandonment judgements of the sessions after it need no Git and
        // run in it. One landed proof took 13 s of a 30 s pass on the busiest
        // repository and left the rest of the page unjudged.
        let mut landed_reserve_reached = false;
        // The lane's "last judged" stamp is written once per pass.
        let mut judged_stamped = false;
        let abandonment_reserve = deadline.map(|deadline| {
            deadline.saturating_duration_since(Instant::now()) / ABANDONMENT_RESERVE_DIVISOR
        });
        for session in sessions {
            if deadline_expired(deadline) {
                summary.deferred += 1;
                summary
                    .reasons
                    .push(SessionRetirementDeferredReason::DeadlineExceeded {
                        after_session_id: cursor.after_session_id,
                    });
                return Ok(summary);
            }

            let allow_snapshot = match deadline {
                Some(deadline) => {
                    deadline.saturating_duration_since(Instant::now())
                        > crate::session_holder::PROCESS_TABLE_TIMEOUT + Duration::from_millis(100)
                }
                None => true,
            };
            let now = now_ms();
            let old_enough_for_abandonment = crate::decide_abandonment(
                &crate::SessionActivity {
                    session_id: session.id,
                    last_activity_at: session.last_activity_at,
                    created_at: session.created_at,
                    agent_alive: None,
                    closed: false,
                },
                now,
                window_ms,
            )
            .is_abandoned();
            let landed_backed_off = landed_backoff
                .get(&session.id)
                .is_some_and(|(_, until)| *until > now);
            // A landed proof starts only while more than the abandonment
            // reserve is left, and must finish before the reserve begins.
            let landed_deadline = match (deadline, abandonment_reserve) {
                (Some(deadline), Some(reserve)) => {
                    Some(deadline.checked_sub(reserve).unwrap_or(deadline))
                }
                (deadline, _) => deadline,
            };
            if !landed_reserve_reached && deadline_expired(landed_deadline) {
                // No more landed proofs this pass. The cursor is not held for
                // them: the sessions after this one are judged for
                // abandonment, and their landed proofs come in a later lap
                // (or the likely-landed queue).
                crate::phase_telemetry::add(
                    "landed_proof_stopped_for_abandonment_reserve",
                    Duration::ZERO,
                );
                landed_reserve_reached = true;
                summary.cut_short = true;
            }
            if landed_backed_off {
                crate::phase_telemetry::add("landed_proof_budget_backed_off", Duration::ZERO);
            }
            let idle_enough_for_landed = landed_window_ms > 0
                && !cursor_pinned
                && !landed_reserve_reached
                && !landed_backed_off
                && !prioritized.contains(&session.id)
                && crate::decide_abandonment(
                    &crate::SessionActivity {
                        session_id: session.id,
                        last_activity_at: session.last_activity_at,
                        created_at: session.created_at,
                        agent_alive: None,
                        closed: false,
                    },
                    now,
                    landed_window_ms,
                )
                .is_abandoned();
            // The landed lane is asked first, whatever the session's age: its
            // proof (work on the default branch, clean worktree, no process)
            // is stronger than idleness, so it may outlive a holder process
            // the abandonment window must wait for. A decline that leaves the
            // question open falls through to the abandonment window.
            let mut landed_decline = None;
            // A session already past the abandonment window is asked that
            // question first: it needs no Git, and closing deletes nothing
            // whichever lane closes it. The landed proof used to run first
            // for every such session and spend the pass on content searches
            // and worktree scans, so sessions days past the window stayed
            // open behind them. The landed lane is still asked when only it
            // could close the session: a live holder whose task lease expired.
            // A session kept for recent activity is not judged again before
            // its activity plus the window: the judgement would keep it.
            let memo_skipped = old_enough_for_abandonment && not_due_memo.not_due(session.id, now);
            if memo_skipped {
                crate::phase_telemetry::add("retirement_not_due_memo_skips", Duration::ZERO);
            }
            let abandonment_tried = old_enough_for_abandonment && !memo_skipped;
            let mut outcome = if abandonment_tried {
                let _span = crate::phase_telemetry::span("retirement_abandonment_first");
                self.try_close_abandoned_session(
                    session.id,
                    now,
                    window_ms,
                    &mut holder_process_table,
                    allow_snapshot,
                    deadline,
                )?
            } else {
                crate::broker::AbandonedSessionCloseOutcome::NotDue
            };
            if abandonment_tried {
                summary.abandonment_examined += 1;
                let closed = matches!(outcome, crate::broker::AbandonedSessionCloseOutcome::Closed);
                crate::phase_telemetry::add(
                    if closed {
                        "retirement_abandonment_first_closed"
                    } else {
                        "retirement_abandonment_first_kept"
                    },
                    Duration::ZERO,
                );
                match holder_process_table.not_due_before() {
                    Some(due_at) if !closed => {
                        not_due_memo.record(self, session.id, due_at, now);
                    }
                    _ => not_due_memo.forget(self, session.id),
                }
                if closed {
                    summary.abandonment_closed += 1;
                    crate::stale_session_policy::remember_keep(self.store(), session.id, None);
                    if !judged_stamped {
                        crate::stale_session_policy::record_abandonment_judged(self.store(), now);
                        judged_stamped = true;
                    }
                } else {
                    // The close path counted `session_abandonment_kept_<reason>`
                    // already; the summary carries the same breakdown to
                    // `broker status`.
                    let reason = holder_process_table
                        .keep_reason()
                        .unwrap_or(crate::broker::AbandonmentKeepReason::Unrecorded);
                    crate::stale_session_policy::remember_keep(
                        self.store(),
                        session.id,
                        Some(crate::stale_session_policy::KeepRecord {
                            reason: reason.code().to_string(),
                            at_ms: now,
                        }),
                    );
                    if reason != crate::broker::AbandonmentKeepReason::HolderProcessTableDenied
                        && !judged_stamped
                    {
                        crate::stale_session_policy::record_abandonment_judged(self.store(), now);
                        judged_stamped = true;
                    }
                    if reason == crate::broker::AbandonmentKeepReason::HolderProcessTableDenied {
                        // A pass refused the process listing (a worker started
                        // from a sandboxed caller) is no evidence about the
                        // holder: the session is deferred, the request stays
                        // pending, and a pass that can list processes decides.
                        crate::phase_telemetry::add(
                            "session_abandonment_deferred_process_table_denied",
                            Duration::ZERO,
                        );
                        summary.cut_short = true;
                    } else {
                        *summary.abandonment_kept.entry(reason.code()).or_default() += 1;
                    }
                }
            }
            let idle_enough_for_landed = idle_enough_for_landed
                && matches!(
                    outcome,
                    crate::broker::AbandonedSessionCloseOutcome::NotDue
                        | crate::broker::AbandonedSessionCloseOutcome::ActiveProcess
                );
            let memo_key = if idle_enough_for_landed {
                decline_memo.key(self, &session, upstream_tip.as_deref())
            } else {
                None
            };
            let remembered = memo_key
                .as_ref()
                .and_then(|key| decline_memo.remembered(session.id, key));
            if let Some(reason) = remembered {
                // Same head, same default-branch tip, same pull-request and
                // representation evidence: the landed lane would decline
                // again for the same reason. The abandonment window below
                // still applies.
                crate::phase_telemetry::add("landed_decline_memo_skips", Duration::ZERO);
                landed_decline = Some(reason);
            } else if idle_enough_for_landed {
                landed_judged_in_pass += 1;
                summary.landed_examined += 1;
                crate::phase_telemetry::add("landed_sessions_examined", Duration::ZERO);
                crate::phase_telemetry::add_distinct("landed_sessions_examined", session.id);
                let started = Instant::now();
                #[cfg(test)]
                let forced_budget_exhausted =
                    LAP_LANDED_PROOF_EXHAUSTS_BUDGET.with(std::cell::Cell::get);
                #[cfg(not(test))]
                let forced_budget_exhausted = false;
                outcome = if forced_budget_exhausted {
                    crate::broker::AbandonedSessionCloseOutcome::LandedDeclined(
                        crate::broker::LandedSessionDecline::BudgetExhausted,
                    )
                } else {
                    self.try_close_landed_session(
                        session.id,
                        now,
                        landed_window_ms,
                        &mut holder_process_table,
                        allow_snapshot,
                        landed_deadline,
                    )?
                };
                let elapsed = started.elapsed();
                crate::phase_telemetry::add("landed_session_retirement", elapsed);
                summary.landed_elapsed_ms = summary
                    .landed_elapsed_ms
                    .saturating_add(u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX));
                landed_decline = crate::broker::LandedSessionDecline::from_outcome(outcome);
                if landed_decline.is_none() {
                    summary.landed_closed += 1;
                    crate::phase_telemetry::add("landed_sessions_closed", elapsed);
                }
                decline_memo.record(self, session.id, memo_key.as_ref(), landed_decline);
                self.record_landed_budget_outcome(
                    session.id,
                    landed_decline == Some(crate::broker::LandedSessionDecline::BudgetExhausted),
                    now,
                );
                // Leave the cursor on this session so the next pass, usually
                // the background worker with its larger budget, resumes here;
                // unless this one session alone used a long pass, which must
                // not hold every later session back.
                let held_alone_too_long = landed_judged_in_pass == 1
                    && pass_started.elapsed() >= LANDED_SEARCH_HOLD_LIMIT;
                // A pass whose landed lap starts with little budget left (the
                // likely-landed queue spent the rest) never holds one session
                // for the hold limit, so that test alone pinned the cursor on
                // it pass after pass. The cursor is left on a session for one
                // pass only: the next pass judges it once more and moves on.
                let budget_exhausted =
                    landed_decline == Some(crate::broker::LandedSessionDecline::BudgetExhausted);
                let held_last_pass = budget_hold == Some(session.id);
                if budget_exhausted && (held_alone_too_long || held_last_pass) {
                    crate::phase_telemetry::add(
                        "retirement_cursor_budget_hold_released",
                        Duration::ZERO,
                    );
                }
                if budget_exhausted && !held_alone_too_long && !held_last_pass {
                    self.set_retirement_budget_hold(Some(session.id));
                    crate::phase_telemetry::add("retirement_cursor_budget_held", Duration::ZERO);
                    let reason = crate::broker::LandedSessionDecline::BudgetExhausted;
                    *summary.landed_declined.entry(reason.code()).or_default() += 1;
                    crate::phase_telemetry::add(reason.telemetry_name(), Duration::ZERO);
                    summary.deferred += 1;
                    summary
                        .reasons
                        .push(SessionRetirementDeferredReason::DeadlineExceeded {
                            after_session_id: cursor.after_session_id,
                        });
                    // The cursor stays on this session for the next pass, as
                    // before; but the pass no longer ends here. It goes on
                    // judging the abandonment window (no Git, no landed
                    // proof) for the sessions after it, which a spent landed
                    // budget used to leave unjudged pass after pass: on the
                    // busiest repository 22 budget-exhausted proofs in an
                    // hour held stale classification to 29 sessions.
                    cursor_pinned = true;
                    continue;
                }
            }
            let fall_through = landed_decline
                .is_none_or(crate::broker::LandedSessionDecline::allows_abandonment_fallback)
                && !matches!(outcome, crate::broker::AbandonedSessionCloseOutcome::Closed);
            if fall_through && old_enough_for_abandonment && !abandonment_tried && !memo_skipped {
                outcome = self.try_close_abandoned_session(
                    session.id,
                    now,
                    window_ms,
                    &mut holder_process_table,
                    allow_snapshot,
                    deadline,
                )?;
            }
            // A session not yet past the full window may still close by the
            // no-work window; the not-due memo never hides it from that lane.
            let mut closed_no_work = false;
            let old_enough_for_no_work = no_work_window_ms > 0
                && crate::decide_abandonment(
                    &crate::SessionActivity {
                        session_id: session.id,
                        last_activity_at: session.last_activity_at,
                        created_at: session.created_at,
                        agent_alive: None,
                        closed: false,
                    },
                    now,
                    no_work_window_ms,
                )
                .is_abandoned();
            if fall_through && !old_enough_for_abandonment && old_enough_for_no_work {
                let no_work = self.try_close_no_work_session(
                    session.id,
                    now,
                    no_work_window_ms,
                    &mut holder_process_table,
                    allow_snapshot,
                    deadline,
                )?;
                // A keep here is counted by the lane itself and leaves the
                // pass's outcome for this session as it was.
                if no_work == crate::broker::AbandonedSessionCloseOutcome::Closed {
                    outcome = no_work;
                    closed_no_work = true;
                }
            }
            if let Some(reason) = landed_decline
                && !matches!(outcome, crate::broker::AbandonedSessionCloseOutcome::Closed)
            {
                *summary.landed_declined.entry(reason.code()).or_default() += 1;
                crate::phase_telemetry::add(reason.telemetry_name(), Duration::ZERO);
            }
            match outcome {
                crate::broker::AbandonedSessionCloseOutcome::Closed => {
                    summary.retired += 1;
                    // The cursor lane closes by the landed window or the
                    // abandonment window; merged-pull-request closes happen
                    // in the likely-landed queue.
                    let reason = if closed_no_work {
                        crate::session_auto_close::CLOSE_REASON_INACTIVE_NO_WORK
                    } else if landed_decline.is_none() && idle_enough_for_landed {
                        crate::session_auto_close::CLOSE_REASON_LANDED
                    } else {
                        "abandoned"
                    };
                    summary.record_close(reason);
                    summary.record_holder_evidence(self.closed_holder_evidence(session.id));
                }
                crate::broker::AbandonedSessionCloseOutcome::HolderUnavailable => {
                    summary.deferred += 1;
                    summary.reasons.push(
                        SessionRetirementDeferredReason::HolderLivenessUnavailable {
                            session_id: session.id,
                        },
                    );
                }
                crate::broker::AbandonedSessionCloseOutcome::LeaseUnavailable
                | crate::broker::AbandonedSessionCloseOutcome::LeaseHeld => {
                    summary.deferred += 1;
                    summary.reasons.push(
                        SessionRetirementDeferredReason::LeaseLivenessUnavailable {
                            session_id: session.id,
                        },
                    );
                }
                crate::broker::AbandonedSessionCloseOutcome::WorktreeActivityUnavailable => {
                    summary.deferred += 1;
                    summary.reasons.push(
                        SessionRetirementDeferredReason::WorktreeActivityUnavailable {
                            session_id: session.id,
                        },
                    );
                }
                crate::broker::AbandonedSessionCloseOutcome::LifecycleBusy => {
                    summary.deferred += 1;
                    summary
                        .reasons
                        .push(SessionRetirementDeferredReason::LifecycleBusy {
                            session_id: session.id,
                        });
                }
                crate::broker::AbandonedSessionCloseOutcome::OperationGuardBusy => {
                    summary.deferred += 1;
                    summary
                        .reasons
                        .push(SessionRetirementDeferredReason::OperationGuardBusy {
                            session_id: session.id,
                        });
                }
                crate::broker::AbandonedSessionCloseOutcome::OperationActive => {
                    summary.deferred += 1;
                    summary
                        .reasons
                        .push(SessionRetirementDeferredReason::OperationActive {
                            session_id: session.id,
                        });
                }
                crate::broker::AbandonedSessionCloseOutcome::OperationEvidenceUnavailable => {
                    summary.deferred += 1;
                    summary.reasons.push(
                        SessionRetirementDeferredReason::OperationEvidenceUnavailable {
                            session_id: session.id,
                        },
                    );
                }
                crate::broker::AbandonedSessionCloseOutcome::LegacyArtifactMarkers(markers) => {
                    summary.deferred += 1;
                    summary
                        .reasons
                        .push(SessionRetirementDeferredReason::LegacyArtifactMarkers {
                            session_id: session.id,
                            markers,
                        });
                }
                crate::broker::AbandonedSessionCloseOutcome::DatabaseBusy => {
                    summary.deferred += 1;
                    summary
                        .reasons
                        .push(SessionRetirementDeferredReason::DatabaseBusy {
                            session_id: session.id,
                        });
                    // Keep the cursor on this row. Do not perform another DB
                    // write while the competing writer still holds the lock.
                    return Ok(summary);
                }
                crate::broker::AbandonedSessionCloseOutcome::NotDue
                | crate::broker::AbandonedSessionCloseOutcome::Changed
                | crate::broker::AbandonedSessionCloseOutcome::ActiveProcess
                | crate::broker::AbandonedSessionCloseOutcome::LandedDeclined(_) => {}
            }
            if cursor_pinned {
                // Judged after a spent landed budget: the cursor stays where
                // it was pinned, so the next pass judges these again too.
                crate::phase_telemetry::add(
                    "retirement_abandonment_judged_past_spent_landed_budget",
                    Duration::ZERO,
                );
                continue;
            }
            cursor.after_session_id = session.id;
            if !self.persist_session_retirement_cursor(&cursor, &mut expected_raw)? {
                summary.deferred += 1;
                summary
                    .reasons
                    .push(SessionRetirementDeferredReason::CursorBusy);
                return Ok(summary);
            }
            summary.record_cursor(&cursor);
            if budget_hold.is_some_and(|held| held <= session.id) {
                self.set_retirement_budget_hold(None);
                budget_hold = None;
            }
        }

        if deadline_expired(deadline) || cursor_pinned {
            if !cursor_pinned {
                summary.deferred += 1;
                summary
                    .reasons
                    .push(SessionRetirementDeferredReason::DeadlineExceeded {
                        after_session_id: cursor.after_session_id,
                    });
            }
            return Ok(summary);
        }
        let more = self.store().open_session_page(
            cursor.after_session_id,
            cursor.high_water_session_id,
            1,
        )?;
        if more.is_empty() {
            cursor.after_session_id = cursor.high_water_session_id;
            if self.persist_session_retirement_cursor(&cursor, &mut expected_raw)? {
                summary.record_cursor(&cursor);
            } else {
                summary.deferred += 1;
                summary
                    .reasons
                    .push(SessionRetirementDeferredReason::CursorBusy);
            }
        } else {
            summary.deferred += 1;
            summary
                .reasons
                .push(SessionRetirementDeferredReason::MoreSessionsRemain {
                    after_session_id: cursor.after_session_id,
                    high_water_session_id: cursor.high_water_session_id,
                });
        }
        Ok(summary)
    }
}
