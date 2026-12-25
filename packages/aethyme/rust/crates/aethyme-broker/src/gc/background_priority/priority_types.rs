//! What the worker's priority was lowered to, and lowering it.

use super::*;

/// Which priority reductions the platform accepted.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct BackgroundPriority {
    /// CPU scheduling lowered (`PRIO_DARWIN_BG`, or `nice 19` plus
    /// `SCHED_IDLE` on Linux).
    pub cpu_lowered: bool,
    /// Disk I/O priority lowered (`IOPOL_THROTTLE`, or the Linux idle I/O
    /// class).
    pub io_lowered: bool,
}

impl BackgroundPriority {
    /// Both reductions took effect.
    pub fn lowered(self) -> bool {
        self.cpu_lowered && self.io_lowered
    }
}

/// Lower the calling process to background CPU and I/O priority. Call once,
/// from the worker's main thread, before any other thread or child exists.
pub(crate) fn lower_current_process() -> BackgroundPriority {
    platform::lower_current_process()
}

/// What the checkout trash deleter process set its priority to.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct DeleterPriority {
    /// The disk I/O policy now in effect for the process, as a label:
    /// `important` (macOS `IOPOL_IMPORTANT`, never throttled), `inherited`
    /// (left as the parent set it: Linux and other platforms) or `unchanged`
    /// (the macOS call was refused).
    pub io_policy: &'static str,
    /// macOS background CPU band (`PRIO_DARWIN_BG`) cleared; it would
    /// throttle disk I/O too.
    pub darwin_bg_cleared: bool,
    /// CPU niceness lowered instead (`nice 10`).
    pub cpu_niced: bool,
}
