//! Persisting, completing and deferring a request.

use super::*;

impl Broker {
    pub(in super::super) fn persist_session_retirement_request(
        &mut self,
        report: &crate::AutoCleanupReport,
    ) -> Result<(), BrokerOpError> {
        if report.retirement_deferred_reasons.is_empty() {
            return Ok(());
        }
        for _ in 0..SESSION_RETIREMENT_STATE_CAS_ATTEMPTS {
            let (raw, mut state) = match self.load_session_retirement_state() {
                Ok(value) => value,
                Err(error) if Self::is_session_retirement_state_unavailable(&error) => {
                    self.note_session_retirement_state_unavailable(&error);
                    return Ok(());
                }
                Err(error) => return Err(error),
            };
            if state.requested_generation > state.completed_generation
                || state.retry_after_ms > now_ms()
            {
                return Ok(());
            }
            state.requested_generation = Self::next_session_retirement_generation(&state)?;
            state.retry_after_ms = 0;
            match self.store_session_retirement_state(raw.as_deref(), &state) {
                Ok(true) => return Ok(()),
                Ok(false) => {}
                Err(error) if Self::is_session_retirement_state_unavailable(&error) => {
                    self.note_session_retirement_state_unavailable(&error);
                    return Ok(());
                }
                Err(error) => return Err(error),
            }
        }
        crate::warn_unrecorded(
            "persist deferred session-retirement request",
            Err::<(), _>("compare-and-set contention"),
        );
        Ok(())
    }

    /// Complete only the generation whose retirement pass still owns GcLock.
    /// The request, completion and retry deadline share one CAS state row, so
    /// completion can advance only while the captured request is still current.
    pub(in super::super) fn complete_session_retirement_request(
        &mut self,
        request_generation: i64,
    ) -> Result<(), BrokerOpError> {
        for _ in 0..SESSION_RETIREMENT_STATE_CAS_ATTEMPTS {
            let (raw, mut state) = self.load_session_retirement_state()?;
            if state.requested_generation != request_generation
                || state.requested_generation <= state.completed_generation
            {
                return Ok(());
            }
            state.completed_generation = request_generation;
            state.retry_after_ms = now_ms().saturating_add(SESSION_RETIREMENT_WORKER_RETRY_MS);
            if self.store_session_retirement_state(raw.as_deref(), &state)? {
                return Ok(());
            }
        }
        Err(crate::BrokerError::SessionRetirementDatabaseBusy.into())
    }

    pub(in super::super) fn defer_session_retirement_request(
        &mut self,
        request_generation: i64,
        reason: &str,
    ) -> Result<(), BrokerOpError> {
        self.defer_session_retirement_request_for(
            request_generation,
            reason,
            SESSION_RETIREMENT_WORKER_RETRY_MS,
        )
    }

    /// [`Self::defer_session_retirement_request`] with its own retry: a
    /// busy host deleter slot retries after a minute, not ten.
    pub(in super::super) fn defer_session_retirement_request_for(
        &mut self,
        request_generation: i64,
        reason: &str,
        retry_ms: i64,
    ) -> Result<(), BrokerOpError> {
        for _ in 0..SESSION_RETIREMENT_STATE_CAS_ATTEMPTS {
            let (raw, mut state) = self.load_session_retirement_state()?;
            if state.requested_generation != request_generation
                || state.requested_generation <= state.completed_generation
            {
                return Ok(());
            }
            state.retry_after_ms = now_ms().saturating_add(retry_ms);
            if self.store_session_retirement_state(raw.as_deref(), &state)? {
                return self.write_artifact_sweep_worker_status(reason);
            }
        }
        Err(crate::BrokerError::SessionRetirementDatabaseBusy.into())
    }
}
