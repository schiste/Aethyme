//! The judgement that closes a session or keeps it.

use super::*;

impl Broker {
    #[allow(clippy::too_many_arguments)]
    pub(super) fn judge_session_close(
        &mut self,
        session_id: i64,
        decision_now_ms: i64,
        abandon_after_ms: i64,
        process_table: &mut crate::session_holder::RecordedHolderProcessTable,
        allow_process_snapshot: bool,
        deadline: Option<std::time::Instant>,
        lane: SessionCloseLane,
    ) -> Result<AbandonedSessionCloseOutcome, BrokerOpError> {
        // Every Git child of a budgeted close attempt stops at the pass
        // deadline, the cleanliness listings re-run under the operation claim
        // included: a listing that outlives the pass would hold the lane past
        // its share. All
        // Git here only reads, and a stopped listing keeps the session.
        let _git_deadline = deadline.map(crate::git::limit_git_until);
        let require_landed = matches!(
            lane,
            SessionCloseLane::Landed | SessionCloseLane::MergedPullRequest
        );
        // One session deadline for the whole landed judgement: the proof, a
        // memoized re-proof before the operation claim and the re-checks under it
        // share this session's budget.
        let session_deadline = if require_landed {
            self.landed_proof_session_deadline(session_id, deadline)
        } else {
            deadline
        };
        let merged_lane = lane == SessionCloseLane::MergedPullRequest;
        let no_work_lane = lane == SessionCloseLane::NoWork;
        if abandon_after_ms <= 0 {
            return Ok(keep_with(
                process_table,
                AbandonmentKeepReason::WindowDisabled,
                AbandonedSessionCloseOutcome::NotDue,
            ));
        }
        // `[cleanup] stale_session_auto_close = false` turns the idle windows
        // off; the landed lanes, which prove the work landed, still run.
        if matches!(
            lane,
            SessionCloseLane::Abandonment | SessionCloseLane::NoWork
        ) {
            match crate::stale_session_policy::StaleSessionPolicy::load(self.main_root()) {
                Ok(policy) if !policy.auto_close => {
                    return Ok(keep_with(
                        process_table,
                        AbandonmentKeepReason::WindowDisabled,
                        AbandonedSessionCloseOutcome::NotDue,
                    ));
                }
                Ok(_) => {}
                Err(_) => {
                    return Ok(keep_with(
                        process_table,
                        AbandonmentKeepReason::PolicyUnavailable,
                        AbandonedSessionCloseOutcome::OperationEvidenceUnavailable,
                    ));
                }
            }
        }
        let candidate = match self.store_ref().session(session_id) {
            Ok(session) => session,
            Err(BrokerError::SessionNotFound(_)) => {
                return Ok(keep_with(
                    process_table,
                    AbandonmentKeepReason::Changed,
                    AbandonedSessionCloseOutcome::Changed,
                ));
            }
            Err(error) => return Err(error.into()),
        };
        if candidate.cleanup_state != crate::SessionCleanupState::Open
            || candidate.status.is_closed()
        {
            return Ok(keep_with(
                process_table,
                AbandonmentKeepReason::Changed,
                AbandonedSessionCloseOutcome::Changed,
            ));
        }
        if candidate.pid.is_some_and(crate::broker::session_pid_alive) {
            return Ok(keep_with(
                process_table,
                AbandonmentKeepReason::SessionPidAlive,
                AbandonedSessionCloseOutcome::ActiveProcess,
            ));
        }
        // A rescue push of this session left ambiguous would keep it open as
        // an unresolved operation, and nothing else retries it: settle it
        // from the remote first. Only a session with an unresolved operation
        // pays for the remote read.
        if lane == SessionCloseLane::Abandonment
            && self
                .session_operations_unresolved_since_boot(session_id)
                .unwrap_or(false)
        {
            self.settle_own_rescue_rows(session_id, deadline);
        }
        // An adopted session keeps the full window: its diff base is the
        // adopted HEAD, which can carry work done before the adoption.
        if no_work_lane && candidate.origin != crate::SessionOrigin::Spawned {
            return Ok(keep_with(
                process_table,
                AbandonmentKeepReason::NoWorkAdopted,
                AbandonedSessionCloseOutcome::NotDue,
            ));
        }
        // Nothing makes `session_abandoned_after_hours` at least
        // `session_landed_after_hours`. When it is shorter, the abandonment
        // window must not close a follow-up task the landed lanes protect.
        if matches!(
            lane,
            SessionCloseLane::Abandonment | SessionCloseLane::NoWork
        ) && let Ok(policy) = crate::load_retention_policy(self.main_root())
            && (no_work_lane
                || policy.session_abandoned_after_hours < policy.session_landed_after_hours)
        {
            let follow_up_on_spawned_checkout = candidate.origin == crate::SessionOrigin::Adopted
                && self
                    .store_ref()
                    .open_adopted_sessions_on_spawned_checkouts()
                    .map(|ids| ids.contains(&candidate.id))
                    .unwrap_or(true);
            match self.follow_up_protected(&candidate, follow_up_on_spawned_checkout) {
                Ok(false) => {}
                Ok(true) | Err(_) => {
                    // The protection exists so a follow-up is not closed
                    // while its work could still matter. A follow-up idle
                    // past the abandonment window with nothing to lose (the
                    // early-close rule, evaluated now and again under both
                    // claims) closes like any other session: `start
                    // --reuse` resumes it exactly.
                    let idle_past_window = matches!(
                        crate::decide_abandonment(
                            &SessionActivity {
                                session_id,
                                last_activity_at: candidate.last_activity_at,
                                created_at: candidate.created_at,
                                agent_alive: None,
                                closed: false,
                            },
                            decision_now_ms,
                            abandon_after_ms,
                        ),
                        crate::AbandonmentVerdict::Abandoned { .. }
                    );
                    let safe = lane == SessionCloseLane::Abandonment
                        && idle_past_window
                        && self.abandonment_safety_check(&candidate).is_ok();
                    if !safe {
                        return Ok(keep_with(
                            process_table,
                            AbandonmentKeepReason::FollowUpProtected,
                            AbandonedSessionCloseOutcome::NotDue,
                        ));
                    }
                    crate::phase_telemetry::add(
                        "session_abandonment_follow_up_safe",
                        std::time::Duration::ZERO,
                    );
                }
            }
        }
        // The merged-pull-request lane counts its window from the last merge
        // too: an agent that merged a minute ago may still be about to look.
        let merged_evidence = if merged_lane {
            match self.merged_pull_request_evidence(&candidate) {
                Ok(evidence) => Some(evidence),
                Err(reason) => {
                    return Ok(keep_with(
                        process_table,
                        AbandonmentKeepReason::LandedDeclined,
                        AbandonedSessionCloseOutcome::LandedDeclined(reason),
                    ));
                }
            }
        } else {
            None
        };
        let merged_at = merged_evidence.as_ref().map_or(0, |(_, at)| *at);
        let first_look = format!("{}_first", lane.look_name());
        let look_started = std::time::Instant::now();
        let first_metadata = match checked_worktree_metadata_ms(self.main_root(), &candidate) {
            Ok(metadata_ms) => metadata_ms,
            Err(_) => {
                crate::worktree_status_activity::note_look(
                    &first_look,
                    look_started.elapsed(),
                    false,
                );
                return Ok(keep_with(
                    process_table,
                    AbandonmentKeepReason::WorktreeActivityUnavailable,
                    AbandonedSessionCloseOutcome::WorktreeActivityUnavailable,
                ));
            }
        };
        // An agent that only reads (tool calls, no writes, no broker
        // command) still signals through its PreToolUse hook.
        let hook_activity = crate::agent_hook::hook_activity_ms(self.main_root(), session_id);
        let recent = |last_activity_at: i64, created_at: i64| {
            !matches!(
                crate::decide_abandonment(
                    &SessionActivity {
                        session_id,
                        last_activity_at,
                        created_at,
                        agent_alive: None,
                        closed: false,
                    },
                    decision_now_ms,
                    abandon_after_ms,
                ),
                crate::AbandonmentVerdict::Abandoned { .. }
            )
        };
        // Cheaper keeps first: a probe that times out costs two seconds of
        // the lane's budget. The probe's time can only raise the activity, so
        // what is recent without it is recent with it. Every check asked here
        // is asked again later.
        let refusal = {
            let _span = crate::phase_telemetry::span("session_close_before_probe");
            let activity = crate::worktree_status_activity::WorktreeActivity {
                metadata_ms: first_metadata.unwrap_or_default(),
                ..Default::default()
            };
            let known_activity = activity
                .metadata_ms
                .max(candidate.last_activity_at)
                .max(merged_at)
                .max(hook_activity);
            if recent(known_activity, candidate.created_at) {
                crate::worktree_status_activity::note_recent_verdict(
                    &first_look,
                    &activity,
                    candidate.last_activity_at,
                    candidate.last_activity_at.max(merged_at).max(hook_activity),
                    |at| recent(at, candidate.created_at),
                );
                process_table.note_not_due_before(
                    known_activity
                        .max(candidate.created_at)
                        .saturating_add(abandon_after_ms),
                );
                Some((
                    AbandonmentKeepReason::RecentActivity,
                    AbandonedSessionCloseOutcome::NotDue,
                ))
            } else {
                self.refusal_before_probe(
                    &candidate,
                    activity.metadata_ms,
                    decision_now_ms,
                    process_table,
                    lane,
                    deadline,
                )
            }
        };
        if let Some((reason, outcome)) = refusal {
            // A missing checkout has nothing to probe.
            if first_metadata.is_some() {
                crate::worktree_status_activity::note_look_avoided(
                    &first_look,
                    match outcome {
                        AbandonedSessionCloseOutcome::LandedDeclined(declined) => declined.code(),
                        _ => reason.code(),
                    },
                );
            }
            return Ok(keep_with(process_table, reason, outcome));
        }
        // A held claim or running work is a database fact: decided here, it
        // spares the first look, the landing proof and the cleanliness
        // listings. Only a keep; a session it passes is judged in full below.
        if let Some(kept) = self.landed_precheck_keep(
            &candidate,
            lane,
            decision_now_ms,
            process_table,
            allow_process_snapshot,
            deadline,
        ) {
            return Ok(kept);
        }
        // The merged-pull-request lane puts its probe off until just before
        // the operation claim: most of its sessions are kept by the proof.
        // Until then it judges by the index and `HEAD`, which can only
        // understate the activity; the holder is asked again with the probe.
        let (fs_activity, database_activity) = if merged_lane {
            process_table.note_probe_put_off(first_metadata.is_some());
            let metadata_ms = first_metadata.unwrap_or_default();
            (metadata_ms, metadata_ms)
        } else {
            match self.judge_first_look(
                &candidate,
                merged_at,
                hook_activity,
                decision_now_ms,
                abandon_after_ms,
                process_table,
                lane,
            ) {
                Ok(activity) => activity,
                Err(kept) => return Ok(kept),
            }
        };
        // Past the abandonment window, what closing would put at risk sets
        // how much longer the session waits (landed, pushed but unmerged,
        // unpushed or uncommitted work). Asked before any holder or process
        // evidence: it is the cheaper keep, and asked again under the operation claim.
        if lane == SessionCloseLane::Abandonment
            && let Err(kept) = self.stale_class_gate(
                &candidate,
                database_activity,
                decision_now_ms,
                process_table,
                false,
            )
        {
            return Ok(kept);
        }
        // The landing proof is asked before any holder, lease or process
        // evidence: most open sessions have not landed, and saying so costs
        // one ancestry check. It is asked again under the operation claim below.
        // The merged-pull-request lane is the exception: its sessions usually
        // have landed, so the proof is the content search that costs seconds,
        // and the holder (one process table per pass) is asked first.
        let mut landed_proof = if require_landed && !merged_lane {
            let _span = crate::phase_telemetry::span("landed_proof");
            match self.landed_session_decline_with_memo(
                &candidate,
                deadline,
                session_deadline,
                true,
                false,
            ) {
                Ok(proof) => Some(proof),
                Err(reason) => {
                    return Ok(keep_with(
                        process_table,
                        AbandonmentKeepReason::LandedDeclined,
                        AbandonedSessionCloseOutcome::LandedDeclined(reason),
                    ));
                }
            }
        } else {
            None
        };

        let holder = {
            let _span = crate::phase_telemetry::span("landed_holder_check");
            crate::session_holder::recorded_holder_liveness(
                self.store_ref(),
                session_id,
                process_table,
                allow_process_snapshot,
            )
        };
        let holder_event = self.store_ref().latest_session_holder_event(session_id)?;
        if holder_event.as_ref().map(|event| event.id) != holder.binding_event_id {
            return Ok(keep_with(
                process_table,
                AbandonmentKeepReason::Changed,
                AbandonedSessionCloseOutcome::Changed,
            ));
        }
        // The no-work lane needs a recorded holder that is provably gone, or
        // a live one that moved on to a newer session (the abandonment
        // window's rule): a session without one has only its age, which is
        // the full window's evidence, not this one's.
        if no_work_lane {
            let declined = match holder.liveness {
                crate::session_holder::RecordedHolderLiveness::Gone => None,
                crate::session_holder::RecordedHolderLiveness::Unbound => Some((
                    AbandonmentKeepReason::NoWorkHolderUnbound,
                    AbandonedSessionCloseOutcome::NotDue,
                )),
                crate::session_holder::RecordedHolderLiveness::Alive => {
                    let moved_on = match holder_event.as_ref() {
                        Some(event) => self.holder_moved_on(
                            session_id,
                            event,
                            fs_activity.max(candidate.last_activity_at),
                        )?,
                        None => None,
                    };
                    moved_on.is_none().then_some((
                        AbandonmentKeepReason::NoWorkHolderAlive,
                        AbandonedSessionCloseOutcome::ActiveProcess,
                    ))
                }
                crate::session_holder::RecordedHolderLiveness::Unknown
                    if process_table.process_listing_denied() =>
                {
                    Some((
                        AbandonmentKeepReason::HolderProcessTableDenied,
                        AbandonedSessionCloseOutcome::HolderUnavailable,
                    ))
                }
                crate::session_holder::RecordedHolderLiveness::Unknown => Some((
                    AbandonmentKeepReason::HolderUnknown,
                    AbandonedSessionCloseOutcome::HolderUnavailable,
                )),
            };
            if let Some((reason, outcome)) = declined {
                return Ok(keep_with(process_table, reason, outcome));
            }
        }
        let task_lease_binding_present = holder_event
            .as_ref()
            .is_some_and(crate::session_holder::task_lease_binding_present);
        let task_lease_expiry_enabled = crate::load_retention_policy(&self.main_root)
            .is_ok_and(|policy| policy.expire_abandoned_task_leases);
        // A landed session needs no opt-in to outlive a live holder: its work
        // is on the default branch and its worktree holds nothing uncommitted,
        // untracked, in progress or stashed (nor unclassified ignored content
        // when the ignored-directory sweep is on), so an
        // expired task lease plus the process-use checks below suffice. The
        // agent process itself routinely lives on, bound to later sessions.
        let holder_task_lease_expired = holder_event.as_ref().is_some_and(|event| {
            (task_lease_expiry_enabled || require_landed)
                && crate::session_holder::task_lease_expired(
                    event,
                    candidate.last_activity_at,
                    decision_now_ms,
                ) == Some(true)
        });
        let live_task_holder = if holder.liveness
            == crate::session_holder::RecordedHolderLiveness::Alive
            && holder_task_lease_expired
        {
            let Some(agent) = crate::session_holder::recorded_holder(self.store_ref(), session_id)?
            else {
                return Ok(keep_with(
                    process_table,
                    AbandonmentKeepReason::HolderRecordUnavailable,
                    AbandonedSessionCloseOutcome::ActiveProcess,
                ));
            };
            if crate::session_holder::is_shared_agent_service(&agent.command) {
                return Ok(keep_with(
                    process_table,
                    AbandonmentKeepReason::HolderSharedService,
                    AbandonedSessionCloseOutcome::ActiveProcess,
                ));
            }
            Some(agent)
        } else {
            None
        };
        // A live holder protects a session only while there is evidence it
        // uses that session. One orchestrating agent routinely holds dozens of
        // open sessions; when it was bound to a different session after this
        // one's last activity, it has moved on, and the running-work checks
        // below (open files with no holder exemption, gates, operations,
        // preparation, artifact producers, merge queue, leases) decide.
        let moved_on_to = if holder.liveness == crate::session_holder::RecordedHolderLiveness::Alive
            && live_task_holder.is_none()
        {
            match holder_event.as_ref() {
                Some(event) => self.holder_moved_on(
                    session_id,
                    event,
                    fs_activity.max(candidate.last_activity_at),
                )?,
                None => None,
            }
        } else {
            None
        };
        if moved_on_to.is_some() {
            crate::phase_telemetry::add("holder_moved_on_candidates", std::time::Duration::ZERO);
        }
        // A moved-on holder is no live holder of this session: the per-class
        // gate above (and again under the operation claim) decides how long its work
        // waits, uncommitted work included (the unpushed window, then the
        // archive path). Moved on means the same process (pid and start
        // time) was bound to another session of this repository after this
        // session's last activity and its latest binding here, so a bind
        // back, or any later activity here, makes it this session's holder
        // again. A process working in this checkout and a shared agent
        // service still keep it (below). A live explicit claim keeps it only
        // until the stale grace has run from the binding elsewhere.
        if require_landed {
            match holder.liveness {
                crate::session_holder::RecordedHolderLiveness::Gone => {}
                crate::session_holder::RecordedHolderLiveness::Alive
                    if live_task_holder.is_some() || moved_on_to.is_some() => {}
                crate::session_holder::RecordedHolderLiveness::Alive => {
                    return Ok(keep_with(
                        process_table,
                        AbandonmentKeepReason::LandedDeclined,
                        AbandonedSessionCloseOutcome::LandedDeclined(
                            LandedSessionDecline::HolderAlive,
                        ),
                    ));
                }
                crate::session_holder::RecordedHolderLiveness::Unbound => {
                    return Ok(keep_with(
                        process_table,
                        AbandonmentKeepReason::LandedDeclined,
                        AbandonedSessionCloseOutcome::LandedDeclined(
                            LandedSessionDecline::HolderUnbound,
                        ),
                    ));
                }
                // No process table may be taken this late in the pass: that
                // is the pass running out of time, not a holder nobody can
                // check, and the next pass asks again.
                crate::session_holder::RecordedHolderLiveness::Unknown
                    if !allow_process_snapshot && holder.binding_event_id.is_some() =>
                {
                    return Ok(keep_with(
                        process_table,
                        AbandonmentKeepReason::LandedDeclined,
                        AbandonedSessionCloseOutcome::LandedDeclined(
                            LandedSessionDecline::BudgetExhausted,
                        ),
                    ));
                }
                crate::session_holder::RecordedHolderLiveness::Unknown => {
                    return Ok(keep_with(
                        process_table,
                        AbandonmentKeepReason::LandedDeclined,
                        AbandonedSessionCloseOutcome::LandedDeclined(
                            LandedSessionDecline::HolderUnknown,
                        ),
                    ));
                }
            }
        }
        if merged_lane {
            crate::phase_telemetry::add(
                "landed_merged_pr_reached_proof",
                std::time::Duration::ZERO,
            );
            let _span = crate::phase_telemetry::span("landed_proof");
            match self.landed_session_decline_with_memo(
                &candidate,
                deadline,
                session_deadline,
                true,
                false,
            ) {
                Ok(proof) => landed_proof = Some(proof),
                Err(reason) => {
                    return Ok(keep_with(
                        process_table,
                        AbandonmentKeepReason::LandedDeclined,
                        AbandonedSessionCloseOutcome::LandedDeclined(reason),
                    ));
                }
            }
        }
        match holder.liveness {
            // A command refused the process listing (sandboxed) is not
            // evidence about any holder: it is counted as its own reason, and
            // the pass took no further snapshot for it.
            crate::session_holder::RecordedHolderLiveness::Unknown
                if process_table.process_listing_denied() =>
            {
                return Ok(keep_with(
                    process_table,
                    AbandonmentKeepReason::HolderProcessTableDenied,
                    AbandonedSessionCloseOutcome::HolderUnavailable,
                ));
            }
            crate::session_holder::RecordedHolderLiveness::Unknown => {
                return Ok(keep_with(
                    process_table,
                    AbandonmentKeepReason::HolderUnknown,
                    AbandonedSessionCloseOutcome::HolderUnavailable,
                ));
            }
            crate::session_holder::RecordedHolderLiveness::Alive
                if live_task_holder.is_none() && moved_on_to.is_none() =>
            {
                return Ok(keep_with(
                    process_table,
                    AbandonmentKeepReason::HolderAliveCurrent,
                    AbandonedSessionCloseOutcome::ActiveProcess,
                ));
            }
            crate::session_holder::RecordedHolderLiveness::Gone
            | crate::session_holder::RecordedHolderLiveness::Unbound => {}
            crate::session_holder::RecordedHolderLiveness::Alive => {}
        }
        // No close without a complete process listing in this pass. A pass
        // refused the listing (a worker that inherited a caller's sandbox)
        // closes nothing, `Unbound` sessions included, which need no holder
        // listing of their own.
        let listing = {
            let _span = crate::phase_telemetry::span("session_close_process_listing");
            process_table.require_complete_listing(allow_process_snapshot)
        };
        if let Err(denied) = listing {
            let (reason, outcome) = if require_landed {
                (
                    AbandonmentKeepReason::LandedDeclined,
                    AbandonedSessionCloseOutcome::LandedDeclined(
                        LandedSessionDecline::HolderUnknown,
                    ),
                )
            } else if denied {
                (
                    AbandonmentKeepReason::HolderProcessTableDenied,
                    AbandonedSessionCloseOutcome::HolderUnavailable,
                )
            } else {
                (
                    AbandonmentKeepReason::HolderUnknown,
                    AbandonedSessionCloseOutcome::HolderUnavailable,
                )
            };
            return Ok(keep_with(process_table, reason, outcome));
        }

        // Every admitted session command holds the shared side from before
        // Broker::open (and its maintenance pass) through completion. The
        // exclusive side closes the startup-admission race and stays held
        // through the final lifecycle/CAS checks.
        // A remembered landing is a shortcut for judging, never for the
        // close. Before the operation claim is taken (so no claim is held
        // through a content search), search again without the memo; the
        // second look then re-checks only that HEAD and the default-branch
        // tip are those this fresh search proved, and that nothing new is in
        // the checkout.
        //
        // "Search again" may be answered by this process's own cached verdict
        // for the identical (head, target) pair (`LandingVerdictCache`). That
        // is equivalent to a fresh search: the search reads immutable
        // objects, the key holds the full commit ids, and the merge base is
        // recomputed live before the lookup, so a moved head, tip or base is a
        // different key. Only the landed-proof memo is bypassed here.
        if let Some(remembered) = landed_proof.as_ref().filter(|proof| proof.memoized) {
            let _span = crate::phase_telemetry::span("landed_reproof_before_claims");
            match self.landed_session_decline_with_memo(
                &candidate,
                deadline,
                session_deadline,
                false,
                true,
            ) {
                Ok(fresh) if fresh.head == remembered.head && !fresh.memoized => {
                    landed_proof = Some(fresh);
                }
                Ok(_) => {
                    return Ok(keep_with(
                        process_table,
                        AbandonmentKeepReason::LandedDeclined,
                        AbandonedSessionCloseOutcome::LandedDeclined(
                            LandedSessionDecline::MovedBeforeClose,
                        ),
                    ));
                }
                Err(reason) => {
                    return Ok(keep_with(
                        process_table,
                        AbandonmentKeepReason::LandedDeclined,
                        AbandonedSessionCloseOutcome::LandedDeclined(reason),
                    ));
                }
            }
        }
        if merged_lane {
            // Out of the pass's time: no probe, and no close without one. The
            // session's own budget is not asked here: spent, it ends in what
            // the checks under the claim find first (busy, a held lease, an
            // unknown operation that falls back to the landed lane), and a
            // `proof_timed_out` here would lengthen the streak instead.
            #[cfg(test)]
            let deadline = DEADLINE_AT_LATE_PROBE
                .with(std::cell::Cell::get)
                .or(deadline);
            if deadline.is_some_and(|deadline| std::time::Instant::now() >= deadline) {
                return Ok(keep_with(
                    process_table,
                    AbandonmentKeepReason::LandedDeclined,
                    AbandonedSessionCloseOutcome::LandedDeclined(
                        LandedSessionDecline::BudgetExhausted,
                    ),
                ));
            }
            let (fs_activity, _) = match self.judge_first_look(
                &candidate,
                merged_at,
                hook_activity,
                decision_now_ms,
                abandon_after_ms,
                process_table,
                lane,
            ) {
                Ok(activity) => activity,
                Err(kept) => return Ok(kept),
            };
            // A holder judged moved on by the index and `HEAD` may not have
            // by a changed file.
            if moved_on_to.is_some()
                && let Some(event) = holder_event.as_ref()
                && self
                    .holder_moved_on(
                        session_id,
                        event,
                        fs_activity.max(candidate.last_activity_at),
                    )?
                    .is_none()
            {
                return Ok(keep_with(
                    process_table,
                    AbandonmentKeepReason::LandedDeclined,
                    AbandonedSessionCloseOutcome::LandedDeclined(LandedSessionDecline::HolderAlive),
                ));
            }
        }
        // Both claims (the operation claim below, the lifecycle claim at the
        // close) are non-blocking: a busy one declines the session
        // (`busy`) instead of waiting, so this pass never waits on a lock here.
        let operation_claim = {
            let _span = crate::phase_telemetry::span("session_close_operation_guard");
            crate::file_lock::try_acquire_session_operation_guard(
                self.main_root(),
                session_id,
                crate::file_lock::SessionOperationLockMode::Exclusive,
            )
        };
        let _operation_claim = match operation_claim {
            Ok(Some(guard)) => guard,
            Ok(None) => {
                return Ok(keep_with(
                    process_table,
                    AbandonmentKeepReason::OperationGuardBusy,
                    AbandonedSessionCloseOutcome::OperationGuardBusy,
                ));
            }
            Err(_) => {
                return Ok(keep_with(
                    process_table,
                    AbandonmentKeepReason::OperationGuardUnavailable,
                    AbandonedSessionCloseOutcome::OperationEvidenceUnavailable,
                ));
            }
        };
        if candidate.pid.is_some_and(crate::broker::session_pid_alive) {
            return Ok(keep_with(
                process_table,
                AbandonmentKeepReason::SessionPidAlive,
                AbandonedSessionCloseOutcome::ActiveProcess,
            ));
        }

        #[cfg(test)]
        UNDER_OPERATION_CLAIM.with(|hook| {
            if let Some(hook) = hook.borrow_mut().as_mut() {
                hook();
            }
        });

        // The repository lifecycle claim is taken only for the close itself,
        // at the end. Every check from here to there runs under the
        // per-session operation claim taken above; held through them, the
        // lifecycle claim kept foreground `start` and `finish` waiting for
        // 9 to 14 s per close on the busiest repository (the remote, status,
        // process-use and pull-request reads below). Under the lifecycle
        // claim the close compares this stamp of the checkout's commit state
        // (HEAD, the branch tip, the index file) with the same stamp taken
        // then, re-checks the start reservation and the spawned process, and
        // the close compare-and-set re-checks the session row, its holder
        // binding and its leases. Anything that moved keeps the session for
        // this pass.
        let stamp_before = abandonment_checkout_stamp(&candidate);

        let current = match self.store_ref().session(session_id) {
            Ok(session) => session,
            Err(BrokerError::SessionNotFound(_)) => {
                return Ok(keep_with(
                    process_table,
                    AbandonmentKeepReason::Changed,
                    AbandonedSessionCloseOutcome::Changed,
                ));
            }
            Err(error) => return Err(error.into()),
        };
        if current.cleanup_state != crate::SessionCleanupState::Open || current.status.is_closed() {
            return Ok(keep_with(
                process_table,
                AbandonmentKeepReason::Changed,
                AbandonedSessionCloseOutcome::Changed,
            ));
        }
        // A running `broker start` (a `--reuse` of this checkout included)
        // reserves the path before it records anything: the checkout is in
        // use, and closing it now would race that start.
        let start_reserved = {
            let _span = crate::phase_telemetry::span("session_close_start_reservation");
            crate::start_reservation::path_is_reserved(
                self.main_root(),
                std::path::Path::new(&current.worktree_path),
            )
        };
        if start_reserved {
            return Ok(keep_with(
                process_table,
                AbandonmentKeepReason::StartReserved,
                AbandonedSessionCloseOutcome::OperationActive,
            ));
        }
        let claimed_look = format!("{}_claimed", lane.look_name());
        let claimed_activity = {
            let _span = crate::phase_telemetry::span("session_close_checkout_activity");
            self.look_at_activity(&current, &claimed_look)
        };
        let claimed_activity = match claimed_activity {
            Ok(activity) => activity.unwrap_or_default(),
            Err(_) => {
                return Ok(keep_with(
                    process_table,
                    AbandonmentKeepReason::WorktreeActivityUnavailable,
                    AbandonedSessionCloseOutcome::WorktreeActivityUnavailable,
                ));
            }
        };
        let claimed_fs_activity = claimed_activity.newest_ms();
        let fs_activity = claimed_fs_activity;
        crate::worktree_status_activity::note_recent_verdict(
            &claimed_look,
            &claimed_activity,
            current.last_activity_at,
            current.last_activity_at.max(merged_at),
            |at| recent(at, current.created_at),
        );
        let activity_at = fs_activity.max(current.last_activity_at).max(merged_at);
        let observed_at = decision_now_ms;
        let crate::AbandonmentVerdict::Abandoned { idle_ms } = crate::decide_abandonment(
            &SessionActivity {
                session_id,
                last_activity_at: activity_at,
                created_at: current.created_at,
                agent_alive: None,
                closed: false,
            },
            observed_at,
            abandon_after_ms,
        ) else {
            process_table.note_not_due_before(
                activity_at
                    .max(current.created_at)
                    .saturating_add(abandon_after_ms),
            );
            return Ok(keep_with(
                process_table,
                AbandonmentKeepReason::RecentActivity,
                AbandonedSessionCloseOutcome::NotDue,
            ));
        };

        // Recheck the spawned PID under the operation claim (and again under
        // the lifecycle claim before the close). PID reuse can only make
        // this conservative: any occupant keeps the session open.
        if current.pid.is_some_and(crate::broker::session_pid_alive) {
            return Ok(keep_with(
                process_table,
                AbandonmentKeepReason::SessionPidAlive,
                AbandonedSessionCloseOutcome::ActiveProcess,
            ));
        }
        let current_holder_event = self.store_ref().latest_session_holder_event(session_id)?;
        if current_holder_event.as_ref().map(|event| event.id) != holder.binding_event_id {
            return Ok(keep_with(
                process_table,
                AbandonmentKeepReason::Changed,
                AbandonedSessionCloseOutcome::Changed,
            ));
        }
        if live_task_holder.is_some()
            && !current_holder_event.as_ref().is_some_and(|event| {
                crate::session_holder::task_lease_expired(
                    event,
                    current.last_activity_at,
                    observed_at,
                ) == Some(true)
            })
        {
            return Ok(keep_with(
                process_table,
                AbandonmentKeepReason::TaskLeaseCurrent,
                AbandonedSessionCloseOutcome::ActiveProcess,
            ));
        }

        // A versioned task binding can outlive its broker parent: inspect the
        // native child protocols while holding both the per-session operation
        // claim and repository lifecycle claim. Unknown inventories never
        // authorize closure. Legacy gone/unbound sessions are asked only for
        // running gates (below) and avoid a system-wide lsof scan.
        let mut _artifact_use_reclaimer = None;
        if task_lease_binding_present || merged_lane || no_work_lane || moved_on_to.is_some() {
            if deadline.is_some_and(|deadline| std::time::Instant::now() >= deadline) {
                return Ok(keep_with(
                    process_table,
                    AbandonmentKeepReason::DeadlineReached,
                    AbandonedSessionCloseOutcome::OperationEvidenceUnavailable,
                ));
            }
            if let Some((reason, outcome)) = self.running_work_keep(
                session_id,
                deadline,
                merged_lane || no_work_lane || moved_on_to.is_some(),
                require_landed,
            ) {
                return Ok(keep_with(process_table, reason, outcome));
            }
            // Asked only inside this block: a Landed close of a session whose
            // holder has no task lease and has not moved on never reaches it.
            // Every lane asks the declaration and the preparation record, not
            // the prepared state: only a running preparation, or one that
            // cannot be ruled out, keeps the session. Whether the prepared
            // state is usable (an input or runtime missing, say, as under a
            // bare launchd PATH) says nothing about whether anyone is
            // preparing, and hashing every input for it cost 276 digests
            // and 39 s in 70 gc passes on one busy repository. An invalid
            // or unknown answer is `operation_unknown`, so past the landed
            // window a merged-pull-request session is retried in the Landed
            // lane, which may skip this block.
            let preparation = self.preparation_activity(&current).map_err(drop);
            crate::phase_telemetry::add(
                match &preparation {
                    Ok(crate::preparation::PreparationActivity::InProgress) => {
                        "session_close_preparation_activity_in_progress"
                    }
                    Ok(crate::preparation::PreparationActivity::Idle) => {
                        "session_close_preparation_activity_idle"
                    }
                    Ok(crate::preparation::PreparationActivity::Invalid) => {
                        "session_close_preparation_activity_invalid"
                    }
                    Err(()) => "session_close_preparation_activity_unreadable",
                },
                std::time::Duration::ZERO,
            );
            match preparation {
                Ok(crate::preparation::PreparationActivity::InProgress) => {
                    return Ok(keep_with(
                        process_table,
                        AbandonmentKeepReason::PreparationInProgress,
                        AbandonedSessionCloseOutcome::OperationActive,
                    ));
                }
                Ok(crate::preparation::PreparationActivity::Invalid) => {
                    return Ok(keep_with(
                        process_table,
                        AbandonmentKeepReason::PreparationInvalid,
                        AbandonedSessionCloseOutcome::OperationEvidenceUnavailable,
                    ));
                }
                Ok(crate::preparation::PreparationActivity::Idle) => {}
                Err(_) => {
                    return Ok(keep_with(
                        process_table,
                        AbandonmentKeepReason::PreparationUnknown,
                        AbandonedSessionCloseOutcome::OperationEvidenceUnavailable,
                    ));
                }
            }
            let worktree = std::path::Path::new(&current.worktree_path);
            // A parked session has no checkout and so no artifact-use
            // lock or producers there: its branch ref (and, when it held
            // unsaved work, its snapshot) is the safety. Whether that work
            // lets it close at all is the work class's call, not this one's.
            let parked_absent = std::fs::symlink_metadata(worktree)
                .is_err_and(|error| error.kind() == std::io::ErrorKind::NotFound)
                && self
                    .parked_checkout(current.id)
                    .is_some_and(|parked| parked.path == current.worktree_path);
            if !parked_absent {
                match std::fs::symlink_metadata(worktree) {
                    Ok(metadata) if metadata.is_dir() && !metadata.file_type().is_symlink() => {}
                    _ => {
                        return Ok(keep_with(
                            process_table,
                            AbandonmentKeepReason::CheckoutNotDirectory,
                            AbandonedSessionCloseOutcome::OperationEvidenceUnavailable,
                        ));
                    }
                }
                // A `running` marker whose producer is proved gone (PID and
                // start token absent or reused, process group absent, checked
                // twice) leaks when a guarded command or gate is killed. It does
                // not keep an abandoned session: measured on one busy repository,
                // 165 keeps in 38 gc passes were all such markers. Markers
                // without that proof, and a held lock, still keep it.
                let reclaimer = {
                    let _span = crate::phase_telemetry::span("session_close_artifact_use");
                    crate::file_lock::artifact_use::try_artifact_use_reclaimer_past_exited_producers(
                        self.main_root(),
                        worktree,
                    )
                };
                if let Ok((_, passed)) = &reclaimer {
                    for _ in 0..*passed {
                        crate::phase_telemetry::add(
                            "session_close_artifact_use_stale_recovered",
                            std::time::Duration::ZERO,
                        );
                    }
                }
                let reclaimer = reclaimer.map(|(attempt, _)| attempt);
                match reclaimer {
                Ok(crate::file_lock::artifact_use::ArtifactUseReclaimTry::Acquired(reclaimer)) => {
                    _artifact_use_reclaimer = Some(reclaimer);
                }
                Ok(crate::file_lock::artifact_use::ArtifactUseReclaimTry::Blocked(
                    crate::file_lock::artifact_use::ArtifactUseReclaimBlock::UnknownProducer {
                        legacy_device_renumbered,
                        ..
                    },
                )) if legacy_device_renumbered > 0 => {
                    return Ok(keep_with(
                        process_table,
                        AbandonmentKeepReason::LegacyArtifactMarkers,
                        AbandonedSessionCloseOutcome::LegacyArtifactMarkers(
                            legacy_device_renumbered,
                        ),
                    ));
                }
                Ok(crate::file_lock::artifact_use::ArtifactUseReclaimTry::Blocked(
                    block @ (crate::file_lock::artifact_use::ArtifactUseReclaimBlock::Contended
                    | crate::file_lock::artifact_use::ArtifactUseReclaimBlock::UnknownProducer {
                        ..
                    }),
                )) => {
                    crate::phase_telemetry::add(
                        if matches!(
                            block,
                            crate::file_lock::artifact_use::ArtifactUseReclaimBlock::Contended
                        ) {
                            "session_close_artifact_use_blocked_contended"
                        } else {
                            "session_close_artifact_use_blocked_unknown_producer"
                        },
                        std::time::Duration::ZERO,
                    );
                    return Ok(keep_with(
                        process_table,
                        AbandonmentKeepReason::ArtifactProducerActive,
                        AbandonedSessionCloseOutcome::OperationActive,
                    ));
                }
                Ok(crate::file_lock::artifact_use::ArtifactUseReclaimTry::Blocked(
                    crate::file_lock::artifact_use::ArtifactUseReclaimBlock::ProtocolUnavailable,
                ))
                | Err(_) => {
                    return Ok(keep_with(
                        process_table,
                        AbandonmentKeepReason::ArtifactProtocolUnavailable,
                        AbandonedSessionCloseOutcome::OperationEvidenceUnavailable,
                    ));
                }
            }
            }
            if deadline.is_some_and(|deadline| std::time::Instant::now() >= deadline) {
                return Ok(keep_with(
                    process_table,
                    AbandonmentKeepReason::DeadlineReached,
                    AbandonedSessionCloseOutcome::OperationEvidenceUnavailable,
                ));
            }
        } else if let Some((reason, outcome)) = self.running_gate_keep(session_id, deadline) {
            // A holder bound without the task-lease protocol, or none: a gate
            // still running works in this checkout whatever became of the
            // holder. An unresolved operation does not keep such a session:
            // a lost outcome would hold it for ever.
            return Ok(keep_with(process_table, reason, outcome));
        }
        // A live task holder is excused only after this open-file check. The
        // merged-pull-request lane runs it for every holder, a legacy binding
        // included: two quiet hours alone do not show nobody works there.
        // The opt-in abandonment lane tolerates the live holder's own working
        // directory; the landed lane does not: an agent sitting in its
        // worktree is using it.
        // A session closing early (before its class window) tolerates no
        // process in its checkout, not even its recorded holder's.
        let early_safe = process_table.early_safe_close();
        let exempt_holder = if require_landed || moved_on_to.is_some() || early_safe {
            None
        } else {
            live_task_holder.as_ref().map(|agent| agent.pid)
        };
        // An `Unbound` session (no holder recorded, or a shared agent service)
        // has no process to observe, so the abandonment window requires the
        // complete open-file and working-directory observation before it
        // closes one.
        let process_use_checked = task_lease_binding_present
            || merged_lane
            || no_work_lane
            || early_safe
            || moved_on_to.is_some()
            || (lane == SessionCloseLane::Abandonment
                && holder.liveness == crate::session_holder::RecordedHolderLiveness::Unbound);
        // For a moved-on holder a process in the checkout is the holder (or
        // anything) still using it.
        let in_use = |outcome: AbandonedSessionCloseOutcome| match outcome {
            AbandonedSessionCloseOutcome::OperationActive
                if moved_on_to.is_some() && require_landed =>
            {
                AbandonedSessionCloseOutcome::LandedDeclined(LandedSessionDecline::HolderAliveInUse)
            }
            other => other,
        };
        // Avoid a system-wide open-file listing when abandonment already
        // cannot write. A pass that has an observation keeps using it.
        if process_use_checked
            && lane == SessionCloseLane::Abandonment
            && process_table.needs_initial_process_use_snapshot()
            && !self.store().abandonment_writer_available()?
        {
            return Ok(keep_with(
                process_table,
                AbandonmentKeepReason::DatabaseBusy,
                AbandonedSessionCloseOutcome::DatabaseBusy,
            ));
        }
        if process_use_checked
            && let Some(kept) = process_use_verdict(
                process_table,
                self.main_root(),
                std::path::Path::new(&current.worktree_path),
                deadline,
                exempt_holder,
                require_landed,
            )
        {
            return Ok(in_use(kept));
        }

        let leases = self
            .store_ref()
            .unreleased_unexpired_leases_for_sessions_at(&[session_id], observed_at)?;
        // Implicit leases are a projection of the session's diff, not an
        // independent activity signal. Once its holder and activity checks
        // permit retirement, those leases must close with the session; an
        // unbound legacy session otherwise holds them forever. Explicit
        // claims retain their own conservative liveness guard.
        let explicit_leases = leases
            .iter()
            .filter(|lease| lease.kind == LeaseKind::Explicit)
            .cloned()
            .collect::<Vec<_>>();
        if no_work_lane {
            if !explicit_leases.is_empty() {
                return Ok(keep_with(
                    process_table,
                    AbandonmentKeepReason::NoWorkExplicitClaim,
                    AbandonedSessionCloseOutcome::LeaseHeld,
                ));
            }
            // The holder must have been gone for the stale grace, counted
            // from the persisted first sighting (or the boot, for a holder
            // that started before it). The first sighting is persisted here,
            // so a later pass can see the grace end.
            let (Some(binding_event_id), Some(holder_process)) = (
                holder.binding_event_id,
                crate::session_holder::recorded_holder(self.store_ref(), session_id)?,
            ) else {
                return Ok(keep_with(
                    process_table,
                    AbandonmentKeepReason::NoWorkHolderUnbound,
                    AbandonedSessionCloseOutcome::NotDue,
                ));
            };
            // A holder that moved on is not gone; the open-file and
            // working-directory observation below decides instead.
            if moved_on_to.is_none() {
                let table = process_table.table_for(session_id, binding_event_id);
                match crate::lease_liveness::record_gone_holder_for_abandoned_session(
                    self.store(),
                    session_id,
                    binding_event_id,
                    &holder_process,
                    table,
                    deadline,
                )? {
                    crate::lease_liveness::GoneHolderWrite::Skipped
                    | crate::lease_liveness::GoneHolderWrite::Recorded => {}
                    crate::lease_liveness::GoneHolderWrite::DatabaseBusy => {
                        return Ok(keep_with(
                            process_table,
                            AbandonmentKeepReason::DatabaseBusy,
                            AbandonedSessionCloseOutcome::DatabaseBusy,
                        ));
                    }
                }
                let table = process_table.table_for(session_id, binding_event_id);
                let grace_ms = crate::lease_liveness::LeaseLivenessPolicy::load(self.main_root())
                    .stale_grace_ms;
                let gone_past_grace = matches!(
                    crate::lease_liveness::observe_holder(self.store_ref(), session_id, table, observed_at),
                    Ok((crate::lease_liveness::HolderObservation::Gone { since }, _))
                        if since.saturating_add(grace_ms) <= observed_at
                );
                if !gone_past_grace {
                    return Ok(keep_with(
                        process_table,
                        AbandonmentKeepReason::NoWorkHolderGoneRecently,
                        AbandonedSessionCloseOutcome::NotDue,
                    ));
                }
            }
        }
        if !explicit_leases.is_empty() {
            let _span = crate::phase_telemetry::span("session_close_explicit_claims");
            let bound_holder =
                crate::session_holder::recorded_holder(self.store_ref(), session_id)?;
            let shared_holder = bound_holder.as_ref().is_some_and(|holder| {
                crate::session_holder::is_shared_agent_service(&holder.command)
            });
            let lease_table = holder.binding_event_id.and_then(|event_id| {
                if shared_holder {
                    process_table.refresh_for_binding(session_id, event_id, allow_process_snapshot)
                } else {
                    process_table.table_for(session_id, event_id)
                }
            });
            if let (Some(binding_event_id), Some(holder_process)) =
                (holder.binding_event_id, bound_holder.as_ref())
            {
                match crate::lease_liveness::record_gone_holder_for_abandoned_session(
                    self.store(),
                    session_id,
                    binding_event_id,
                    holder_process,
                    lease_table,
                    deadline,
                )? {
                    crate::lease_liveness::GoneHolderWrite::Skipped
                    | crate::lease_liveness::GoneHolderWrite::Recorded => {}
                    crate::lease_liveness::GoneHolderWrite::DatabaseBusy => {
                        return Ok(keep_with(
                            process_table,
                            AbandonmentKeepReason::DatabaseBusy,
                            AbandonedSessionCloseOutcome::DatabaseBusy,
                        ));
                    }
                }
            }
            let lease_policy = crate::lease_liveness::LeaseLivenessPolicy::load(self.main_root());
            let liveness_result = match live_task_holder.as_ref().and_then(|_| {
                current_holder_event.as_ref().and_then(|event| {
                    crate::session_holder::task_lease(event).map(|lease| {
                        event
                            .ts
                            .max(current.last_activity_at)
                            .saturating_add(lease.duration_ms)
                    })
                })
            }) {
                Some(expired_at) => {
                    crate::lease_liveness::assess_for_abandonment_with_task_lease_expiry(
                        self.store_ref(),
                        &explicit_leases,
                        lease_table,
                        observed_at,
                        lease_policy,
                        session_id,
                        expired_at,
                    )
                }
                None => {
                    // A moved-on holder (never a live task holder) holds the
                    // claims only until the stale grace has run from the
                    // binding elsewhere.
                    let moved_on_since = if moved_on_to.is_some() {
                        current_holder_event.as_ref().and_then(|event| {
                            self.holder_moved_on_since(
                                session_id,
                                event,
                                claimed_fs_activity.max(current.last_activity_at),
                            )
                            .ok()
                            .flatten()
                        })
                    } else {
                        None
                    };
                    match moved_on_since {
                        Some(since) => crate::lease_liveness::assess_for_abandonment_moved_on(
                            self.store_ref(),
                            &explicit_leases,
                            lease_table,
                            observed_at,
                            lease_policy,
                            session_id,
                            since,
                        ),
                        None => crate::lease_liveness::assess_for_abandonment(
                            self.store_ref(),
                            &explicit_leases,
                            lease_table,
                            observed_at,
                            lease_policy,
                        ),
                    }
                }
            };
            let liveness = match liveness_result {
                Ok(liveness) => liveness,
                Err(_) => {
                    return Ok(keep_with(
                        process_table,
                        AbandonmentKeepReason::LeaseUnavailable,
                        AbandonedSessionCloseOutcome::LeaseUnavailable,
                    ));
                }
            };
            // A legacy session, created before the broker recorded holders,
            // has no process to observe, so its claims would hold forever.
            // Age is the only evidence it can have: past the abandonment
            // window (judged above), with no unresolved operation, no
            // preparation in progress and no process using its checkout, its
            // claims stop holding. A session merely without a holder record
            // today (an unidentified caller: a person, an unrecognised agent,
            // a sandboxed start) is not legacy and keeps its claims. Every
            // other basis keeps its own rule.
            let legacy_unbound = holder.binding_event_id.is_none()
                && bound_holder.is_none()
                && current.created_at < HOLDER_RECORDING_SHIPPED_MS
                && matches!(
                    self.store_ref()
                        .latest_session_holder_gone_event(session_id),
                    Ok(None)
                );
            let legacy_claims_release_candidate = legacy_unbound
                && liveness.iter().any(|lease| {
                    lease.liveness_evidence.holds
                        && lease.liveness_evidence.basis == "no_recorded_holder"
                });
            if legacy_claims_release_candidate
                && let Some(kept) = process_use_verdict(
                    process_table,
                    self.main_root(),
                    std::path::Path::new(&current.worktree_path),
                    deadline,
                    None,
                    false,
                )
            {
                // A process in the checkout, or an observation that could not
                // be made, keeps the claim.
                return Ok(kept);
            }
            let legacy_claims_released = legacy_claims_release_candidate
                && matches!(
                    self.session_operations_unresolved_since_boot(session_id),
                    Ok(false)
                )
                && matches!(
                    self.preparation_activity(&current),
                    Ok(crate::preparation::PreparationActivity::Idle)
                );
            if legacy_claims_released {
                crate::phase_telemetry::add(
                    "legacy_unbound_claims_released",
                    std::time::Duration::ZERO,
                );
            }
            if liveness.iter().any(|lease| {
                lease.liveness_evidence.holds
                    && !(legacy_claims_released
                        && lease.liveness_evidence.basis == "no_recorded_holder")
            }) {
                return Ok(keep_with(
                    process_table,
                    AbandonmentKeepReason::LeaseHeld,
                    AbandonedSessionCloseOutcome::LeaseHeld,
                ));
            }
        }
        if self
            .store_ref()
            .latest_session_holder_event(session_id)?
            .map(|event| event.id)
            != holder.binding_event_id
        {
            return Ok(keep_with(
                process_table,
                AbandonmentKeepReason::Changed,
                AbandonedSessionCloseOutcome::Changed,
            ));
        }
        // The final look is real evidence: whatever observation it returns,
        // fresh or re-taken, is checked for processes in the checkout again.
        // (It used to check only that one existed, so a re-taken observation
        // that showed new work there was never read.)
        if process_use_checked {
            if deadline.is_some_and(|deadline| std::time::Instant::now() >= deadline) {
                return Ok(keep_with(
                    process_table,
                    AbandonmentKeepReason::DeadlineReached,
                    AbandonedSessionCloseOutcome::OperationEvidenceUnavailable,
                ));
            }
            if let Some(kept) = process_use_verdict(
                process_table,
                self.main_root(),
                std::path::Path::new(&current.worktree_path),
                deadline,
                exempt_holder,
                require_landed,
            ) {
                return Ok(in_use(kept));
            }
        }

        // Retention policy can be edited while the process and filesystem
        // witnesses are collected. Re-read it immediately before the close
        // CAS so disabling the opt-in revokes age-expiry authority at once.
        if live_task_holder.is_some() {
            let policy = match crate::load_retention_policy(&self.main_root) {
                Ok(policy) => policy,
                Err(_) => {
                    return Ok(keep_with(
                        process_table,
                        AbandonmentKeepReason::PolicyUnavailable,
                        AbandonedSessionCloseOutcome::OperationEvidenceUnavailable,
                    ));
                }
            };
            if !(policy.expire_abandoned_task_leases || require_landed)
                || !current_holder_event.as_ref().is_some_and(|event| {
                    crate::session_holder::task_lease_expired(
                        event,
                        current.last_activity_at,
                        observed_at,
                    ) == Some(true)
                })
            {
                return Ok(keep_with(
                    process_table,
                    AbandonmentKeepReason::TaskLeaseCurrent,
                    AbandonedSessionCloseOutcome::ActiveProcess,
                ));
            }
        }

        // A moved-on holder is asked again under the operation claim: the same later
        // binding elsewhere, after this session's current activity and its
        // own latest binding. What the checkout holds is left to the work
        // class, read again below.
        if moved_on_to.is_some() {
            let still_moved_on = match current_holder_event.as_ref() {
                Some(event) => self.holder_moved_on(
                    session_id,
                    event,
                    claimed_fs_activity.max(current.last_activity_at),
                )?,
                None => None,
            };
            if still_moved_on.is_none() {
                return Ok(keep_with(
                    process_table,
                    AbandonmentKeepReason::Changed,
                    AbandonedSessionCloseOutcome::Changed,
                ));
            }
        }

        // Recheck delivery and local changes while the operation claim is
        // held (the close then compares the commit state under the lifecycle
        // claim). Unknown evidence preserves the session.
        if require_landed {
            let Ok(policy) = crate::load_retention_policy(self.main_root()) else {
                return Ok(keep_with(
                    process_table,
                    AbandonmentKeepReason::PolicyUnavailable,
                    AbandonedSessionCloseOutcome::OperationEvidenceUnavailable,
                ));
            };
            let configured_hours = if merged_lane {
                policy.session_merged_after_hours
            } else {
                policy.session_landed_after_hours
            };
            let configured_ms = i64::from(configured_hours).saturating_mul(3_600_000);
            if policy.session_abandoned_after_hours == 0
                || configured_ms <= 0
                || idle_ms < configured_ms
            {
                return Ok(keep_with(
                    process_table,
                    AbandonmentKeepReason::Changed,
                    AbandonedSessionCloseOutcome::Changed,
                ));
            }
            let Some(proof) = landed_proof.as_ref() else {
                return Ok(keep_with(
                    process_table,
                    AbandonmentKeepReason::Changed,
                    AbandonedSessionCloseOutcome::Changed,
                ));
            };
            #[cfg(test)]
            BEFORE_LANDED_RECHECK.with(|hook| {
                if let Some(hook) = hook.borrow_mut().as_mut() {
                    hook();
                }
            });
            let moved = {
                let _span = crate::phase_telemetry::span("landed_proof_recheck");
                self.landed_proof_still_holds(&current, proof, deadline, session_deadline)
            };
            if let Some(reason) = moved {
                return Ok(keep_with(
                    process_table,
                    AbandonmentKeepReason::LandedDeclined,
                    AbandonedSessionCloseOutcome::LandedDeclined(reason),
                ));
            }
            // A memoised proof was replaced by a fresh search before the
            // operation claim was taken (see above); a close never rests on the memo.
            if proof.memoized {
                return Ok(keep_with(
                    process_table,
                    AbandonmentKeepReason::Changed,
                    AbandonedSessionCloseOutcome::Changed,
                ));
            }
            // Last look before the state transition: a commit or any index
            // write since the proof means the agent is still working here.
            #[cfg(test)]
            process_table.run_before_landed_close_for_test();
            let worktree = std::path::Path::new(&current.worktree_path);
            let close_look = format!("{}_close", lane.look_name());
            let (head_now, activity_now) = {
                let _span = crate::phase_telemetry::span("landed_close_head_and_activity");
                (
                    current_checkout_head(worktree).or_else(|| self.parked_head(&current)),
                    self.look_at_activity(&current, &close_look)
                        .ok()
                        .map(Option::unwrap_or_default),
                )
            };
            if head_now.as_deref() == Some(proof.head.as_str())
                && let Some(now) = activity_now.as_ref()
            {
                crate::worktree_status_activity::note_close_verdict(
                    &close_look,
                    &claimed_activity,
                    now,
                );
            }
            let activity_now = activity_now.map(|activity| activity.newest_ms());
            if head_now.as_deref() != Some(proof.head.as_str())
                || activity_now != Some(claimed_fs_activity)
            {
                return Ok(keep_with(
                    process_table,
                    AbandonmentKeepReason::LandedDeclined,
                    AbandonedSessionCloseOutcome::LandedDeclined(
                        LandedSessionDecline::MovedBeforeClose,
                    ),
                ));
            }
            // The pull requests are read again under the operation claim, last: a new pull
            // request, a reopened one or a later merge changes the evidence.
            if let Some((merges, _)) = merged_evidence.as_ref() {
                let reread = {
                    let _span = crate::phase_telemetry::span("landed_merged_pr_evidence_recheck");
                    self.merged_pull_request_evidence(&current)
                };
                match reread {
                    Ok((current_merges, _)) if current_merges == *merges => {}
                    Ok(_) => {
                        return Ok(keep_with(
                            process_table,
                            AbandonmentKeepReason::Changed,
                            AbandonedSessionCloseOutcome::Changed,
                        ));
                    }
                    Err(reason) => {
                        return Ok(keep_with(
                            process_table,
                            AbandonmentKeepReason::LandedDeclined,
                            AbandonedSessionCloseOutcome::LandedDeclined(reason),
                        ));
                    }
                }
            }
            // A file written since the proof is work too: the shared
            // classifier looks once more, after every other check.
            let Ok(policy) = crate::auto_cleanup::AutoCleanupPolicy::load(self.main_root()) else {
                return Ok(keep_with(
                    process_table,
                    AbandonmentKeepReason::LandedDeclined,
                    AbandonedSessionCloseOutcome::LandedDeclined(
                        LandedSessionDecline::PolicyUnavailable,
                    ),
                ));
            };
            let last_look = {
                let _span = crate::phase_telemetry::span("landed_close_last_look");
                let _git_deadline = session_deadline.map(crate::git::limit_git_until);
                if self.parked_head(&current).is_some() {
                    Ok(None)
                } else {
                    crate::auto_cleanup::uncommitted_reason(
                        worktree,
                        Some(current.branch.as_str()),
                        self.main_root(),
                        &policy,
                    )
                }
            };
            let changed = match last_look {
                Ok(None) => None,
                Ok(Some(_)) => Some(LandedSessionDecline::MovedBeforeClose),
                // A listing that failed or was stopped is no change by the
                // agent: it keeps the session under its own name.
                Err(_) => Some(stopped_listing_decline(
                    deadline,
                    session_deadline,
                    LandedSessionDecline::WorktreeUnavailable,
                )),
            };
            if let Some(reason) = changed {
                return Ok(keep_with(
                    process_table,
                    AbandonmentKeepReason::LandedDeclined,
                    AbandonedSessionCloseOutcome::LandedDeclined(reason),
                ));
            }
        }
        // The no-work conditions are read last, under the operation claim.
        if no_work_lane && let Some(reason) = self.no_work_decline(&current) {
            return Ok(keep_with(
                process_table,
                reason,
                AbandonedSessionCloseOutcome::NotDue,
            ));
        }
        // The work class is read again under the operation claim, last before
        // the close: a push, a merge or new uncommitted work since the first
        // look changes its window. The close then re-checks, under the
        // lifecycle claim, that the commit state it read has not moved.
        let stale_class = if lane == SessionCloseLane::Abandonment {
            match self.stale_class_gate(&current, activity_at, observed_at, process_table, true) {
                // The early-close rule first held here, on the second look,
                // after the process checks ran on the first look's verdict
                // (no rule held then): they may have exempted the holder's
                // working directory or skipped the open-file observation. An
                // early close needs those checks without the exemption, so
                // this look keeps the session; the next pass starts from the
                // rule holding and runs them in full.
                Ok(_) if process_table.early_safe_close() && !early_safe => {
                    crate::phase_telemetry::add(
                        "session_abandonment_early_rule_first_held_under_claims",
                        std::time::Duration::ZERO,
                    );
                    return Ok(keep_with(
                        process_table,
                        AbandonmentKeepReason::WorkClassNotDue,
                        AbandonedSessionCloseOutcome::NotDue,
                    ));
                }
                Ok(class) => Some(class),
                Err(kept) => return Ok(kept),
            }
        } else {
            None
        };
        // Committed work no remote holds, on a session idle past the rescue
        // age, is pushed to a rescue ref and read back before the close. A
        // rescue that does not complete keeps the session and backs off; a
        // session that is not a rescue case closes as it always did.
        let mut rescued_ref = None;
        if lane == SessionCloseLane::Abandonment
            && stale_class == Some(crate::stale_session_policy::StaleWorkClass::Unpushed)
            && !process_table.early_safe_close()
        {
            let rescue_ms = crate::stale_session_policy::StaleSessionPolicy::load(self.main_root())
                .map(|policy| policy.rescue_ms)
                .unwrap_or(0);
            match self.rescue_before_close(&current, idle_ms, rescue_ms, process_table, deadline) {
                crate::session_rescue::RescueDecision::NotApplicable => {}
                crate::session_rescue::RescueDecision::Rescued(rescued) => {
                    process_table.note_rescued_close();
                    rescued_ref = Some(rescued);
                }
                crate::session_rescue::RescueDecision::Keep { revisit_at_ms } => {
                    if let Some(at_ms) = revisit_at_ms {
                        process_table.note_not_due_before(at_ms);
                    }
                    return Ok(keep_with(
                        process_table,
                        AbandonmentKeepReason::WorkClassNotDue,
                        AbandonedSessionCloseOutcome::NotDue,
                    ));
                }
            }
        }
        let pid_alive = current.pid.map(crate::broker::session_pid_alive);
        let holder_evidence = if live_task_holder.is_some() {
            "lease_expired"
        } else if moved_on_to.is_some() {
            "moved_on"
        } else if holder.liveness == crate::session_holder::RecordedHolderLiveness::Gone {
            "gone"
        } else {
            "unbound"
        };
        let abandoned_payload = match (landed_proof.as_ref(), merged_evidence.as_ref()) {
            (Some(proof), merged) => {
                let merges = match merged {
                    Some((merges, _)) => merges.clone(),
                    None => crate::session_auto_close::PullRequestMerges::read(
                        self.store_ref(),
                        session_id,
                    )
                    .unwrap_or_default(),
                };
                crate::session_auto_close::landed_close_payload(
                    if merged.is_some() {
                        crate::session_auto_close::CLOSE_REASON_MERGED_PULL_REQUEST
                    } else {
                        crate::session_auto_close::CLOSE_REASON_LANDED
                    },
                    idle_ms,
                    abandon_after_ms,
                    pid_alive,
                    if live_task_holder.is_some() {
                        "clean_landing_and_expired_task_lease"
                    } else {
                        "clean_recorded_landing_and_gone_holder"
                    },
                    proof,
                    &merges,
                    holder_evidence,
                    moved_on_to,
                )
            }
            (None, _) => {
                // Evidence only: whether the closed session still holds
                // commits the default branch lacks. Closing deletes nothing
                // either way; automatic removal keeps such a checkout as
                // `not_contained` until the work lands or a person decides.
                let head = current_checkout_head(std::path::Path::new(&current.worktree_path));
                let unlanded_commits = head.as_deref().and_then(|head| {
                    let (_, upstream) = self.repo_handle().upstream_default()?;
                    self.repo_handle()
                        .is_ancestor_checked(head, &upstream)
                        .ok()
                        .map(|landed| !landed)
                });
                let payload = crate::session_auto_close::abandonment_close_payload(
                    &crate::events::session_abandoned_payload(idle_ms, abandon_after_ms, pid_alive),
                    crate::session_auto_close::PullRequestMerges::read(
                        self.store_ref(),
                        session_id,
                    )
                    .as_ref(),
                    head.as_deref(),
                    unlanded_commits,
                    holder_evidence,
                    moved_on_to,
                );
                if no_work_lane {
                    crate::session_auto_close::with_close_reason(
                        &payload,
                        crate::session_auto_close::CLOSE_REASON_INACTIVE_NO_WORK,
                    )
                } else if let Some(class) = stale_class {
                    let payload =
                        crate::session_auto_close::with_work_class(&payload, class.code());
                    let payload = match rescued_ref.as_ref() {
                        Some(rescued) => crate::session_auto_close::with_rescue_ref(
                            &payload,
                            &rescued.remote,
                            &rescued.reference,
                            &rescued.commit,
                        ),
                        None => payload,
                    };
                    if process_table.early_safe_close() {
                        crate::session_auto_close::with_early_close(&payload)
                    } else {
                        payload
                    }
                } else {
                    payload
                }
            }
        };
        let cleanup_request = {
            let _span = crate::phase_telemetry::span("session_close_cleanup_request");
            self.checkout_cleanup_request_policy(&current)
        };
        #[cfg(test)]
        AFTER_SECOND_LOOK.with(|hook| {
            if let Some(hook) = hook.borrow_mut().as_mut() {
                hook();
            }
        });
        // A maintenance pass must keep moving when another lifecycle operation
        // is active; status callers also leave the row open and retry later.
        let Some(lifecycle_claim) = self.try_claim_worktree_lifecycle("abandoned_close")? else {
            return Ok(keep_with(
                process_table,
                AbandonmentKeepReason::LifecycleBusy,
                AbandonedSessionCloseOutcome::LifecycleBusy,
            ));
        };
        let claimed = std::time::Instant::now();
        let claimed_span = crate::phase_telemetry::span("abandoned_close_claimed");
        // A `start --reuse` or an adoption that completed in the window
        // registers another live row at this path: the checkout is in use.
        match self
            .store_ref()
            .sessions_at_worktree_path(&current.worktree_path)
        {
            Ok(sessions)
                if sessions.iter().any(|other| {
                    other.id != session_id
                        && other.cleanup_state == crate::SessionCleanupState::Open
                        && !other.status.is_closed()
                }) =>
            {
                crate::phase_telemetry::add(
                    "abandoned_close_path_reused_before_close",
                    std::time::Duration::ZERO,
                );
                return Ok(keep_with(
                    process_table,
                    AbandonmentKeepReason::StartReserved,
                    AbandonedSessionCloseOutcome::OperationActive,
                ));
            }
            Ok(_) => {}
            Err(error) => return Err(error.into()),
        }
        // A running `broker start` (a `--reuse` of this checkout included)
        // reserves the path before it records anything.
        let start_reserved = {
            let _span = crate::phase_telemetry::span("session_close_start_reservation");
            crate::start_reservation::path_is_reserved(
                self.main_root(),
                std::path::Path::new(&current.worktree_path),
            )
        };
        if start_reserved {
            return Ok(keep_with(
                process_table,
                AbandonmentKeepReason::StartReserved,
                AbandonedSessionCloseOutcome::OperationActive,
            ));
        }
        // PID reuse can only make this conservative: any occupant keeps it.
        if current.pid.is_some_and(crate::broker::session_pid_alive) {
            return Ok(keep_with(
                process_table,
                AbandonmentKeepReason::SessionPidAlive,
                AbandonedSessionCloseOutcome::ActiveProcess,
            ));
        }
        // A commit, a reset, a checkout of another branch or a staged change
        // since the evidence above began moves the stamp.
        let stamp_now = abandonment_checkout_stamp(&current);
        if !stamp_now.complete() || !stamp_before.complete() {
            crate::phase_telemetry::add(
                "abandoned_close_checkout_stamp_unreadable",
                std::time::Duration::ZERO,
            );
            return Ok(keep_with(
                process_table,
                AbandonmentKeepReason::WorktreeActivityUnavailable,
                AbandonedSessionCloseOutcome::WorktreeActivityUnavailable,
            ));
        }
        if stamp_now != stamp_before {
            crate::phase_telemetry::add(
                "abandoned_close_checkout_moved_before_close",
                std::time::Duration::ZERO,
            );
            return Ok(keep_with(
                process_table,
                AbandonmentKeepReason::Changed,
                AbandonedSessionCloseOutcome::Changed,
            ));
        }
        // These re-checks are a few reads; on a disk so slow that they took
        // most of a foreground command's patience, the close waits.
        if claimed.elapsed() >= ABANDONED_CLOSE_CLAIM_BUDGET {
            crate::phase_telemetry::add("abandoned_close_claim_budget", std::time::Duration::ZERO);
            return Ok(keep_with(
                process_table,
                AbandonmentKeepReason::CloseClaimBudget,
                AbandonedSessionCloseOutcome::OperationEvidenceUnavailable,
            ));
        }
        #[cfg(test)]
        BEFORE_CLOSE_CAS.with(|hook| {
            if let Some(hook) = hook.borrow_mut().as_mut() {
                hook();
            }
        });
        let _close_span = crate::phase_telemetry::span("session_close_cas");
        let closed = self
            .store()
            .abandon_session_if_unchanged_with_cleanup_request(
                &current,
                holder.binding_event_id,
                &leases,
                observed_at,
                &abandoned_payload,
                cleanup_request.map(|request| request.grace_hours),
                cleanup_request.is_some_and(|request| request.compact_checkout),
            );
        drop(claimed_span);
        drop(lifecycle_claim);
        match closed {
            Ok(true) => {
                self.settle_dead_receipts_after_close(session_id);
                self.record_orphaned_operations_after_close(session_id);
                // The checkout is retired by the worker's retirement lane:
                // archived when needed, renamed into the trash, deleted.
                self.request_checkout_retirement_run();
                crate::phase_telemetry::add(
                    match holder_evidence {
                        "lease_expired" => "session_closed_holder_lease_expired",
                        "moved_on" => "session_closed_holder_moved_on",
                        "gone" => "session_closed_holder_gone",
                        _ => "session_closed_holder_unbound",
                    },
                    std::time::Duration::ZERO,
                );
                // Tell the agent, should it return, why and how to continue.
                // The close stands whether or not the note is written.
                crate::warn_unrecorded(
                    "leave an automatic-close note",
                    self.store()
                        .record_automation_note(
                            crate::session_auto_close::NOTE_SENDER,
                            session_id,
                            &crate::session_auto_close::close_note(
                                session_id,
                                &current.worktree_path,
                                &abandoned_payload,
                            ),
                            Some(crate::session_auto_close::NOTE_FINGERPRINT),
                        )
                        .map(|_| ()),
                );
                Ok(AbandonedSessionCloseOutcome::Closed)
            }
            Ok(false) => Ok(keep_with(
                process_table,
                AbandonmentKeepReason::Changed,
                AbandonedSessionCloseOutcome::Changed,
            )),
            Err(BrokerError::SessionRetirementDatabaseBusy) => Ok(keep_with(
                process_table,
                AbandonmentKeepReason::DatabaseBusy,
                AbandonedSessionCloseOutcome::DatabaseBusy,
            )),
            Err(error) => Err(error.into()),
        }
    }
}
