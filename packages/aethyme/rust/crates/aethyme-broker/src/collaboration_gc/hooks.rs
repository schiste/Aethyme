//! Fault points of a collection run.

use super::*;

/// Test seams. Production passes the default.
#[derive(Default)]
pub(crate) struct GcHooks {
    /// Fail with an injected ENOSPC-like error after this many moves.
    #[cfg(test)]
    pub fail_after_moves: Option<usize>,
    /// Stop forever after this many moves (the process is then killed).
    #[cfg(test)]
    pub stall_after_moves: Option<usize>,
    /// Called after this many moves, with the archive still held.
    #[cfg(test)]
    pub after_moves: Option<(usize, Box<dyn Fn() + Send + Sync>)>,
}

impl GcHooks {
    #[cfg(test)]
    pub(super) fn moved(&self, count: usize) -> Result<(), GcError> {
        if let Some((at, callback)) = &self.after_moves
            && *at == count
        {
            callback();
        }
        if self.stall_after_moves == Some(count) {
            println!("stalled");
            loop {
                std::thread::sleep(std::time::Duration::from_secs(60));
            }
        }
        if self.fail_after_moves == Some(count) {
            return Err(GcError::Injected(count));
        }
        Ok(())
    }

    #[cfg(not(test))]
    #[inline]
    pub(super) fn moved(&self, _count: usize) -> Result<(), GcError> {
        Ok(())
    }
}
