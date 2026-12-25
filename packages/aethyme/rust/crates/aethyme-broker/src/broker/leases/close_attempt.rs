//! The shared gate and steps of one close attempt.

use super::*;

impl Broker {
    /// The abandonment window's per-class gate (`[cleanup]
    /// stale_*_close_after_hours`): the session's class when it may close,
    /// otherwise the keep. A class that holds work closes only after a
    /// closing-soon note left since its last activity has stood for the
    /// notice period; the note is left under the claims, once the holder is
    /// known not to be live (the first look, `under_claims` false, lets such
    /// a session through to those checks), and a note that cannot be written
    /// keeps the session without advancing. An unread note older than the
    /// latest activity is acknowledged and replaced. Every judgement is
    /// remembered for `broker status`.
    pub(super) fn stale_class_gate(
        &mut self,
        session: &Session,
        activity_ms: i64,
        now_ms: i64,
        process_table: &crate::session_holder::RecordedHolderProcessTable,
        under_claims: bool,
    ) -> Result<crate::stale_session_policy::StaleWorkClass, AbandonedSessionCloseOutcome> {
        use crate::stale_session_policy as stale;
        let unavailable = || {
            keep_with(
                process_table,
                AbandonmentKeepReason::PolicyUnavailable,
                AbandonedSessionCloseOutcome::OperationEvidenceUnavailable,
            )
        };
        let Ok(policy) = stale::StaleSessionPolicy::load(self.main_root()) else {
            return Err(unavailable());
        };
        let Ok(latest_note) = stale::latest_closing_soon_note(self.store_ref(), session.id) else {
            return Err(unavailable());
        };
        // The look under both claims decides the close: its working-tree
        // answer is taken now, never remembered (an unstaged edit or a new
        // untracked file does not change the index the memory is keyed by).
        let (class, examined) = self.stale_work_class_examined(
            session,
            if under_claims {
                stale::TreeCheck::Fresh
            } else {
                stale::TreeCheck::MayRemember
            },
        );
        if !examined {
            // Not examined is not uncommitted work: nothing is remembered,
            // no closing-soon note is left, and the next pass asks again.
            return Err(keep_with(
                process_table,
                AbandonmentKeepReason::WorkingTreeNotExamined,
                AbandonedSessionCloseOutcome::NotDue,
            ));
        }
        let activity_ms = activity_ms.max(session.created_at);
        let not_due = |revisit_at_ms: Option<i64>| {
            if let Some(revisit_at_ms) = revisit_at_ms {
                process_table.note_not_due_before(revisit_at_ms);
            }
            keep_with(
                process_table,
                AbandonmentKeepReason::WorkClassNotDue,
                AbandonedSessionCloseOutcome::NotDue,
            )
        };
        let verdict = policy.judge(
            class,
            activity_ms,
            now_ms,
            latest_note.map(|(noted_at, _)| noted_at),
        );
        let due_at_ms = match verdict {
            stale::StaleClassVerdict::Due { due_at_ms }
            | stale::StaleClassVerdict::NotDue { due_at_ms, .. }
            | stale::StaleClassVerdict::NeedsNotice { due_at_ms } => due_at_ms,
        };
        stale::remember_class(
            self.store(),
            session.id,
            stale::ClassRecord { class, due_at_ms },
        );
        // Before the class window, the session may still close now when
        // nothing on it can be lost: evaluated afresh on every look, and the
        // look under both claims is the one right before the close. A
        // session that fails keeps today's path below (closing-soon note,
        // then the archive-verified close at the class window).
        let class_window_reached = matches!(verdict, stale::StaleClassVerdict::Due { .. });
        process_table.note_early_safe_close(false);
        if !class_window_reached && process_table.process_listing_denied() {
            // A pass refused the process listing closes nothing: the early
            // close below also needs a complete listing, so its Git checks
            // (a status of the checkout, a remote ask) would only be thrown
            // away. The session is deferred, with no not-due memory and no
            // notice, for a pass that can list processes to judge.
            crate::phase_telemetry::add(
                "abandonment_safety_skipped_process_table_denied",
                std::time::Duration::ZERO,
            );
            let notice_ahead = matches!(verdict, stale::StaleClassVerdict::NeedsNotice { .. });
            if under_claims || !notice_ahead {
                return Err(keep_with(
                    process_table,
                    AbandonmentKeepReason::HolderProcessTableDenied,
                    AbandonedSessionCloseOutcome::HolderUnavailable,
                ));
            }
        } else if !class_window_reached {
            match self.abandonment_safety_check(session) {
                Ok(()) => {
                    process_table.note_early_safe_close(true);
                    return Ok(class);
                }
                Err(reason) => {
                    crate::phase_telemetry::add(reason.telemetry_name(), std::time::Duration::ZERO);
                }
            }
        }
        match verdict {
            stale::StaleClassVerdict::Due { .. } => Ok(class),
            stale::StaleClassVerdict::NotDue { revisit_at_ms, .. } => {
                Err(not_due(Some(revisit_at_ms)))
            }
            stale::StaleClassVerdict::NeedsNotice { .. } if !under_claims => Ok(class),
            stale::StaleClassVerdict::NeedsNotice { due_at_ms } => {
                // An unread note left before the latest activity is stale:
                // acknowledged, so the new note is written, not deduplicated.
                if let Some((noted_at, Some(note_id))) = latest_note
                    && noted_at < activity_ms
                    && self.store().acknowledge_automation_note(note_id).is_err()
                {
                    crate::phase_telemetry::add(
                        "stale_closing_soon_note_failed",
                        std::time::Duration::ZERO,
                    );
                    return Err(not_due(None));
                }
                let written = if stale::closing_soon_note_write_fails_for_test() {
                    None
                } else {
                    self.store()
                        .record_automation_note(
                            crate::session_auto_close::NOTE_SENDER,
                            session.id,
                            &stale::closing_soon_note(session.id, class, due_at_ms, now_ms),
                            Some(stale::CLOSING_SOON_NOTE_FINGERPRINT),
                        )
                        .ok()
                };
                let Some((note, _)) = written else {
                    // No note, no close: the next pass tries again.
                    crate::phase_telemetry::add(
                        "stale_closing_soon_note_failed",
                        std::time::Duration::ZERO,
                    );
                    return Err(not_due(None));
                };
                crate::phase_telemetry::add("stale_closing_soon_noted", std::time::Duration::ZERO);
                Err(not_due(Some(
                    due_at_ms.max(note.created_at.saturating_add(policy.notice_ms)),
                )))
            }
        }
    }

