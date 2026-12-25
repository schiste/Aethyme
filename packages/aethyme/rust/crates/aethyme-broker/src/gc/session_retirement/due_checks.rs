//! Whether retirement is requested and due.

use super::*;

impl Broker {
    pub(in super::super) fn session_retirement_recovery_requested(
        &mut self,
    ) -> Result<bool, BrokerOpError> {
        Ok(self.session_retirement_recovery_state()?.unwrap_or(false))
    }

    pub(in super::super) fn session_retirement_due_generation(
        &mut self,
        now: i64,
    ) -> Result<Option<i64>, BrokerOpError> {
        match self.load_session_retirement_state() {
            Ok((_, state))
                if state.requested_generation > state.completed_generation
                    && state.retry_after_ms <= now =>
            {
                Ok(Some(state.requested_generation))
            }
            Ok(_) => Ok(None),
            Err(error) if Self::is_session_retirement_state_unavailable(&error) => {
                self.note_session_retirement_state_unavailable(&error);
                Ok(None)
            }
            Err(error) => Err(error),
        }
    }
}
