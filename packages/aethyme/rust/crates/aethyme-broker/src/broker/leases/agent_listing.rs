//! Listing sessions and their agent views.

use super::*;

impl Broker {
    /// Live sessions with liveness derived from what the broker can
    /// actually observe: store activity, worktree git metadata mtimes,
    /// and PID liveness for spawned sessions. Reconciles dead spawned
    /// processes to `exited` in the store as a side effect.
    pub fn agents(&mut self, now_ms: i64) -> Result<Vec<AgentView>, BrokerOpError> {
        self.agents_where(now_ms, |_| true)
    }

    /// [`Broker::agents`] for only the live sessions `keep` accepts.
    ///
    /// Each view is derived exactly as `agents` derives it, side effects
    /// included, so a caller that needs a few sessions' liveness gets the same
    /// answer for them without paying for, or reconciling, every other one.
    /// Each session left out is counted as `agents_view_sessions_skipped`.
    pub(crate) fn agents_where(
        &mut self,
        now_ms: i64,
        keep: impl Fn(&Session) -> bool,
    ) -> Result<Vec<AgentView>, BrokerOpError> {
        let _span = crate::phase_telemetry::span("agents_view");
        let mut sessions = self.store.live_sessions()?;
        sessions.retain(|session| {
            let kept = keep(session);
            if !kept {
                crate::phase_telemetry::add(
                    "agents_view_sessions_skipped",
                    std::time::Duration::ZERO,
                );
            }
            kept
        });
        let abandon_after_ms = self.abandonment_window_ms();
        let mut views = Vec::with_capacity(sessions.len());
        let mut holder_process_table = crate::session_holder::RecordedHolderProcessTable::default();
        let retirement_candidates = sessions
            .iter()
            .filter(|session| {
                !session.status.is_closed()
                    && crate::decide_abandonment(
                        &SessionActivity {
                            session_id: session.id,
                            last_activity_at: session.last_activity_at,
                            created_at: session.created_at,
                            agent_alive: None,
                            closed: false,
                        },
                        now_ms,
                        abandon_after_ms,
                    )
                    .is_abandoned()
            })
            .map(|session| session.id)
            .collect::<Vec<_>>();
        // Sessions past the shorter no-work window by their row, not yet past
        // the full one: judged by the no-work lane only. No not-due memo
        // applies to them, so a session that can qualify at that age is
        // judged at that age.
        let no_work_after_ms = self.no_work_window_ms();
        let no_work_candidates = sessions
            .iter()
            .filter(|session| {
                no_work_after_ms > 0
                    && !session.status.is_closed()
                    && !retirement_candidates.contains(&session.id)
                    && crate::decide_abandonment(
                        &SessionActivity {
                            session_id: session.id,
                            last_activity_at: session.last_activity_at,
                            created_at: session.created_at,
                            agent_alive: None,
                            closed: false,
                        },
                        now_ms,
                        no_work_after_ms,
                    )
                    .is_abandoned()
            })
            .map(|session| session.id)
            .collect::<std::collections::HashSet<_>>();
        // A foreground command only records that sessions are due and queues
        // the shared detached worker: judging them here meant a nonblocking
        // lifecycle claim such a command lost on every busy repository, and a
        // sandboxed caller's refused process listing read as a keep.
        let judge_inline = crate::file_lock::inline_session_retirement_allowed();
        let mut due_deferred = 0_usize;
        if judge_inline {
            let primed = retirement_candidates
                .iter()
                .copied()
                .chain(no_work_candidates.iter().copied())
                .collect::<Vec<_>>();
            holder_process_table.prime(self.store_ref(), &primed, None);
        }
        // Only a session past the window by its row can be closed here (the
        // close path keeps any session whose row or checkout activity is
        // newer), and one the retirement memo knows is not due yet would be
        // kept again: neither is judged. Reading the memo writes nothing.
        let due_by_row = retirement_candidates
            .iter()
            .copied()
            .collect::<std::collections::HashSet<_>>();
        let not_due_memo = crate::auto_cleanup::NotDueMemo::load(self, abandon_after_ms, now_ms);
        let enqueue_closed_checkout_cleanup = crate::load_retention_policy(&self.main_root)
            .is_ok_and(|policy| policy.auto_cleanup_worktrees_on_finish)
            && crate::AutoCleanupPolicy::load(&self.main_root)
                .is_ok_and(|policy| policy.auto_remove);
        for session in sessions {
            let fs_activity = worktree_activity_ms(&self.main_root, &session);
            let activity_at = fs_activity.unwrap_or(0).max(session.last_activity_at);

            let pid_alive = session.pid.map(session_pid_alive);
            let mut derived_status = session.status;
            if matches!(
                session.status,
                SessionStatus::Active | SessionStatus::Idle | SessionStatus::Stale
            ) {
                if pid_alive == Some(false) {
                    // The broker spawned it and it is gone: record the exit.
                    self.store
                        .set_session_status(session.id, SessionStatus::Exited, None)?;
                    derived_status = SessionStatus::Exited;
                } else {
                    let age = now_ms.saturating_sub(activity_at);
                    derived_status = if age > STALE_AFTER_MS {
                        SessionStatus::Stale
                    } else if age > IDLE_AFTER_MS {
                        SessionStatus::Idle
                    } else {
                        SessionStatus::Active
                    };
                    // Persist liveness *transitions* so they land in the
                    // event timeline exactly once (session.stale is the
                    // "stale worktree detected" signal from issue #24).
                    if derived_status != session.status {
                        self.store
                            .set_session_status(session.id, derived_status, None)?;
                    }
                }
            }
            // Staleness above is only a label: `stale` is still a live status,
            // so a stale session keeps pinning its worktree and its branch
            // forever. Abandonment is the terminal transition that label never
            // had (#176). Closing here does not delete anything -- it makes the
            // worktree a cleanup *candidate*, which `cleanup_item` then judges
            // on its own merits. Candidacy is granted; eligibility is earned.
            let judge =
                due_by_row.contains(&session.id) && !not_due_memo.not_due(session.id, now_ms);
            if !derived_status.is_closed() && !judge {
                crate::phase_telemetry::add(
                    "agents_view_abandonment_not_due",
                    std::time::Duration::ZERO,
                );
            }
            if !judge_inline
                && !derived_status.is_closed()
                && (judge || no_work_candidates.contains(&session.id))
            {
                due_deferred += 1;
                crate::phase_telemetry::add(
                    "agents_view_abandonment_due_deferred",
                    std::time::Duration::ZERO,
                );
            }
            let abandoned_now = judge_inline
                && !derived_status.is_closed()
                && judge
                && matches!(
                    self.try_close_abandoned_session(
                        session.id,
                        now_ms,
                        abandon_after_ms,
                        &mut holder_process_table,
                        true,
                        None,
                    )?,
                    AbandonedSessionCloseOutcome::Closed
                );
            let abandoned_now = abandoned_now
                || (judge_inline
                    && !derived_status.is_closed()
                    && no_work_candidates.contains(&session.id)
                    && matches!(
                        self.try_close_no_work_session(
                            session.id,
                            now_ms,
                            no_work_after_ms,
                            &mut holder_process_table,
                            true,
                            None,
                        )?,
                        AbandonedSessionCloseOutcome::Closed
                    ));
            if abandoned_now {
                derived_status = SessionStatus::Closed;
                if enqueue_closed_checkout_cleanup
                    && session.origin == crate::SessionOrigin::Spawned
                {
                    crate::warn_unrecorded(
                        "wake post-close checkout cleanup",
                        self.request_checkout_cleanup_after_close(session.id)
                            .map(|_| ()),
                    );
                }
            }
            views.push(AgentView {
                session,
                activity_at,
                derived_status,
                pid_alive,
            });
        }
        if due_deferred > 0 {
            self.request_session_retirement_for_due_sessions();
        }
        Ok(views)
    }

