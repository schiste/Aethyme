//! The dispatched command and its handle.

use super::*;

#[cfg(any(unix, test))]
impl CommandSpec {
    pub(super) fn validate(&self) -> Result<(), HandoffError> {
        if !self.executable.is_absolute()
            || self.executable.canonicalize()? != self.executable
            || !self.executable.is_file()
            || self.arguments.len() > 64
            || self
                .arguments
                .iter()
                .any(|s| s.len() > 4096 || s.contains('\0'))
            || !(1..=30_000).contains(&self.acknowledgment_ms)
        {
            return Err(invalid("native command limits"));
        }
        Ok(())
    }
}

impl RunningCommand {
    pub fn absolute_root(&self) -> &Path {
        &self.root
    }

    pub fn dispatch(&self) -> &RecordId {
        &self.dispatch
    }
}

impl Drop for RunningCommand {
    fn drop(&mut self) {
        if !self.settled {
            if let Err(e) = self.child.kill() {
                crate::warn_unrecorded::<(), _>("handoff owned child kill", Err(e));
            }
            if let Err(e) = self.child.wait() {
                crate::warn_unrecorded::<(), _>("handoff owned child reap", Err(e));
            }
        }
    }
}
