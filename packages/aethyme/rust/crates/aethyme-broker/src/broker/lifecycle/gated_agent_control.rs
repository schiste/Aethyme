//! Releasing or aborting a gated agent.

use super::*;

impl GatedAgent {
    pub(super) fn pid(&self) -> u32 {
        self.child.id()
    }

    pub(super) fn release(&mut self) -> std::io::Result<()> {
        use std::io::Write as _;

        let stdin = self.stdin.as_mut().ok_or_else(|| {
            std::io::Error::new(
                std::io::ErrorKind::BrokenPipe,
                "start-agent gate input is already closed",
            )
        })?;
        let token = crate::agent_supervisor::GO;
        stdin.write_all(format!("{token}\n").as_bytes())?;
        self.stdin.take();
        self.released = true;
        Ok(())
    }

    pub(in super::super) fn abort(&mut self) -> Result<(), String> {
        self.stdin.take();
        match self.wait_for_exit(std::time::Duration::from_millis(250)) {
            Ok(true) => return Ok(()),
            Ok(false) => {}
            Err(_) => {}
        }
        let mut signal_errors = Vec::new();
        if let Err(error) = self.signal(false) {
            signal_errors.push(error);
        }
        match self.wait_for_exit(std::time::Duration::from_millis(500)) {
            Ok(true) => return Ok(()),
            Ok(false) => {}
            Err(error) => signal_errors.push(error),
        }
        if let Err(error) = self.signal(true) {
            signal_errors.push(error);
        }
        match self.wait_for_exit(std::time::Duration::from_secs(2)) {
            Ok(true) => Ok(()),
            Ok(false) => Err(format!(
                "pid {} remains unreaped after closing the gate and sending termination signals{}",
                self.pid(),
                if signal_errors.is_empty() {
                    String::new()
                } else {
                    format!(" ({})", signal_errors.join("; "))
                }
            )),
            Err(error) => Err(format!(
                "could not confirm pid {} exited after closing the gate and sending termination signals: {error}{}",
                self.pid(),
                if signal_errors.is_empty() {
                    String::new()
                } else {
                    format!(" ({})", signal_errors.join("; "))
                }
            )),
        }
    }
}
