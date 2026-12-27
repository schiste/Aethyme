//! Retiring sessions whose work likely landed.

use super::*;

impl Broker {
    /// Offer the landed lane, first, the open sessions idle past the landed
    /// window that already show landing evidence: a merged pull request in
    /// the cached provider data, or a branch tip (with commits of its own)
    /// that is an ancestor of the fetched default branch, read with one
    /// `for-each-ref --merged` listing. Every proof and re-check is
    /// `try_close_landed_session`'s, unchanged; only the order differs from
    /// the oldest-first cursor. Returns the sessions it judged, which the
    /// cursor lane does not judge again in this pass.
    pub(super) fn retire_likely_landed_sessions(
        &mut self,
        landed_window_ms: i64,
        merged_window_ms: i64,
        deadline: Option<Instant>,
        upstream_tip: Option<&str>,
        decline_memo: &mut LandedDeclineMemo,
        summary: &mut SessionRetirementSummary,
    ) -> Result<std::collections::BTreeSet<i64>, BrokerOpError> {
        let _span = crate::phase_telemetry::span("landed_likely_queue");
        let mut judged = std::collections::BTreeSet::new();
        if deadline_expired(deadline) {
            summary.cut_short = true;
            return Ok(judged);
        }
        let now = now_ms();
        let (merged_pull_requests, follow_ups) = {
            let _span = crate::phase_telemetry::span("landed_likely_candidate_reads");
            let merged_pull_requests = self
                .store_ref()
                .open_sessions_with_merged_pull_request()?
                .into_iter()
                .collect::<std::collections::BTreeSet<_>>();
            let follow_ups = self
                .store_ref()
                .open_adopted_sessions_on_spawned_checkouts()
                .unwrap_or_default();
            (merged_pull_requests, follow_ups)
        };
        // One `for-each-ref --merged` walk over every local branch: bounded by
        // the lane deadline and timed, since it runs before any session.
        let (merged_branches, tips) = {
            let _span = crate::phase_telemetry::span("landed_likely_branch_listing");
            let _git_deadline = deadline.map(crate::git::limit_git_until);
            (
                upstream_tip
                    .and_then(|tip| self.repo_handle().local_branches_merged_into(tip))
                    .unwrap_or_default(),
                self.repo_handle().local_branch_tips().unwrap_or_default(),
            )
        };
        let selection_span = crate::phase_telemetry::span("landed_likely_selection");
        let after = self
            .store_ref()
            .meta_get(LIKELY_LANDED_CURSOR_KEY)
            .ok()
            .flatten()
            .and_then(|value| value.parse::<i64>().ok())
            .unwrap_or(0);
        let live = self.store_ref().live_sessions()?;
        // Streaks and unprovable marks of sessions no longer open go once per
        // pass, bounded by the stored entries.
        self.prune_landed_proof_timeouts(
            &live
                .iter()
                .filter(|session| session.cleanup_state == SessionCleanupState::Open)
                .map(|session| session.id)
                .collect(),
        );
        let mut likely = live
            .into_iter()
            .filter(|session| {
                if session.cleanup_state != SessionCleanupState::Open {
                    return false;
                }
                let branch_ref = format!("refs/heads/{}", session.branch);
                let on_default = merged_branches.contains(&branch_ref)
                    && tips
                        .get(&branch_ref)
                        .is_some_and(|tip| session.diff_base.as_deref() != Some(tip.as_str()));
                let idle_past = |window_ms: i64| {
                    window_ms > 0
                        && crate::decide_abandonment(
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
                        .is_abandoned()
                };
                ((merged_pull_requests.contains(&session.id) || on_default)
                    && idle_past(landed_window_ms))
                    || (merged_pull_request_lane(
                        session,
                        &merged_pull_requests,
                        &follow_ups,
                        merged_window_ms,
                    ) && idle_past(merged_window_ms))
            })
            .collect::<Vec<_>>();
        // A command whose outcome was never observed keeps its session open:
        // one read for the whole queue gives the answer each of them otherwise
        // cost a judgement for, in every slice of every pass. Only an outcome
        // lost to a restart, on a cleanly parked checkout, is judged.
        let unknown_outcome = self
            .store_ref()
            .open_sessions_with_unknown_command_outcome()
            .unwrap_or_default();
        let (outcome_lost, boot) = {
            let _span = crate::phase_telemetry::span("landed_likely_lost_outcomes");
            let held = likely
                .iter()
                .filter(|session| unknown_outcome.contains(&session.id));
            (
                self.cleanly_parked_among(held, &tips),
                crate::host_boot::BootEvidence::current(),
            )
        };
        likely.retain(|session| {
            if !unknown_outcome.contains(&session.id)
                || outcome_lost.contains(&session.id)
                    && self
                        .store_ref()
                        .session_has_unresolved_operations_excluding(
                            session.id,
                            &boot,
                            None,
                            &[],
                            true,
                        )
                        .is_ok_and(|unresolved| !unresolved)
            {
                return true;
            }
            let decline = crate::broker::LandedSessionDecline::OperationActive;
            judged.insert(session.id);
            *summary.landed_declined.entry(decline.code()).or_default() += 1;
            crate::phase_telemetry::add(decline.telemetry_name(), Duration::ZERO);
            crate::phase_telemetry::add("landed_likely_skipped_unknown_outcome", Duration::ZERO);
            false
        });
        // Sessions with a merged pull request first: they are the ones that
        // usually close. Branch ancestry alone follows, then the rotation.
        likely.sort_by_key(|session| likely_landed_order(session.id, &merged_pull_requests, after));
        summary.cut_short |= likely.len() > LIKELY_LANDED_PASS_LIMIT;
        likely.truncate(LIKELY_LANDED_PASS_LIMIT);
        drop(selection_span);
        if likely.is_empty() {
            return Ok(judged);
        }
        let ids = likely.iter().map(|session| session.id).collect::<Vec<_>>();
        // The session that has been timing out longest is judged last, with
        // whatever is left of the lane's share: every session is eventually
        // judged conclusively, however slow its checkout.
        // The session that has been timing out longest gets whatever is left
        // of the lane's share: last, after the normal queue, and first every
        // fourth such pass, so it is reached even when the queue alone would
        // spend the share. A session that runs out of time even when it went
        // first, with the whole share, is reported.
        let grant = self.oldest_timed_out_session(&ids);
        let mut grant_first = false;
        if let Some(index) = grant.and_then(|grant| likely.iter().position(|s| s.id == grant)) {
            let granted = likely.remove(index);
            if self.landed_proof_grant_goes_first() {
                crate::phase_telemetry::add("landed_proof_long_budget_first", Duration::ZERO);
                grant_first = true;
                likely.insert(0, granted);
            } else {
                likely.push(granted);
            }
        }
        let mut process_table = crate::session_holder::RecordedHolderProcessTable::default();
        {
            let _span = crate::phase_telemetry::span("landed_likely_process_table_prime");
            process_table.prime(self.store_ref(), &ids, deadline);
        }
        for session in likely {
            if deadline_expired(deadline) {
                summary.cut_short = true;
                break;
            }
            // A session the landed pre-check declines (a held claim, running
            // work) needs no memo key: such a decline is never remembered, so
            // the key would be read for nothing. A session with a remembered
            // decline keeps the key and the memo's own skip.
            let allow_snapshot = match deadline {
                Some(deadline) => {
                    deadline.saturating_duration_since(Instant::now())
                        > crate::session_holder::PROCESS_TABLE_TIMEOUT + Duration::from_millis(100)
                }
                None => true,
            };
            let merged_lane = merged_pull_request_lane(
                &session,
                &merged_pull_requests,
                &follow_ups,
                merged_window_ms,
            );
            let prechecked = !decline_memo.entries.contains_key(&session.id)
                && self.landed_precheck_would_decline(
                    &session,
                    merged_lane,
                    now_ms(),
                    &mut process_table,
                    allow_snapshot,
                    deadline,
                );
            let key = if prechecked {
                None
            } else {
                let _span = crate::phase_telemetry::span("landed_likely_memo_key");
                decline_memo.key(self, &session, upstream_tip)
            };
            if key
                .as_ref()
                .and_then(|key| decline_memo.remembered(session.id, key))
                .is_some()
            {
                continue;
            }
            let _grant =
                (grant == Some(session.id)).then(|| crate::broker::long_proof_grant(session.id));
            judged.insert(session.id);
            summary.landed_examined += 1;
            crate::phase_telemetry::add("landed_sessions_examined", Duration::ZERO);
            crate::phase_telemetry::add_distinct("landed_sessions_examined", session.id);
            crate::phase_telemetry::add("landed_likely_examined", Duration::ZERO);
            let started = Instant::now();
            // A spawned session whose every pull request merged takes the
            // shorter merged window and its stricter running-work checks; any
            // other session keeps the landed window.
            let outcome = if merged_lane {
                summary.merged_examined += 1;
                crate::phase_telemetry::add("landed_merged_pr_examined", Duration::ZERO);
                self.try_close_merged_pull_request_session(
                    session.id,
                    now_ms(),
                    merged_window_ms,
                    &mut process_table,
                    allow_snapshot,
                    deadline,
                )?
            } else {
                self.try_close_landed_session(
                    session.id,
                    now_ms(),
                    landed_window_ms,
                    &mut process_table,
                    allow_snapshot,
                    deadline,
                )?
            };
            // Evidence the merged lane cannot read (an unknown gate, operation
            // or artifact inventory) used to wait only for the landed window;
            // past that window the landed lane decides, as it did before.
            let merged_unknown = merged_lane
                && matches!(
                    crate::broker::LandedSessionDecline::from_outcome(outcome),
                    Some(crate::broker::LandedSessionDecline::OperationUnknown)
                );
            let past_landed_window = landed_window_ms > 0
                && crate::decide_abandonment(
                    &crate::SessionActivity {
                        session_id: session.id,
                        last_activity_at: session.last_activity_at,
                        created_at: session.created_at,
                        agent_alive: None,
                        closed: false,
                    },
                    now_ms(),
                    landed_window_ms,
                )
                .is_abandoned();
            let fell_back = merged_unknown && past_landed_window;
            let outcome = if fell_back {
                crate::phase_telemetry::add("landed_merged_pr_fallback_to_landed", Duration::ZERO);
                self.try_close_landed_session(
                    session.id,
                    now_ms(),
                    landed_window_ms,
                    &mut process_table,
                    allow_snapshot,
                    deadline,
                )?
            } else {
                outcome
            };
            let merged_lane = merged_lane && !fell_back;
            let elapsed = started.elapsed();
            crate::phase_telemetry::add("landed_session_retirement", elapsed);
            // The queue's own share of `landed_session_retirement` (the
            // oldest-first lap adds the rest), and where it went by outcome.
            crate::phase_telemetry::add("landed_likely_session", elapsed);
            crate::phase_telemetry::add_keyed(
                "landed_likely_session_by_outcome",
                crate::broker::LandedSessionDecline::from_outcome(outcome)
                    .map_or("closed", crate::broker::LandedSessionDecline::code),
                elapsed,
            );
            summary.landed_elapsed_ms = summary
                .landed_elapsed_ms
                .saturating_add(u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX));
            crate::warn_unrecorded(
                "advance the likely-landed queue",
                self.store_ref()
                    .meta_set(LIKELY_LANDED_CURSOR_KEY, &session.id.to_string()),
            );
            let decline = crate::broker::LandedSessionDecline::from_outcome(outcome);
            if grant_first
                && grant == Some(session.id)
                && decline == Some(crate::broker::LandedSessionDecline::ProofTimedOut)
            {
                self.mark_landed_proof_unprovable(session.id);
            }
            decline_memo.record(self, session.id, key.as_ref(), decline);
            match decline {
                None => {
                    summary.landed_closed += 1;
                    summary.retired += 1;
                    summary.record_holder_evidence(self.closed_holder_evidence(session.id));
                    summary.record_close(if merged_lane {
                        crate::session_auto_close::CLOSE_REASON_MERGED_PULL_REQUEST
                    } else {
                        crate::session_auto_close::CLOSE_REASON_LANDED
                    });
                    crate::phase_telemetry::add("landed_sessions_closed", elapsed);
                    crate::phase_telemetry::add("landed_likely_closed", elapsed);
                    if merged_lane {
                        summary.merged_closed += 1;
                        crate::phase_telemetry::add("landed_merged_pr_closed", elapsed);
                    }
                }
                Some(reason) => {
                    *summary.landed_declined.entry(reason.code()).or_default() += 1;
                    crate::phase_telemetry::add(reason.telemetry_name(), Duration::ZERO);
                    if matches!(
                        reason,
                        crate::broker::LandedSessionDecline::BudgetExhausted
                            | crate::broker::LandedSessionDecline::Busy
                    ) {
                        summary.cut_short = true;
                        break;
                    }
                }
            }
        }
        Ok(judged)
    }
}