    /// Derive current liveness without persisting status transitions. This is
    /// deliberately allowed to inspect PIDs and worktree metadata, but never
    /// changes a session row or appends an event.
    pub fn agents_snapshot(&self, now_ms: i64) -> Result<Vec<AgentView>, BrokerOpError> {
        self.agent_views(self.store.live_sessions()?, now_ms)
    }

    pub(in super::super) fn agent_views(
        &self,
        sessions: Vec<Session>,
        now_ms: i64,
    ) -> Result<Vec<AgentView>, BrokerOpError> {
        let mut views = Vec::with_capacity(sessions.len());
        for session in sessions {
            let fs_activity = worktree_activity_ms(&self.main_root, &session);
            let activity_at = fs_activity.unwrap_or(0).max(session.last_activity_at);
            let pid_alive = session.pid.map(session_pid_alive);
            let mut derived_status = session.status;
            if matches!(
                session.status,
                SessionStatus::Active | SessionStatus::Idle | SessionStatus::Stale
            ) {
                derived_status = if pid_alive == Some(false) {
                    SessionStatus::Exited
                } else {
                    let age = now_ms.saturating_sub(activity_at);
                    if age > STALE_AFTER_MS {
                        SessionStatus::Stale
                    } else if age > IDLE_AFTER_MS {
                        SessionStatus::Idle
                    } else {
                        SessionStatus::Active
                    }
                };
            }
            views.push(AgentView {
                session,
                activity_at,
                derived_status,
                pid_alive,
            });
        }
        Ok(views)
    }
}
