//! The other ways of starting a supervisor.

use super::*;

impl InlineExecSupervisor {
    #[cfg(all(unix, test))]
    pub(super) fn start_with_watcher_fault(
        executable: &Path,
        fail_cleanup_watcher: bool,
        fail_after_launch: bool,
    ) -> Result<Self, InlineExecError> {
        Self::start_with_stdin(
            executable,
            std::process::Stdio::null(),
            std::process::Stdio::inherit(),
            fail_cleanup_watcher,
            fail_after_launch,
        )
    }

    /// Preparation's helper with null stdin, and its stdout and stderr (and
    /// so the command's) written to the given pipes, which the caller drains.
    #[cfg(unix)]
    pub(crate) fn start_capturing(
        executable: &Path,
        stdout: std::process::Stdio,
        stderr: std::process::Stdio,
    ) -> Result<Self, InlineExecError> {
        Self::start_with_stdio(
            executable,
            std::process::Stdio::null(),
            stdout,
            stderr,
            false,
            false,
        )
    }

    #[cfg(unix)]
    pub(super) fn start_with_stdin(
        executable: &Path,
        stdin: std::process::Stdio,
        stdout: std::process::Stdio,
        fail_cleanup_watcher: bool,
        fail_after_launch: bool,
    ) -> Result<Self, InlineExecError> {
        Self::start_with_stdio(
            executable,
            stdin,
            stdout,
            std::process::Stdio::inherit(),
            fail_cleanup_watcher,
            fail_after_launch,
        )
    }
}