    /// [`Self::judge_session_close`], recording how a judgement whose first
    /// activity look timed out ended.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn try_close_session_inner(
        &mut self,
        session_id: i64,
        decision_now_ms: i64,
        abandon_after_ms: i64,
        process_table: &mut crate::session_holder::RecordedHolderProcessTable,
        allow_process_snapshot: bool,
        deadline: Option<std::time::Instant>,
        lane: SessionCloseLane,
    ) -> Result<AbandonedSessionCloseOutcome, BrokerOpError> {
        process_table.note_first_look_timed_out(false);
        process_table.note_probe_put_off(false);
        let outcome = self.judge_session_close(
            session_id,
            decision_now_ms,
            abandon_after_ms,
            process_table,
            allow_process_snapshot,
            deadline,
            lane,
        )?;
        if process_table.probe_put_off()
            && let Some(declined) = LandedSessionDecline::from_outcome(outcome)
        {
            crate::worktree_status_activity::note_look_avoided(
                &format!("{}_first", lane.look_name()),
                declined.code(),
            );
        }
        if process_table.first_look_timed_out() {
            let kept = process_table
                .keep_reason()
                .unwrap_or(AbandonmentKeepReason::Unrecorded);
            let ended = match (lane, LandedSessionDecline::from_outcome(outcome)) {
                (_, None) => "closed",
                (SessionCloseLane::Abandonment, Some(_)) => kept.telemetry_name(),
                (SessionCloseLane::NoWork, Some(_)) => kept.no_work_telemetry_name(),
                (_, Some(declined)) => declined.telemetry_name(),
            };
            crate::phase_telemetry::add_keyed(
                "worktree_activity_after_first_look_timed_out",
                &format!("{}.{ended}", lane.look_name()),
                std::time::Duration::ZERO,
            );
        }
        Ok(outcome)
    }
}
