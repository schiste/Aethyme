//! Isolating the loop and deferring it.

use super::*;

impl Broker {
    pub(in super::super) fn run_session_retirement_recovery_worker_loop_isolated(
        &mut self,
        request_generation: i64,
        max_passes: Option<usize>,
        max_duration: Option<Duration>,
    ) -> Result<(), BrokerOpError> {
        match self.run_session_retirement_recovery_worker_loop(
            request_generation,
            max_passes,
            max_duration,
        ) {
            Ok(()) => Ok(()),
            Err(error) if Self::is_session_retirement_state_unavailable(&error) => {
                self.note_session_retirement_state_unavailable(&error);
                Ok(())
            }
            Err(error) => Err(error),
        }
    }

    pub(in super::super) fn defer_session_retirement_worker(
        &mut self,
        reason: &str,
    ) -> Result<(), BrokerOpError> {
        let (requested, completed) = match self.session_retirement_request_state() {
            Ok(state) => state,
            Err(error) if Self::is_session_retirement_state_unavailable(&error) => {
                self.note_session_retirement_state_unavailable(&error);
                return Ok(());
            }
            Err(error) => return Err(error),
        };
        if requested > completed {
            self.defer_session_retirement_request(requested, reason)?;
        }
        Ok(())
    }
}
