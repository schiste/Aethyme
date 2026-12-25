//! Releasing and listing streams.

use super::*;

impl Streams {
    /// Stop watching one worktree. Dropping its own stream stops it.
    pub(crate) fn unwatch(&mut self, key: &str, path: &Path, placement: Placement) {
        match placement {
            Placement::Own => {
                self.own.remove(key);
            }
            Placement::Shared { .. } => {
                if let Some(shared) = &mut self.shared {
                    hint(shared.unwatch(path));
                }
                self.on_shared = self.on_shared.saturating_sub(1);
                // Its thread is not kept for a worktree that may never come.
                if self.on_shared == 0 {
                    self.shared = None;
                }
            }
        }
    }

    pub(crate) fn own_streams(&self) -> usize {
        self.own.len()
    }

    pub(crate) fn shared_streams(&self) -> usize {
        usize::from(self.shared.is_some())
    }

    pub(crate) fn on_shared(&self) -> usize {
        self.on_shared
    }
}
