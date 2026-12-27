//! Whether a session's commits are safe enough for it to be closed.

use super::*;

impl Broker {
    /// Decide and, for a candidate, perform the rescue of `session` before
    /// the abandonment window closes it. Called under the per-session operation
    /// claim (the lifecycle claim is taken later, for the close), after the
    /// work class read `unpushed` and every other check passed.
    pub(crate) fn rescue_before_close(
        &mut self,
        session: &Session,
        idle_ms: i64,
        rescue_ms: i64,
        process_table: &crate::session_holder::RecordedHolderProcessTable,
        deadline: Option<Instant>,
    ) -> RescueDecision {
        if rescue_ms <= 0 {
            return RescueDecision::NotApplicable;
        }
        if idle_ms < rescue_ms {
            crate::phase_telemetry::add("session_rescue_skipped_young", Duration::ZERO);
            return RescueDecision::NotApplicable;
        }
        // Nothing to rescue to: the unpushed lane has no meaning without a
        // remote, and the close keeps its path.
        if self.repo_handle().remotes().unwrap_or_default().is_empty() {
            crate::phase_telemetry::add("session_rescue_skipped_no_remote", Duration::ZERO);
            return RescueDecision::NotApplicable;
        }
        let commit = match self.rescue_assessment(session) {
            crate::abandonment_safety::RescueAssessment::Commit(commit) => commit,
            crate::abandonment_safety::RescueAssessment::NothingToRescue => {
                return RescueDecision::NotApplicable;
            }
            crate::abandonment_safety::RescueAssessment::Uncommitted => {
                crate::phase_telemetry::add("session_rescue_skipped_uncommitted", Duration::ZERO);
                return RescueDecision::NotApplicable;
            }
            crate::abandonment_safety::RescueAssessment::MultipleTips => {
                crate::phase_telemetry::add("session_rescue_skipped_multiple_tips", Duration::ZERO);
                return RescueDecision::NotApplicable;
            }
            crate::abandonment_safety::RescueAssessment::NotExamined => {
                crate::phase_telemetry::add("session_rescue_skipped_not_examined", Duration::ZERO);
                return RescueDecision::NotApplicable;
            }
        };
        let now = crate::clock::epoch_ms();
        if let Some(until) = self.rescue_backoff_until(session.id)
            && until > now
        {
            crate::phase_telemetry::add("session_rescue_backoff_held", Duration::ZERO);
            return RescueDecision::Keep {
                revisit_at_ms: Some(until),
            };
        }
        if process_table.rescues_started() >= MAX_RESCUES_PER_PASS {
            crate::phase_telemetry::add("session_rescue_deferred_pass_limit", Duration::ZERO);
            return RescueDecision::Keep {
                revisit_at_ms: None,
            };
        }
        let wait_secs = match deadline {
            Some(deadline) => {
                let left = deadline.saturating_duration_since(Instant::now());
                if left < min_time_left() {
                    crate::phase_telemetry::add("session_rescue_deferred_deadline", Duration::ZERO);
                    return RescueDecision::Keep {
                        revisit_at_ms: None,
                    };
                }
                left.as_secs().min(PUSH_WAIT_MAX_SECS)
            }
            None => PUSH_WAIT_MAX_SECS,
        };
        process_table.note_rescue_started();
        match self.push_and_verify_rescue(session, &commit, wait_secs) {
            Ok(rescued) => {
                crate::phase_telemetry::add("session_rescue_verified", Duration::ZERO);
                self.clear_rescue_backoff(session.id);
                RescueDecision::Rescued(rescued)
            }
            Err(failure) => {
                crate::phase_telemetry::add(failure.counter(), Duration::ZERO);
                let until = self.record_rescue_failure(session.id, failure, now);
                RescueDecision::Keep {
                    revisit_at_ms: Some(until),
                }
            }
        }
    }
}
