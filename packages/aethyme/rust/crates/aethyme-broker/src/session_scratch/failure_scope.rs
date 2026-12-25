//! How far a failed move reaches.

use super::*;

impl MoveFailure {
    /// Whether the next move would fail the same way whatever it moves: the
    /// process is out of descriptors, the volume is full or read-only, the
    /// trash cannot be opened, or the store refuses the record. A pass stops
    /// on these instead of failing every entry in turn.
    pub(crate) fn systemic(self) -> bool {
        matches!(self.step, MoveStep::TrashOpen | MoveStep::TrashRecord)
            || matches!(
                self.cause,
                "too_many_open_files" | "no_space" | "read_only" | "unsupported"
            )
    }
}

/// What a systemic move failure ([`MoveFailure::systemic`]) is confined to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FailureScope {
    /// The whole process (out of descriptors): every move would fail.
    Process,
    /// One pool: its trash cannot be opened, or its trash row refused.
    Pool,
    /// One volume: full, read-only, or without an exclusive rename.
    Volume,
}

impl MoveFailure {
    /// What this failure is confined to, when it is systemic.
    pub(crate) fn scope(self) -> FailureScope {
        if self.cause == "too_many_open_files" {
            FailureScope::Process
        } else if matches!(self.step, MoveStep::TrashOpen | MoveStep::TrashRecord) {
            FailureScope::Pool
        } else {
            FailureScope::Volume
        }
    }
}
