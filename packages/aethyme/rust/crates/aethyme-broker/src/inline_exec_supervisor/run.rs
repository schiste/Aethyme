//! Running a command and its dispatch.

use super::*;

impl InlineExecSupervisor {
    #[cfg(unix)]
    pub(crate) fn run<F>(
        self,
        cwd: &Path,
        command: &[String],
        environment: &[(String, String)],
        heartbeat: F,
    ) -> Result<CommandResult, InlineExecError>
    where
        F: FnMut() -> Result<(), crate::BrokerOpError>,
    {
        self.run_with_timeout(cwd, command, environment, None, heartbeat)
    }

    #[cfg(unix)]
    pub(crate) fn run_with_timeout<F>(
        self,
        cwd: &Path,
        command: &[String],
        environment: &[(String, String)],
        command_timeout: Option<std::time::Duration>,
        heartbeat: F,
    ) -> Result<CommandResult, InlineExecError>
    where
        F: FnMut() -> Result<(), crate::BrokerOpError>,
    {
        self.run_with_timeout_and_dispatch(
            cwd,
            command,
            environment,
            command_timeout,
            heartbeat,
            |_| {},
        )
    }

    #[cfg(not(unix))]
    pub(crate) fn run<F>(
        self,
        cwd: &Path,
        command: &[String],
        environment: &[(String, String)],
        heartbeat: F,
    ) -> Result<CommandResult, InlineExecError>
    where
        F: FnMut() -> Result<(), crate::BrokerOpError>,
    {
        self.run_with_timeout(cwd, command, environment, None, heartbeat)
    }

    #[cfg(not(unix))]
    pub(crate) fn run_with_timeout<F>(
        self,
        _: &Path,
        _: &[String],
        _: &[(String, String)],
        _: Option<std::time::Duration>,
        _: F,
    ) -> Result<CommandResult, InlineExecError>
    where
        F: FnMut() -> Result<(), crate::BrokerOpError>,
    {
        Err(InlineExecError::Setup(io::Error::new(
            io::ErrorKind::Unsupported,
            "process-group supervision requires a supported Unix platform",
        )))
    }
}
