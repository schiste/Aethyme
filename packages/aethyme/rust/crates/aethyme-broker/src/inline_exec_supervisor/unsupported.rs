//! The supervisor where it is unsupported.

use super::*;

impl InlineExecSupervisor {
    #[cfg(not(unix))]
    pub(crate) fn start(_: &Path) -> Result<Self, InlineExecError> {
        Err(InlineExecError::Setup(io::Error::new(
            io::ErrorKind::Unsupported,
            "process-group supervision requires a supported Unix platform",
        )))
    }

    #[cfg(not(unix))]
    pub(crate) fn start_inheriting_stdin(
        executable: &Path,
        _: std::process::Stdio,
    ) -> Result<Self, InlineExecError> {
        Self::start(executable)
    }

    #[cfg(not(unix))]
    pub(crate) fn start_capturing(
        executable: &Path,
        _: std::process::Stdio,
        _: std::process::Stdio,
    ) -> Result<Self, InlineExecError> {
        Self::start(executable)
    }
}
