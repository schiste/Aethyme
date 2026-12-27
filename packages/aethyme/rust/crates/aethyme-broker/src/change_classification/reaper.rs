//! Waiting for and killing the child.

use super::*;

impl ChildReaper {
    pub(super) fn new(child: std::process::Child) -> Self {
        Self {
            child,
            reaped: false,
        }
    }

    pub(super) fn wait(&mut self) -> std::io::Result<std::process::ExitStatus> {
        let status = self.child.wait()?;
        self.reaped = true;
        Ok(status)
    }

    pub(super) fn terminate(&mut self) -> std::io::Result<()> {
        match self.child.try_wait() {
            Ok(Some(_)) => {
                self.reaped = true;
                Ok(())
            }
            Ok(None) => self.kill_and_reap(),
            Err(inspect_error) => match self.kill_and_reap() {
                Ok(()) => Ok(()),
                Err(cleanup_error) => Err(std::io::Error::other(format!(
                    "could not inspect check-attr child: {inspect_error}; cleanup failed: {cleanup_error}"
                ))),
            },
        }
    }

    fn kill_and_reap(&mut self) -> std::io::Result<()> {
        match self.child.kill() {
            Ok(()) => {
                self.child.wait()?;
                self.reaped = true;
                Ok(())
            }
            Err(kill_error) => match self.child.try_wait() {
                Ok(Some(_)) => {
                    // The child exited between the first poll and kill(); the
                    // successful status poll has reaped it already.
                    self.reaped = true;
                    Ok(())
                }
                Ok(None) => Err(kill_error),
                Err(inspect_error) => Err(std::io::Error::other(format!(
                    "could not stop check-attr child: {kill_error}; could not confirm its exit: {inspect_error}"
                ))),
            },
        }
    }
}
