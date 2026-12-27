//! Waiting for and signalling a gated agent.

use super::*;

impl GatedAgent {
    pub(super) fn wait_for_exit(&mut self, allowance: std::time::Duration) -> Result<bool, String> {
        let deadline = std::time::Instant::now() + allowance;
        loop {
            match self.child.try_wait() {
                Ok(Some(_)) => return Ok(true),
                Ok(None) if std::time::Instant::now() >= deadline => return Ok(false),
                Ok(None) => std::thread::sleep(std::time::Duration::from_millis(10)),
                Err(error) => return Err(format!("waiting for pid {}: {error}", self.pid())),
            }
        }
    }

    pub(super) fn signal(&mut self, force: bool) -> Result<(), String> {
        #[cfg(unix)]
        {
            let signal = if force { libc::SIGKILL } else { libc::SIGTERM };
            // SAFETY: the child was spawned with process_group(0), so its
            // still-unreaped PID is the exact process-group id owned here.
            let result = unsafe { libc::killpg(self.pid() as i32, signal) };
            if result == 0 {
                return Ok(());
            }
            let error = std::io::Error::last_os_error();
            if error.raw_os_error() == Some(libc::ESRCH) {
                return Ok(());
            }
            Err(format!(
                "signalling owned process group {}: {error}",
                self.pid()
            ))
        }
        #[cfg(not(unix))]
        {
            let action = if force { "force-stopping" } else { "stopping" };
            self.child
                .kill()
                .map_err(|error| format!("{action} owned child {}: {error}", self.pid()))
        }
    }
}
