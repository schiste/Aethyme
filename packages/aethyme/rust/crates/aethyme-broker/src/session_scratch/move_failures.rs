//! The step and error of a failed move.

use super::*;

/// The step of a move that failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum MoveStep {
    /// Opening or inspecting a directory on the recorded path.
    Open,
    /// Inspecting the entry itself (its identity).
    Inspect,
    /// Opening (or creating) the pool's checkout trash.
    TrashOpen,
    /// Recording the pending trash row in the broker's store.
    TrashRecord,
    /// The exclusive rename into the trash.
    Rename,
}

impl MoveStep {
    pub(crate) fn code(self) -> &'static str {
        match self {
            Self::Open => "open",
            Self::Inspect => "inspect",
            Self::TrashOpen => "trash_open",
            Self::TrashRecord => "trash_record",
            Self::Rename => "rename",
        }
    }
}

/// Where a move failed and why: the step, and the cause as a counter-safe
/// name ([`crate::checkout_trash::errno_cause`], or `store` for the record).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct MoveFailure {
    pub(crate) step: MoveStep,
    pub(crate) cause: &'static str,
}

impl MoveFailure {
    pub(crate) fn io(step: MoveStep, error: &std::io::Error) -> Self {
        Self {
            step,
            cause: crate::checkout_trash::errno_cause(error),
        }
    }

    /// `<step>.<cause>`, the key it is counted under.
    pub(crate) fn key(self) -> String {
        format!("{}.{}", self.step.code(), self.cause)
    }
}
