//! The dispatching run where it is unsupported.

use super::*;

impl InlineExecSupervisor {
    #[cfg(not(unix))]
    pub(crate) fn run_with_timeout_and_dispatch<F, D>(
        self,
        cwd: &Path,
        command: &[String],
        environment: &[(String, String)],
        command_timeout: Option<std::time::Duration>,
        heartbeat: F,
        mut dispatch: D,
    ) -> Result<CommandResult, InlineExecError>
    where
        F: FnMut() -> Result<(), crate::BrokerOpError>,
        D: FnMut(CommandDispatchState),
    {
        dispatch(CommandDispatchState::NotStarted);
        self.run_with_timeout(cwd, command, environment, command_timeout, heartbeat)
    }

    #[cfg(unix)]
    pub(super) fn timed_out_result(
        &mut self,
        command_started: bool,
    ) -> Result<CommandResult, InlineExecError> {
        self.abort_and_verify().map_err(|reason| {
            InlineExecError::CleanupUnknown(format!(
                "the execution deadline elapsed after command dispatch; its cleanup could not be verified: {reason}"
            ))
        })?;
        Ok(CommandResult {
            exit_code: None,
            succeeded: false,
            termination: CommandTermination::TimedOut,
            command_started,
        })
    }
}
