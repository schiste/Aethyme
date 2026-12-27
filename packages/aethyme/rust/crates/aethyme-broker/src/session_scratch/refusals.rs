//! Why a scratch directory is not touched.

use super::*;

/// Why a recorded directory is not moved. Each is a phase counter
/// `session_scratch_refused_<code>`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Refusal {
    /// The record itself is malformed: a relative or non-normal pool path, or
    /// an entry name the broker does not write for that session.
    NotARecordedScratch,
    /// The directory is gone (nothing to remove; the record is dropped).
    Missing,
    /// A component of the path is a symbolic link or not a directory.
    NotARealDirectory,
    /// The container is not a private, marked directory owned by this user.
    ForeignContainer,
    /// The entry is another directory than the one recorded.
    IdentityChanged,
    /// The container or the entry is on another device than the pool.
    CrossesDevice,
    /// A system call, the trash, its record or the rename failed; nothing
    /// moved. Which step and why are kept ([`MoveFailure`]) and counted.
    Failed(MoveFailure),
}

impl Refusal {
    pub(crate) fn code(self) -> &'static str {
        match self {
            Self::NotARecordedScratch => "not_a_recorded_scratch",
            Self::Missing => "missing",
            Self::NotARealDirectory => "not_a_real_directory",
            Self::ForeignContainer => "foreign_container",
            Self::IdentityChanged => "identity_changed",
            Self::CrossesDevice => "crosses_device",
            Self::Failed(_) => "move_failed",
        }
    }

    pub(super) fn counter(self) -> &'static str {
        match self {
            Self::NotARecordedScratch => "session_scratch_refused_not_a_recorded_scratch",
            Self::Missing => "session_scratch_refused_missing",
            Self::NotARealDirectory => "session_scratch_refused_not_a_real_directory",
            Self::ForeignContainer => "session_scratch_refused_foreign_container",
            Self::IdentityChanged => "session_scratch_refused_identity_changed",
            Self::CrossesDevice => "session_scratch_refused_crosses_device",
            Self::Failed(_) => "session_scratch_refused_move_failed",
        }
    }
}
