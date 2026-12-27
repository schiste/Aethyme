//! Storing the state and its generation.

use super::*;

impl Broker {
    pub(in super::super) fn store_session_retirement_state(
        &mut self,
        expected: Option<&str>,
        state: &SessionRetirementRequestState,
    ) -> Result<bool, BrokerOpError> {
        let encoded = serde_json::to_string(state).map_err(|error| {
            crate::BrokerError::InvalidSessionRetirementState(format!(
                "could not encode versioned state: {error}"
            ))
        })?;
        self.store()
            .meta_compare_and_set_for_session_retirement(
                SESSION_RETIREMENT_STATE_KEY,
                expected,
                &encoded,
            )
            .map_err(Into::into)
    }

    pub(in super::super) fn next_session_retirement_generation(
        state: &SessionRetirementRequestState,
    ) -> Result<i64, BrokerOpError> {
        let requested = state.requested_generation.checked_add(1).ok_or_else(|| {
            crate::BrokerError::InvalidSessionRetirementState("request generation overflow".into())
        })?;
        let completed = state.completed_generation.checked_add(1).ok_or_else(|| {
            crate::BrokerError::InvalidSessionRetirementState(
                "completion generation overflow".into(),
            )
        })?;
        Ok(now_ms().max(requested).max(completed).max(1))
    }

    pub(in super::super) fn session_retirement_request_state(
        &mut self,
    ) -> Result<(i64, i64), BrokerOpError> {
        let (_, state) = self.load_session_retirement_state()?;
        Ok((state.requested_generation, state.completed_generation))
    }

    pub(in super::super) fn session_retirement_recovery_state(
        &mut self,
    ) -> Result<Option<bool>, BrokerOpError> {
        match self.session_retirement_request_state() {
            Ok((requested, completed)) => Ok(Some(requested > completed)),
            Err(error) if Self::is_session_retirement_state_unavailable(&error) => {
                self.note_session_retirement_state_unavailable(&error);
                Ok(None)
            }
            Err(error) => Err(error),
        }
    }
}
