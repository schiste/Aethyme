//! Requesting retirement.

use super::*;

impl Broker {
    /// The detached worker's own retirement request: queued (one CAS row
    /// update, as a foreground pass queues it) when the abandonment window is
    /// enabled, nothing is pending and the pause after the last completed
    /// lap is over. Best effort: an unreadable policy or a busy state row
    /// leaves the run's other lanes untouched. Counted as
    /// `artifact_worker_retirement_requested` when this run queued it.
    pub(in super::super) fn request_worker_session_retirement(&mut self) {
        let Ok(policy) = load_retention_policy(self.main_root()) else {
            return;
        };
        let pending_before = matches!(
            self.session_retirement_request_state(),
            Ok((requested, completed)) if requested > completed
        );
        match self.request_session_retirement_if_due(&policy, ArtifactSweepScope::Drain) {
            Ok(Some(_)) if !pending_before => {
                crate::phase_telemetry::add("artifact_worker_retirement_requested", Duration::ZERO);
            }
            Ok(_) => {}
            Err(error) => crate::warn_unrecorded(
                "queue the worker's session-retirement request",
                Err::<(), _>(error),
            ),
        }
    }

    /// A foreground `agents` view found stale sessions due for retirement and
    /// left them to the shared detached worker: queue its request (one CAS
    /// row update; nothing waits). Best effort, counted as
    /// `agents_view_retirement_requested` when this call queued it.
    pub(crate) fn request_session_retirement_for_due_sessions(&mut self) {
        let Ok(policy) = load_retention_policy(self.main_root()) else {
            return;
        };
        let pending_before = matches!(
            self.session_retirement_request_state(),
            Ok((requested, completed)) if requested > completed
        );
        match self.request_session_retirement_if_due(&policy, ArtifactSweepScope::Inline) {
            Ok(Some(_)) if !pending_before => {
                crate::phase_telemetry::add("agents_view_retirement_requested", Duration::ZERO);
            }
            Ok(_) => {}
            Err(error) => crate::warn_unrecorded(
                "queue a session-retirement request for due sessions",
                Err::<(), _>(error),
            ),
        }
    }

    pub(in super::super) fn request_session_retirement_if_due(
        &mut self,
        policy: &RetentionPolicy,
        scope: ArtifactSweepScope,
    ) -> Result<Option<i64>, BrokerOpError> {
        if !scope_runs_checkout_cleanup(scope) || policy.session_abandoned_after_hours == 0 {
            return Ok(None);
        }
        for _ in 0..SESSION_RETIREMENT_STATE_CAS_ATTEMPTS {
            let (raw, mut state) = match self.load_session_retirement_state() {
                Ok(value) => value,
                Err(error) if Self::is_session_retirement_state_unavailable(&error) => {
                    self.note_session_retirement_state_unavailable(&error);
                    return Ok(None);
                }
                Err(error) => return Err(error),
            };
            if state.requested_generation > state.completed_generation {
                return Ok(Some(state.requested_generation));
            }
            if state.retry_after_ms > now_ms() {
                return Ok(None);
            }
            let generation = Self::next_session_retirement_generation(&state)?;
            state.requested_generation = generation;
            state.retry_after_ms = 0;
            match self.store_session_retirement_state(raw.as_deref(), &state) {
                Ok(true) => return Ok(Some(generation)),
                Ok(false) => {}
                Err(error) if Self::is_session_retirement_state_unavailable(&error) => {
                    self.note_session_retirement_state_unavailable(&error);
                    return Ok(None);
                }
                Err(error) => return Err(error),
            }
        }
        crate::warn_unrecorded(
            "enqueue durable session-retirement request",
            Err::<(), _>("compare-and-set contention"),
        );
        Ok(None)
    }
}
