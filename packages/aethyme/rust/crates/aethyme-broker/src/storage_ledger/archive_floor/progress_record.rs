//! Recording progress towards the floor.

use super::*;

impl FloorProgress {
    /// Count one removal of `bytes`.
    pub fn record(&mut self, bytes: u64) {
        self.freed = self.freed.saturating_add(bytes);
    }

    /// Why removals stopped, given whether the time budget ran out.
    pub fn stop(&self, out_of_time: bool) -> FloorStop {
        if self.free_before.is_none() {
            FloorStop::Unsupported
        } else if !self.short() {
            FloorStop::FloorMet
        } else if self.cannot_close() {
            FloorStop::CannotClose
        } else if out_of_time {
            FloorStop::Deadline
        } else {
            FloorStop::ProtectedOnly
        }
    }
}
