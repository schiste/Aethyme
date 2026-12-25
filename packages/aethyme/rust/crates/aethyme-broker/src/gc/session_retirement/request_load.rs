//! Loading the retirement request state.

use super::*;

impl Broker {
    pub(in super::super) fn is_session_retirement_state_unavailable(error: &BrokerOpError) -> bool {
        matches!(
            error,
            BrokerOpError::Store(
                crate::BrokerError::SessionRetirementDatabaseBusy
                    | crate::BrokerError::InvalidSessionRetirementState(_)
            )
        )
    }

    pub(in super::super) fn note_invalid_session_retirement_state(
        &mut self,
        error: &BrokerOpError,
    ) {
        if matches!(
            error,
            BrokerOpError::Store(crate::BrokerError::InvalidSessionRetirementState(_))
        ) {
            match self
                .store()
                .meta_get_for_session_retirement(ARTIFACT_SWEEP_WORKER_STATUS_KEY)
            {
                Ok(current) if current.as_deref() == Some("session_retirement_state_invalid") => {}
                Ok(current) => crate::warn_unrecorded(
                    "record invalid session-retirement state",
                    self.store()
                        .meta_compare_and_set_for_session_retirement(
                            ARTIFACT_SWEEP_WORKER_STATUS_KEY,
                            current.as_deref(),
                            "session_retirement_state_invalid",
                        )
                        .map(|_| ()),
                ),
                Err(crate::BrokerError::SessionRetirementDatabaseBusy) => {}
                Err(error) => crate::warn_unrecorded(
                    "record invalid session-retirement state",
                    Err::<(), _>(error),
                ),
            }
        }
    }

    pub(in super::super) fn note_session_retirement_state_unavailable(
        &mut self,
        error: &BrokerOpError,
    ) {
        match error {
            BrokerOpError::Store(crate::BrokerError::SessionRetirementDatabaseBusy) => {
                crate::warn_unrecorded(
                    "read or update durable session-retirement state",
                    Err::<(), _>(crate::BrokerError::SessionRetirementDatabaseBusy),
                );
            }
            BrokerOpError::Store(crate::BrokerError::InvalidSessionRetirementState(_)) => {
                self.note_invalid_session_retirement_state(error);
                // Keep the diagnostic stable and avoid echoing persisted bytes.
                crate::warn_unrecorded(
                    "read durable session-retirement state",
                    Err::<(), _>("invalid versioned state"),
                );
            }
            _ => {}
        }
    }

    pub(in super::super) fn load_session_retirement_state(
        &mut self,
    ) -> Result<(Option<String>, SessionRetirementRequestState), BrokerOpError> {
        let raw = self
            .store()
            .meta_get_for_session_retirement(SESSION_RETIREMENT_STATE_KEY)?;
        let Some(encoded) = raw.as_deref() else {
            return Ok((raw, SessionRetirementRequestState::default()));
        };
        let state =
            serde_json::from_str::<SessionRetirementRequestState>(encoded).map_err(|error| {
                crate::BrokerError::InvalidSessionRetirementState(format!(
                    "malformed versioned state: {error}"
                ))
            })?;
        if state.version != SESSION_RETIREMENT_STATE_VERSION
            || state.requested_generation < 0
            || state.completed_generation < 0
            || state.completed_generation > state.requested_generation
            || state.retry_after_ms < 0
        {
            return Err(crate::BrokerError::InvalidSessionRetirementState(
                "unsupported or inconsistent versioned state".into(),
            )
            .into());
        }
        Ok((raw, state))
    }
}
